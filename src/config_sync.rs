use chrono::Utc;
use serde::Serialize;
use serde_json::json;

use crate::{command::StartError, proxy, App, Shared};

#[derive(Debug, Clone, Serialize)]
pub(crate) struct QueuedNodeSync {
    pub(crate) core: &'static str,
    pub(crate) node_id: i64,
    pub(crate) command_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct NeedsNodeSync {
    pub(crate) core: &'static str,
    pub(crate) node_id: i64,
    pub(crate) reason: &'static str,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct SyncReport {
    pub(crate) queued: Vec<QueuedNodeSync>,
    pub(crate) pending: Vec<NeedsNodeSync>,
    pub(crate) needs_sync: Vec<NeedsNodeSync>,
}

#[derive(Debug)]
pub(crate) enum EnqueueFailure {
    TooLarge,
    Offline,
    QueueFull,
    Unavailable,
}

#[derive(Default, serde::Deserialize, Serialize)]
struct SyncVersions {
    desired_version: Option<String>,
    applied_version: Option<String>,
    last_error: Option<String>,
}

#[derive(Default)]
pub(crate) struct NodeConfigSync {
    active: Option<(String, String, u64)>,
    retry_at: Option<std::time::Instant>,
    applied_session: Option<u64>,
}

pub(crate) fn managed(app: &App, id: i64) -> bool {
    app.db.get(&format!("singbox_managed_node_{id}")).is_some()
}

fn sync_versions(app: &App, key: &str) -> SyncVersions {
    app.db.get(key).and_then(|value| serde_json::from_str(&value).ok()).unwrap_or_default()
}

pub(crate) fn reconcile(app: &App, id: i64, force: bool) -> Result<Option<String>, &'static str> {
    let mut states = app.config_sync.lock().unwrap_or_else(|e| e.into_inner());
    let state = states.entry(id).or_default();
    let key = format!("singbox_sync_{id}");
    let mut versions = sync_versions(app, &key);
    let before = serde_json::to_string(&versions).map_err(|_| "state_error")?;
    let result = (|| {
        let session =
            app.agents.read().unwrap_or_else(|e| e.into_inner()).get(&id).map(|agent| agent.session);
        if let Some((command, version, sent_session)) = state.active.as_ref() {
            match app.commands.get(command, id) {
                Some(view) if view.status == "pending" && session == Some(*sent_session) => {}
                result => {
                    if result.as_ref().is_some_and(|view| view.status == "succeeded")
                        && session == Some(*sent_session)
                    {
                        versions.applied_version = Some(version.clone());
                        versions.last_error = None;
                        state.applied_session = session;
                    } else {
                        versions.last_error = Some(
                            result
                                .and_then(|view| view.error)
                                .map_or_else(|| "agent_disconnected".into(), |error| error.code),
                        );
                        state.retry_at = Some(std::time::Instant::now() + std::time::Duration::from_secs(10));
                    }
                    state.active = None;
                }
            }
        }
        let content = proxy::generate_config(&app.db, id, Utc::now().timestamp())
            .map_err(|_| {
                versions.desired_version = None;
                versions.last_error = Some("config_error".into());
                "config_error"
            })?
            .to_string();
        let version = crate::auth::sha256(&content);
        versions.desired_version = Some(version.clone());
        if !app.db.component_choices(id).map_err(|_| "state_error")?.is_some_and(|choices| choices.singbox) {
            state.applied_session = None;
            return Err("component_disabled");
        }
        let session = session.ok_or("offline")?;
        if let Some((command, in_flight, _)) = &state.active {
            return if *in_flight == version { Ok(Some(command.clone())) } else { Ok(None) };
        }
        if !force
            && state.applied_session == Some(session)
            && versions.applied_version.as_ref() == Some(&version)
        {
            return Ok(None);
        }
        if !force && state.retry_at.is_some_and(|until| until > std::time::Instant::now()) {
            return Err("retrying");
        }
        match enqueue_generated_config_id(app, id, "singbox.config.apply", content) {
            Ok(command) => {
                state.active = Some((command.clone(), version, session));
                state.retry_at = None;
                Ok(Some(command))
            }
            Err(error) => {
                versions.last_error = Some(error.as_str().into());
                state.retry_at = Some(std::time::Instant::now() + std::time::Duration::from_secs(10));
                Err(error.as_str())
            }
        }
    })();
    let after = serde_json::to_string(&versions).map_err(|_| "state_error")?;
    if before != after {
        app.db.set(&key, &after).map_err(|_| "state_error")?;
    }
    result
}

pub(crate) fn sync_generated_nodes(app: &Shared, node_ids: Vec<i64>) -> SyncReport {
    let mut report = SyncReport::default();
    for node_id in node_ids.into_iter().collect::<std::collections::BTreeSet<_>>() {
        if !managed(app, node_id) {
            continue;
        }
        match reconcile(app, node_id, false) {
            Ok(Some(command_id)) => {
                report.queued.push(QueuedNodeSync { core: "singbox", node_id, command_id })
            }
            Ok(None) => {
                report.pending.push(NeedsNodeSync { core: "singbox", node_id, reason: "reconciling" })
            }
            Err(reason) => report.needs_sync.push(NeedsNodeSync { core: "singbox", node_id, reason }),
        }
    }
    report
}

pub(crate) fn sync_node_config_on_connect(app: &Shared, node_id: i64) -> bool {
    !managed(app, node_id) || reconcile(app, node_id, false).is_ok()
}

pub(crate) fn sync_node_config_for_expired_user(app: &App, node_id: i64) -> Result<String, &'static str> {
    reconcile(app, node_id, true)?.ok_or("reconciling")
}

pub(crate) async fn config_sync_loop(app: Shared) {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(5));
    loop {
        interval.tick().await;
        let app = app.clone();
        if let Err(error) = tokio::task::spawn_blocking(move || {
            let online =
                app.agents.read().unwrap_or_else(|e| e.into_inner()).keys().copied().collect::<Vec<_>>();
            for id in online {
                if managed(&app, id) {
                    let _ = reconcile(&app, id, false);
                }
            }
            app.config_sync
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|id, _| app.agents.read().unwrap_or_else(|e| e.into_inner()).contains_key(id));
        })
        .await
        {
            tracing::warn!(%error, "sing-box reconciliation worker failed");
        }
    }
}

impl EnqueueFailure {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            Self::TooLarge => "config_too_large",
            Self::Offline => "offline",
            Self::QueueFull => "queue_full",
            Self::Unavailable => "agent_unavailable",
        }
    }
}

pub(crate) fn enqueue_generated_config_id(
    app: &App,
    node_id: i64,
    method: &str,
    content: String,
) -> Result<String, EnqueueFailure> {
    if content.len() > proxy::MAX_GENERATED_CONFIG {
        return Err(EnqueueFailure::TooLarge);
    }
    let agents = app.agents.read().unwrap_or_else(|e| e.into_inner());
    let Some(agent) = agents.get(&node_id) else { return Err(EnqueueFailure::Offline) };
    let session = agent.session;
    let id =
        app.commands.start(node_id, session, method).map_err(|StartError::Full| EnqueueFailure::QueueFull)?;
    let message = json!({
        "type": "command",
        "id": id,
        "action": method,
        "params": {"content": content},
    })
    .to_string();
    match agent.tx.try_send(message) {
        Ok(()) => Ok(id),
        Err(_) => {
            app.commands.cancel(&id, node_id, session);
            Err(EnqueueFailure::Unavailable)
        }
    }
}

pub(crate) fn status(app: &App, id: i64) -> serde_json::Value {
    let versions = sync_versions(app, &format!("singbox_sync_{id}"));
    let online = app.agents.read().unwrap_or_else(|e| e.into_inner()).contains_key(&id);
    let enabled = app.db.component_choices(id).ok().flatten().is_some_and(|choices| choices.singbox);
    let current_session =
        app.agents.read().unwrap_or_else(|e| e.into_inner()).get(&id).map(|agent| agent.session);
    let applied_here = app
        .config_sync
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id)
        .is_some_and(|state| state.applied_session == current_session && state.active.is_none());
    let status = if !managed(app, id) {
        "unmanaged"
    } else if !enabled {
        "disabled"
    } else if !online {
        "offline"
    } else if versions.last_error.is_some() {
        "failed"
    } else if applied_here
        && versions.desired_version.is_some()
        && versions.desired_version == versions.applied_version
    {
        "applied"
    } else {
        "pending"
    };
    json!({"status": status, "versions": versions})
}

use super::*;
use serde_json::Value;

type EntryPreferences = std::collections::HashMap<i64, (Option<i64>, bool, String)>;

fn stored_snell_config(draft: &Value, previous: Option<&Value>) -> Value {
    let version =
        draft["snell"]["version"].as_u64().or_else(|| previous.map(crate::proxy::snell_version)).unwrap_or(6);
    let mut config = serde_json::json!({"snell":{"version":version}});
    let psk = draft["snell"]["psk_override"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| previous.and_then(|config| config["snell"]["psk_override"].as_str()))
        .map(str::to_owned)
        .unwrap_or_else(crate::auth::random_token);
    config["snell"]["psk_override"] = psk.into();
    config
}

impl Db {
    // ---- desired proxy and user state ----

    pub fn all_proxies(&self) -> Result<Vec<Proxy>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id,node_id,name,include_node_name,protocol,address_type,address,port,enabled,flow,config,created_at,updated_at,sort
             FROM proxies ORDER BY sort,id",
        )?;
        let rows = stmt.query_map([], row_to_proxy)?.collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn proxies_for_node(&self, node_id: i64) -> Result<Vec<Proxy>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id,node_id,name,include_node_name,protocol,address_type,address,port,enabled,flow,config,created_at,updated_at,sort
             FROM proxies WHERE node_id=?1 ORDER BY sort,id",
        )?;
        let rows = stmt.query_map([node_id], row_to_proxy)?.collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn proxy(&self, id: i64) -> Result<Option<Proxy>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT id,node_id,name,include_node_name,protocol,address_type,address,port,enabled,flow,config,created_at,updated_at,sort
                 FROM proxies WHERE id=?1",
                [id],
                row_to_proxy,
            )
            .optional()?)
    }

    /// Port uniqueness is a service rule, but it is checked under the same
    /// writer lock as the insert/update so concurrent requests cannot race.
    pub fn create_proxy(
        &self,
        node_id: i64,
        draft: &ProxyDraft,
    ) -> Result<std::result::Result<i64, ProxyWriteIssue>> {
        let stored = if draft.protocol == "hysteria2" {
            crate::hysteria2::persisted_config(&draft.config, None)?
        } else if draft.protocol == "snell" {
            stored_snell_config(&draft.config, None)
        } else {
            draft.config.clone()
        };
        let config = serde_json::to_string(&stored)?;
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let node_exists: bool =
            tx.query_row("SELECT EXISTS(SELECT 1 FROM node WHERE id=?1)", [node_id], |r| r.get(0))?;
        if !node_exists {
            return Ok(Err(ProxyWriteIssue::NodeNotFound));
        }
        if proxy_name_in_use(&tx, node_id, draft, None)? {
            return Ok(Err(ProxyWriteIssue::NameConflict));
        }
        if draft.enabled && port_in_use(&tx, node_id, draft.port, None)? {
            return Ok(Err(ProxyWriteIssue::PortConflict));
        }
        let now = Utc::now().timestamp();
        let sort: i64 = tx.query_row("SELECT COALESCE(MAX(sort),-1)+1 FROM proxies", [], |row| row.get(0))?;
        tx.execute(
            "INSERT INTO proxies(node_id,name,include_node_name,protocol,address_type,address,port,enabled,flow,config,created_at,updated_at,sort)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?11,?12)",
            params![node_id, draft.name, draft.include_node_name, draft.protocol, draft.address_type,
                    draft.address, draft.port, draft.enabled, draft.flow.as_deref().unwrap_or(""), config, now, sort],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO user_proxy_authorizations(user_id,proxy_id,enabled,auth,created_at,updated_at)
             SELECT id,?1,1,'{}',?2,?2 FROM users WHERE auto_authorize_new_proxies=1",
            params![id, now],
        )?;
        if matches!(draft.protocol.as_str(), "vless" | "hysteria2" | "snell") {
            put_setting(&tx, &format!("singbox_managed_node_{node_id}"), "1")?;
        }
        tx.commit()?;
        Ok(Ok(id))
    }

    pub fn update_proxy(
        &self,
        id: i64,
        target_node_id: Option<i64>,
        draft: &ProxyDraft,
    ) -> Result<std::result::Result<(), ProxyWriteIssue>> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let previous = tx.query_row(
            "SELECT id,node_id,name,include_node_name,protocol,address_type,address,port,enabled,flow,config,created_at,updated_at,sort FROM proxies WHERE id=?1",
            [id], row_to_proxy,
        ).optional()?;
        let stored = if draft.protocol == "hysteria2" {
            crate::hysteria2::persisted_config(&draft.config, previous.as_ref().map(|p| &p.config))?
        } else if draft.protocol == "snell" {
            let old = previous.as_ref().filter(|proxy| proxy.protocol == "snell").map(|proxy| &proxy.config);
            stored_snell_config(&draft.config, old)
        } else {
            draft.config.clone()
        };
        let config = serde_json::to_string(&stored)?;
        let current_node_id: Option<i64> =
            tx.query_row("SELECT node_id FROM proxies WHERE id=?1", [id], |r| r.get(0)).optional()?;
        let Some(current_node_id) = current_node_id else {
            return Ok(Err(ProxyWriteIssue::ProxyNotFound));
        };
        let node_id = target_node_id.unwrap_or(current_node_id);
        let node_exists: bool =
            tx.query_row("SELECT EXISTS(SELECT 1 FROM node WHERE id=?1)", [node_id], |r| r.get(0))?;
        if !node_exists {
            return Ok(Err(ProxyWriteIssue::NodeNotFound));
        }
        if proxy_name_in_use(&tx, node_id, draft, Some(id))? {
            return Ok(Err(ProxyWriteIssue::NameConflict));
        }
        if draft.enabled && port_in_use(&tx, node_id, draft.port, Some(id))? {
            return Ok(Err(ProxyWriteIssue::PortConflict));
        }
        tx.execute(
            "UPDATE proxies SET node_id=?2,name=?3,include_node_name=?4,protocol=?5,address_type=?6,address=?7,port=?8,
                                enabled=?9,flow=COALESCE(?10,flow),config=?11,updated_at=?12,
                                last_inbound_uplink_counter=CASE WHEN node_id=?2 AND protocol=?5 AND enabled=?9 THEN last_inbound_uplink_counter END,
                                last_inbound_downlink_counter=CASE WHEN node_id=?2 AND protocol=?5 AND enabled=?9 THEN last_inbound_downlink_counter END
             WHERE id=?1",
            params![
                id,
                node_id,
                draft.name,
                draft.include_node_name,
                draft.protocol,
                draft.address_type,
                draft.address,
                draft.port,
                draft.enabled,
                draft.flow,
                config,
                Utc::now().timestamp()
            ],
        )?;
        if matches!(draft.protocol.as_str(), "vless" | "hysteria2" | "snell") {
            put_setting(&tx, &format!("singbox_managed_node_{node_id}"), "1")?;
        }
        tx.commit()?;
        Ok(Ok(()))
    }

    pub fn delete_proxy(&self, id: i64) -> Result<bool> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM user_entry_preferences WHERE entry_key=?1",
            [super::external::internal_entry_key(id)],
        )?;
        let deleted = tx.execute("DELETE FROM proxies WHERE id=?1", [id])? > 0;
        tx.commit()?;
        Ok(deleted)
    }

    pub fn users(&self, enabled: Option<bool>, query: Option<&str>) -> Result<Vec<User>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT u.id,u.username,u.uuid,u.enabled,u.expires_at,u.created_at,u.updated_at,
                    ((SELECT COUNT(*) FROM user_proxy_authorizations a WHERE a.user_id=u.id AND a.direct_visible=1)),
                    u.traffic_limit,u.device_limit,u.traffic_reset_day,u.auto_authorize_new_proxies
             FROM users u WHERE (?1 IS NULL OR u.enabled=?1) ORDER BY u.id",
        )?;
        let rows = stmt.query_map([enabled], row_to_user)?.collect::<rusqlite::Result<Vec<_>>>()?;
        let Some(query) = query.map(str::trim).filter(|q| !q.is_empty()) else { return Ok(rows) };
        let query = query.to_lowercase();
        Ok(rows.into_iter().filter(|u| u.username.to_lowercase().contains(&query)).collect())
    }

    pub fn user(&self, id: i64) -> Result<Option<User>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT u.id,u.username,u.uuid,u.enabled,u.expires_at,u.created_at,u.updated_at,
                        ((SELECT COUNT(*) FROM user_proxy_authorizations a WHERE a.user_id=u.id AND a.direct_visible=1)),
                    u.traffic_limit,u.device_limit,u.traffic_reset_day,u.auto_authorize_new_proxies
                 FROM users u WHERE u.id=?1",
                [id],
                row_to_user,
            )
            .optional()?)
    }

    pub fn user_login_record(&self, username: &str) -> Result<Option<UserLoginRecord>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT id,password_hash,enabled,expires_at FROM users WHERE username=?1",
                [username],
                |r| {
                    Ok(UserLoginRecord {
                        id: r.get(0)?,
                        password_hash: r.get(1)?,
                        enabled: r.get(2)?,
                        expires_at: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn active_user_id_for_subscription_token(&self, token: &str, now: i64) -> Result<Option<i64>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT id FROM users WHERE subscription_token=?1 AND enabled=1
               AND (expires_at IS NULL OR expires_at>?2)",
                params![token, now],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn user_subscription_token(&self, id: i64) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row("SELECT subscription_token FROM users WHERE id=?1", [id], |r| r.get(0))
            .optional()?)
    }

    pub fn rotate_user_subscription_token(&self, id: i64) -> Result<Option<String>> {
        let token = random_secret();
        let changed = self.conn().execute(
            "UPDATE users SET subscription_token=?2,updated_at=?3 WHERE id=?1",
            params![id, token, Utc::now().timestamp()],
        )?;
        Ok((changed > 0).then_some(token))
    }

    pub fn reorder_user_proxies(&self, user_id: i64, ids: &[i64], now: i64) -> Result<()> {
        let visible: HashSet<i64> =
            self.active_user_portal_proxies(user_id, now)?.iter().map(|p| p.id).collect();
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let requested: HashSet<_> = ids.iter().copied().collect();
        if ids.len() != requested.len() || requested != visible {
            refuse!("节点列表已变更或排序无效，请刷新后重试");
        }
        for (sort, id) in ids.iter().enumerate() {
            tx.execute("INSERT INTO user_entry_preferences(user_id,entry_key,position) VALUES(?1,?2,?3) ON CONFLICT(user_id,entry_key) DO UPDATE SET position=excluded.position", params![user_id,super::external::internal_entry_key(*id),sort as i64])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn active_user_portal_proxies(&self, id: i64, now: i64) -> Result<Vec<UserPortalProxy>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT p.id,p.node_id,n.name,p.name,p.protocol,p.address,p.address_type,p.port,
                    json_extract(p.config,'$.reality.server_name'),
                    json_extract(p.config,'$.reality.server_port'),n.group_name,n.country,
                    p.include_node_name,
                    u.uuid,json_extract(p.config,'$.reality.public_key'),
                    json_extract(p.config,'$.reality.short_id'),p.flow
             FROM user_proxy_authorizations a
             JOIN users u ON u.id=a.user_id
             JOIN proxies p ON p.id=a.proxy_id
             JOIN node n ON n.id=p.node_id
             WHERE a.user_id=?1 AND a.enabled=1 AND p.enabled=1 AND u.enabled=1
               AND (u.expires_at IS NULL OR u.expires_at>?2)
             ORDER BY (SELECT o.sort FROM user_proxy_order o WHERE o.user_id=a.user_id AND o.proxy_id=p.id) IS NULL,
                      (SELECT o.sort FROM user_proxy_order o WHERE o.user_id=a.user_id AND o.proxy_id=p.id),p.node_id,p.id",
        )?;
        let mut proxies = stmt
            .query_map(params![id, now], |r| {
                Ok(UserPortalProxy {
                    hysteria2: None,
                    snell_psk: None,
                    snell_version: None,
                    id: r.get(0)?,
                    node_id: r.get(1)?,
                    node_name: r.get(2)?,
                    node_group: r.get(10)?,
                    node_country: r.get(11)?,
                    include_node_name: r.get(12)?,
                    name: r.get(3)?,
                    protocol: r.get(4)?,
                    address: r.get(5)?,
                    address_type: r.get(6)?,
                    port: r.get(7)?,
                    server_name: r.get::<_, Option<String>>(8)?.unwrap_or_default(),
                    server_port: r.get::<_, Option<i64>>(9)?.unwrap_or(443),
                    uuid: r.get(13)?,
                    public_key: r.get::<_, Option<String>>(14)?.unwrap_or_default(),
                    short_id: r.get::<_, Option<String>>(15)?.unwrap_or_default(),
                    flow: r.get::<_, Option<String>>(16)?.unwrap_or_default(),
                    online: false,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        drop(conn);
        for proxy in &mut proxies {
            if proxy.protocol == "hysteria2" {
                if let Some(stored) = self.proxy(proxy.id)? {
                    let settings = crate::hysteria2::settings(&stored.config)?;
                    proxy.server_name = settings.server_name.clone();
                    let mut public = serde_json::to_value(settings)?;
                    public["pin_sha256"] = crate::hysteria2::certificate_fingerprint(&stored.config)?.into();
                    proxy.hysteria2 = Some(public);
                }
            }
            if proxy.protocol == "snell" {
                if let Some(stored) = self.proxy(proxy.id)? {
                    proxy.snell_psk = Some(crate::proxy::snell_psk(&stored.config)?.to_owned());
                    proxy.snell_version = Some(crate::proxy::snell_version(&stored.config));
                }
            }
        }
        let direct_ids: std::collections::HashSet<i64> = {
            let conn = self.conn();
            let mut stmt = conn.prepare(
                "SELECT proxy_id FROM user_proxy_authorizations WHERE user_id=?1 AND direct_visible=1",
            )?;
            let rows = stmt.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            rows
        };
        proxies.retain(|p| direct_ids.contains(&p.id));
        let prefs = self.entry_preferences(id)?;
        for p in &mut proxies {
            if let Some((_, _, name)) = prefs.get(&p.id) {
                if !name.is_empty() {
                    p.name = name.clone();
                    p.include_node_name = false;
                }
            }
        }
        let mut used: HashSet<String> =
            ["Proxy".to_owned(), "direct".to_owned(), "DIRECT".to_owned()].into_iter().collect();
        for p in &mut proxies {
            let label = displayed_proxy_name(&p.name, p.include_node_name, &p.node_country);
            let mut final_name = label.clone();
            while !used.insert(final_name.clone()) {
                final_name = format!("{} [{}]", final_name, p.id);
            }
            if final_name != label {
                p.name = final_name;
                p.include_node_name = false;
            }
        }
        proxies.sort_by_key(|p| prefs.get(&p.id).and_then(|v| v.0).unwrap_or(i64::MAX));
        Ok(proxies)
    }

    pub fn active_user_subscription(
        &self,
        id: i64,
        now: i64,
    ) -> Result<Option<(String, Vec<UserSubscriptionProxy>)>> {
        let conn = self.conn();
        let Some((uuid, enabled, expires_at)) = conn
            .query_row("SELECT uuid,enabled,expires_at FROM users WHERE id=?1", [id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?, r.get::<_, Option<i64>>(2)?))
            })
            .optional()?
        else {
            return Ok(None);
        };
        if !enabled || expires_at.is_some_and(|expires| expires <= now) {
            return Ok(None);
        }
        let mut stmt = conn.prepare(
            "SELECT p.id,n.name,CASE WHEN n.country_pin='' THEN n.country ELSE n.country_pin END,
                    p.name,p.include_node_name,p.address,p.port,
                    json_extract(p.config,'$.reality.server_name'),
                    json_extract(p.config,'$.reality.public_key'),
                    json_extract(p.config,'$.reality.short_id'),
                    p.flow
             FROM user_proxy_authorizations a
             JOIN proxies p ON p.id=a.proxy_id
             JOIN node n ON n.id=p.node_id
             WHERE a.user_id=?1 AND a.enabled=1 AND p.enabled=1 AND p.protocol='vless'
             ORDER BY (SELECT o.sort FROM user_proxy_order o WHERE o.user_id=a.user_id AND o.proxy_id=p.id) IS NULL,
                      (SELECT o.sort FROM user_proxy_order o WHERE o.user_id=a.user_id AND o.proxy_id=p.id),p.node_id,p.id",
        )?;
        let mut proxies = stmt
            .query_map([id], |r| {
                Ok(UserSubscriptionProxy {
                    id: r.get(0)?,
                    node_name: r.get(1)?,
                    node_country: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    name: r.get(3)?,
                    include_node_name: r.get(4)?,
                    address: r.get(5)?,
                    port: r.get(6)?,
                    server_name: r.get::<_, Option<String>>(7)?.unwrap_or_default(),
                    public_key: r.get::<_, Option<String>>(8)?.unwrap_or_default(),
                    short_id: r.get::<_, Option<String>>(9)?.unwrap_or_default(),
                    flow: r.get::<_, Option<String>>(10)?.unwrap_or_default(),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        drop(conn);
        let direct_ids: std::collections::HashSet<i64> = {
            let conn = self.conn();
            let mut stmt = conn.prepare(
                "SELECT proxy_id FROM user_proxy_authorizations WHERE user_id=?1 AND direct_visible=1",
            )?;
            let rows = stmt.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            rows
        };
        proxies.retain(|p| direct_ids.contains(&p.id));
        let prefs = self.entry_preferences(id)?;
        proxies.retain(|p| !prefs.get(&p.id).is_some_and(|v| v.1));
        for p in &mut proxies {
            if let Some((_, _, name)) = prefs.get(&p.id) {
                if !name.is_empty() {
                    p.name = name.clone();
                    p.include_node_name = false;
                }
            }
        }
        let mut used: HashSet<String> =
            ["Proxy".to_owned(), "direct".to_owned(), "DIRECT".to_owned()].into_iter().collect();
        for p in &mut proxies {
            let label = displayed_proxy_name(&p.name, p.include_node_name, &p.node_country);
            let mut final_name = label.clone();
            while !used.insert(final_name.clone()) {
                final_name = format!("{} [{}]", final_name, p.id);
            }
            if final_name != label {
                p.name = final_name;
                p.include_node_name = false;
            }
        }
        proxies.sort_by_key(|p| prefs.get(&p.id).and_then(|v| v.0).unwrap_or(i64::MAX));
        Ok(Some((uuid, proxies)))
    }

    pub fn reset_user_uuid(&self, id: i64) -> Result<Option<(String, Vec<i64>)>> {
        let conn = self.conn();
        let exists: bool =
            conn.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE id=?1)", [id], |r| r.get(0))?;
        if !exists {
            return Ok(None);
        }
        let uuid = uuid_v4();
        conn.execute(
            "UPDATE users SET uuid=?2,updated_at=?3 WHERE id=?1",
            params![id, uuid, Utc::now().timestamp()],
        )?;
        let mut stmt = conn.prepare("SELECT DISTINCT p.node_id FROM user_proxy_authorizations a JOIN proxies p ON p.id=a.proxy_id WHERE a.user_id=?1 ORDER BY p.node_id")?;
        let nodes = stmt.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Some((uuid, nodes)))
    }

    pub fn nodes_for_user(&self, id: i64) -> Result<Vec<i64>> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT DISTINCT p.node_id FROM user_proxy_authorizations a JOIN proxies p ON p.id=a.proxy_id WHERE a.user_id=?1 ORDER BY p.node_id")?;
        let rows = stmt.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn create_user(&self, draft: &UserDraft) -> Result<std::result::Result<i64, UserWriteIssue>> {
        let Some(password_hash) = draft.password_hash.as_deref() else {
            return Ok(Err(UserWriteIssue::PasswordRequired));
        };
        let conn = self.conn();
        let exists: bool =
            conn.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE username=?1)", [&draft.username], |r| {
                r.get(0)
            })?;
        if exists {
            return Ok(Err(UserWriteIssue::UsernameConflict));
        }
        let now = Utc::now().timestamp();
        let uuid = uuid_v4();
        conn.execute(
            "INSERT INTO users(username,uuid,password_hash,subscription_token,enabled,expires_at,created_at,updated_at,traffic_limit,device_limit,traffic_reset_day,traffic_reset_period)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?7,?8,?9,?10,?11)",
            params![draft.username, uuid, password_hash, random_secret(), draft.enabled, draft.expires_at, now,
                draft.traffic_limit.unwrap_or(0), draft.device_limit.unwrap_or(0), draft.traffic_reset_day.unwrap_or(0),
                user_reset_period(now, draft.traffic_reset_day.unwrap_or(0))?],
        )?;
        Ok(Ok(conn.last_insert_rowid()))
    }

    pub fn update_user(&self, id: i64, draft: &UserDraft) -> Result<std::result::Result<(), UserWriteIssue>> {
        self.update_user_with_uuid(id, draft, None)
    }

    pub fn update_user_with_uuid(
        &self,
        id: i64,
        draft: &UserDraft,
        uuid: Option<&str>,
    ) -> Result<std::result::Result<(), UserWriteIssue>> {
        let uuid = match uuid.map(normalize_user_uuid) {
            Some(None) => return Ok(Err(UserWriteIssue::InvalidUuid)),
            Some(Some(value)) => Some(value),
            None => None,
        };
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let current: Option<(String, bool, Option<i64>)> = tx
            .query_row("SELECT username,enabled,expires_at FROM users WHERE id=?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;
        let Some((current_username, current_enabled, current_expiry)) = current else {
            return Ok(Err(UserWriteIssue::UserNotFound));
        };
        if current_username == "admin" && draft.username != "admin" {
            return Ok(Err(UserWriteIssue::AdminUsernameLocked));
        }
        let conflict: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM users WHERE username=?1 AND id<>?2)",
            params![draft.username, id],
            |r| r.get(0),
        )?;
        if conflict {
            return Ok(Err(UserWriteIssue::UsernameConflict));
        }
        if let Some(uuid) = &uuid {
            let conflict: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM users WHERE lower(uuid)=?1 AND id<>?2)",
                params![uuid, id],
                |r| r.get(0),
            )?;
            if conflict {
                return Ok(Err(UserWriteIssue::UuidConflict));
            }
        }
        tx.execute(
            "UPDATE users SET username=?2,password_hash=COALESCE(?3,password_hash),enabled=?4,expires_at=?5,updated_at=?6,
                traffic_limit=COALESCE(?7,traffic_limit),device_limit=COALESCE(?8,device_limit),
                traffic_reset_period=CASE WHEN ?9 IS NOT NULL AND ?9<>traffic_reset_day THEN ?10 ELSE traffic_reset_period END,
                traffic_reset_day=COALESCE(?9,traffic_reset_day),uuid=COALESCE(?11,uuid) WHERE id=?1",
            params![id, draft.username, draft.password_hash, draft.enabled, draft.expires_at, Utc::now().timestamp(),
                draft.traffic_limit, draft.device_limit, draft.traffic_reset_day,
                user_reset_period(Utc::now().timestamp(), draft.traffic_reset_day.unwrap_or(0))?, uuid],
        )?;
        if draft.password_hash.is_some()
            || current_enabled != draft.enabled
            || current_expiry != draft.expires_at
        {
            tx.execute("DELETE FROM session WHERE principal_type='user' AND user_id=?1", [id])?;
        }
        tx.commit()?;
        Ok(Ok(()))
    }

    pub fn delete_user(&self, id: i64) -> Result<UserDeleteResult> {
        let conn = self.conn();
        let username: Option<String> =
            conn.query_row("SELECT username FROM users WHERE id=?1", [id], |r| r.get(0)).optional()?;
        match username.as_deref() {
            None => Ok(UserDeleteResult::NotFound),
            Some("admin") => Ok(UserDeleteResult::Protected),
            Some(_) => {
                conn.execute("DELETE FROM session WHERE principal_type='user' AND user_id=?1", [id])?;
                conn.execute("DELETE FROM users WHERE id=?1", [id])?;
                Ok(UserDeleteResult::Deleted)
            }
        }
    }

    pub fn authorizations_for_user(&self, user_id: i64) -> Result<Option<Vec<UserProxyAuthorizationItem>>> {
        let conn = self.conn();
        let exists: bool =
            conn.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE id=?1)", [user_id], |r| r.get(0))?;
        if !exists {
            return Ok(None);
        }
        let mut stmt = conn.prepare(
            "SELECT p.id,p.node_id,p.name,p.protocol,p.address_type,p.address,p.port,p.enabled,
                    p.include_node_name,
                    a.enabled,a.auth
             FROM user_proxy_authorizations a JOIN proxies p ON p.id=a.proxy_id
             WHERE a.user_id=?1 AND a.direct_visible=1 ORDER BY p.id",
        )?;
        let rows = stmt
            .query_map([user_id], |r| {
                Ok(UserProxyAuthorizationItem {
                    proxy: ProxySummary {
                        id: r.get(0)?,
                        node_id: r.get(1)?,
                        name: r.get(2)?,
                        protocol: r.get(3)?,
                        address_type: r.get(4)?,
                        address: r.get(5)?,
                        port: r.get(6)?,
                        enabled: r.get(7)?,
                        include_node_name: r.get(8)?,
                    },
                    access: AuthorizationSummary { enabled: r.get(9)?, auth: parse_json(r, 10)? },
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Some(rows))
    }

    pub fn put_authorization(
        &self,
        user_id: i64,
        proxy_id: i64,
        draft: &AuthorizationDraft,
    ) -> Result<std::result::Result<AuthorizationRecord, AuthorizationWriteIssue>> {
        let auth = draft.auth.as_ref().map(serde_json::to_string).transpose()?.unwrap_or_else(|| "{}".into());
        let conn = self.conn();
        let user_exists: bool =
            conn.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE id=?1)", [user_id], |r| r.get(0))?;
        if !user_exists {
            return Ok(Err(AuthorizationWriteIssue::UserNotFound));
        }
        let proxy_exists: bool =
            conn.query_row("SELECT EXISTS(SELECT 1 FROM proxies WHERE id=?1)", [proxy_id], |r| r.get(0))?;
        if !proxy_exists {
            return Ok(Err(AuthorizationWriteIssue::ProxyNotFound));
        }
        let now = Utc::now().timestamp();
        conn.execute(
            "INSERT INTO user_proxy_authorizations(user_id,proxy_id,enabled,auth,created_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,?5)
             ON CONFLICT(user_id,proxy_id) DO UPDATE SET enabled=excluded.enabled,
                 auth=CASE WHEN ?6 THEN excluded.auth ELSE user_proxy_authorizations.auth END,
                 updated_at=excluded.updated_at",
            params![user_id, proxy_id, draft.enabled, auth, now, draft.auth.is_some()],
        )?;
        let access = conn.query_row(
            "SELECT id,user_id,proxy_id,enabled,auth,created_at,updated_at
             FROM user_proxy_authorizations WHERE user_id=?1 AND proxy_id=?2",
            params![user_id, proxy_id],
            |r| {
                Ok(AuthorizationRecord {
                    id: r.get(0)?,
                    user_id: r.get(1)?,
                    proxy_id: r.get(2)?,
                    enabled: r.get(3)?,
                    auth: parse_json(r, 4)?,
                    created_at: r.get(5)?,
                    updated_at: r.get(6)?,
                })
            },
        )?;
        Ok(Ok(access))
    }

    pub fn delete_authorization(&self, user_id: i64, proxy_id: i64) -> Result<bool> {
        Ok(self.conn().execute(
            "DELETE FROM user_proxy_authorizations WHERE user_id=?1 AND proxy_id=?2",
            params![user_id, proxy_id],
        )? > 0)
    }

    /// Replaces all authorizations for one user atomically and returns the
    /// distinct nodes whose generated configuration may have changed.
    pub fn replace_authorizations(
        &self,
        user_id: i64,
        items: &[(i64, bool)],
    ) -> Result<std::result::Result<Vec<i64>, AuthorizationWriteIssue>> {
        self.replace_authorizations_with_policy(user_id, items, None)
    }

    pub fn replace_authorizations_with_policy(
        &self,
        user_id: i64,
        items: &[(i64, bool)],
        auto_authorize_new_proxies: Option<bool>,
    ) -> Result<std::result::Result<Vec<i64>, AuthorizationWriteIssue>> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let user_exists: bool =
            tx.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE id=?1)", [user_id], |r| r.get(0))?;
        if !user_exists {
            return Ok(Err(AuthorizationWriteIssue::UserNotFound));
        }

        let mut node_ids = std::collections::BTreeSet::new();
        {
            let mut stmt = tx.prepare(
                "SELECT DISTINCT p.node_id FROM user_proxy_authorizations a
                 JOIN proxies p ON p.id=a.proxy_id WHERE a.user_id=?1",
            )?;
            let rows = stmt.query_map([user_id], |r| r.get::<_, i64>(0))?;
            node_ids.extend(rows.collect::<rusqlite::Result<Vec<_>>>()?);
        }
        for (proxy_id, _) in items {
            let node_id: Option<i64> = tx
                .query_row("SELECT node_id FROM proxies WHERE id=?1", [proxy_id], |r| r.get(0))
                .optional()?;
            let Some(node_id) = node_id else {
                return Ok(Err(AuthorizationWriteIssue::ProxyNotFound));
            };
            node_ids.insert(node_id);
        }

        let now = Utc::now().timestamp();
        tx.execute("DELETE FROM user_proxy_authorizations WHERE user_id=?1", [user_id])?;
        for (proxy_id, enabled) in items {
            tx.execute(
                "INSERT INTO user_proxy_authorizations(user_id,proxy_id,enabled,auth,created_at,updated_at)
                 VALUES(?1,?2,?3,'{}',?4,?4)",
                params![user_id, proxy_id, enabled, now],
            )?;
        }
        {
            let mut stmt=tx.prepare("SELECT DISTINCT p.node_id FROM user_proxy_authorizations a JOIN proxies p ON p.id=a.proxy_id WHERE a.user_id=?1")?;
            node_ids.extend(
                stmt.query_map([user_id], |r| r.get::<_, i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?,
            );
        }
        if let Some(enabled) = auto_authorize_new_proxies {
            tx.execute(
                "UPDATE users SET auto_authorize_new_proxies=?2,updated_at=?3 WHERE id=?1",
                params![user_id, enabled, now],
            )?;
        }
        tx.commit()?;
        Ok(Ok(node_ids.into_iter().collect()))
    }

    /// Returns expired users still authorized on this node. The caller invokes
    /// this only after a traffic counter changes, avoiding a periodic user scan.
    pub fn expired_authorized_usernames_for_node(
        &self,
        node_id: i64,
        now: i64,
    ) -> Result<std::collections::HashSet<String>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT DISTINCT u.username FROM users u
             JOIN user_proxy_authorizations a ON a.user_id=u.id
             JOIN proxies p ON p.id=a.proxy_id
             WHERE p.node_id=?1 AND p.protocol IN ('vless','hysteria2','snell') AND p.enabled=1 AND a.enabled=1 AND u.enabled=1
               AND u.expires_at IS NOT NULL AND u.expires_at<=?2",
        )?;
        let rows = stmt.query_map(params![node_id, now], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<std::collections::HashSet<_>>>()?)
    }

    /// Only active authorizations are materialized into a generated inbound.
    pub fn active_users_for_proxy(&self, proxy_id: i64, now: i64) -> Result<Vec<serde_json::Value>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT u.username,u.uuid,a.auth FROM user_proxy_authorizations a JOIN users u ON u.id=a.user_id
             WHERE a.proxy_id=?1 AND a.enabled=1 AND u.enabled=1
               AND (u.expires_at IS NULL OR u.expires_at>?2)
             ORDER BY a.id",
        )?;
        let rows = stmt
            .query_map(params![proxy_id, now], |r| {
                let username: String = r.get(0)?;
                let uuid: String = r.get(1)?;
                let mut auth = parse_json(r, 2)?;
                if let Some(object) = auth.as_object_mut() {
                    object.insert("name".into(), username.into());
                    object.insert("uuid".into(), uuid.into());
                }
                Ok(auth)
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }
}

impl Db {
    pub fn entry_preferences(&self, user: i64) -> Result<EntryPreferences> {
        Ok(self
            .all_entry_preferences(user)?
            .into_iter()
            .filter_map(|(key, pref)| super::external::internal_entry_id(&key).map(|id| (id, pref)))
            .collect())
    }

    pub fn save_entry_preferences(
        &self,
        user: i64,
        id: i64,
        hidden: Option<bool>,
        name: Option<String>,
    ) -> Result<()> {
        if !self.active_user_portal_proxies(user, Utc::now().timestamp())?.iter().any(|p| p.id == id) {
            refuse!("入口不存在或未授权");
        }
        self.write_entry_preference(user, &super::external::internal_entry_key(id), hidden, name)
    }
}

use axum::routing::{delete, get, post, put};
use axum::Router;

use crate::release_assets::{agent_binary, install_script, sing_box_asset};
use crate::{agent_ws, api, auth, components, compressible, frontend, notify, Shared};

pub(super) fn router(app: Shared) -> Router {
    Router::new()
        // Read paths; the public page reaches these unauthenticated.
        .route("/api/nodes/{id}/components", get(components::get).put(components::save))
        .route("/api/me", get(api::me))
        .route("/api/nodes", get(api::nodes))
        .route("/api/nodes/{id}/metrics", get(api::metrics))
        .route("/api/ws", get(api::live_ws))
        .route("/api/themes/{short}/config", get(api::theme_config))
        // Sign-in.
        .route("/api/auth/login", post(auth::login))
        .route("/api/admin/auth/login", post(auth::login))
        .route("/api/user/auth/login", post(auth::user_login))
        .route("/api/auth/logout", post(auth::logout))
        .route("/api/auth/github", get(auth::github_start))
        .route("/api/auth/github/callback", get(auth::github_callback))
        // Panel.
        .route("/api/nodes", post(api::create_node))
        .route("/api/register-window", post(api::open_register).delete(api::close_register))
        .route("/api/nodes/order", put(api::reorder_nodes))
        .route("/api/nodes/batch", put(api::update_nodes))
        .route("/api/nodes/{id}", put(api::update_node).delete(api::delete_node))
        .route("/api/nodes/{id}/token", get(api::node_token).post(api::reset_token))
        .route("/api/nodes/{id}/traffic", put(api::patch_traffic))
        .route("/api/nodes/{id}/ping-tasks", put(api::set_node_ping_tasks))
        .route("/api/ping-tasks", get(api::ping_tasks).post(api::save_ping_task))
        .route("/api/ping-tasks/order", put(api::reorder_ping_tasks))
        .route("/api/ping-tasks/{id}", delete(api::delete_ping_task))
        .route("/api/sessions", get(api::sessions))
        .route("/api/sessions/{id}", delete(api::delete_session))
        .route("/api/settings", get(api::settings).put(api::save_settings))
        .route("/api/version", get(api::versions))
        .route("/api/notify/test", post(notify::test))
        .route("/api/themes", get(api::themes))
        .route("/api/themes/{short}", delete(api::delete_theme))
        .route("/api/themes/{short}/preview", get(api::theme_preview))
        .route("/api/themes/{short}/update", post(api::update_theme))
        // Not under /api/themes/: a fixed segment there would shadow the theme
        // of that name for the routes keyed by `{short}`.
        .route("/api/theme-install", post(api::install_theme))
        .route("/api/themes/{short}/config", put(api::save_theme_config))
        .route("/api/db", get(api::db_stats))
        .route("/api/db/backup", get(api::db_backup))
        .route("/api/db/vacuum", post(api::db_vacuum))
        .fallback(frontend::serve)
        // Every body above is a JSON form of a few KiB at most. The ceiling also
        // bounds a theme's saved settings, which anonymous callers read back.
        .layer(tower_http::limit::RequestBodyLimitLayer::new(64 * 1024))
        // The two chunked uploads, merged after that layer rather than beneath
        // it. They raise the ceiling on a single request to `api::MAX_CHUNK`,
        // not on the file behind it: a 1 GiB backup arrives as 256 of the
        // panel's 4 MiB pieces, so no reverse proxy needs to know the database
        // size. The whole-file ceilings live on `total` and are checked on the
        // first request.
        .merge(
            Router::new()
                .route("/api/db/restore", post(api::db_restore))
                .route("/api/themes", post(api::upload_theme))
                .layer(tower_http::limit::RequestBodyLimitLayer::new(api::MAX_CHUNK))
                .with_state(app.clone()),
        )
        .merge(
            Router::new()
                .route("/api/user/me", get(api::user_me))
                .route("/api/user/me/proxies", get(api::user_proxies))
                .route(
                    "/api/user/me/proxies/{id}/preferences",
                    axum::routing::patch(api::save_user_entry_preference),
                )
                .route("/api/user/me/proxies/order", put(api::reorder_user_entries))
                .route("/api/user/me/subscription", get(api::user_subscription_links))
                .route("/api/user/me/subscription-token", post(api::rotate_user_subscription_token))
                .route("/api/subscriptions/{token}/{format}", get(api::subscription))
                .layer(tower_http::limit::RequestBodyLimitLayer::new(64 * 1024))
                .layer(axum::middleware::map_response(api::api_json_errors))
                .with_state(app.clone()),
        )
        // Command parameters may contain the Agent's 1 MiB config string. The
        // larger bound is isolated to these routes; all other API bodies retain
        // the 64 KiB ceiling above.
        .merge(
            Router::new()
                .route("/api/nodes/{id}/commands", post(api::create_command))
                .route("/api/nodes/{id}/commands/{command_id}", get(api::command_status))
                .layer(tower_http::limit::RequestBodyLimitLayer::new(8 * 1024 * 1024))
                .with_state(app.clone()),
        )
        .merge(
            Router::new()
                .route("/api/external-proxies", get(api::list_external))
                .route("/api/external-proxies/preview", post(api::preview_external))
                .route("/api/external-proxies/import", post(api::import_external))
                .route(
                    "/api/external-proxies/{id}",
                    get(api::get_external).put(api::update_external).delete(api::delete_external),
                )
                .layer(axum::extract::DefaultBodyLimit::max(8 * 1024 * 1024))
                .layer(tower_http::limit::RequestBodyLimitLayer::new(8 * 1024 * 1024))
                .layer(axum::middleware::map_response(api::external_no_store))
                .layer(axum::middleware::map_response(api::api_json_errors))
                .with_state(app.clone()),
        )
        // Resource V1 APIs have a JSON error contract. Keep their body limit
        // and response mapper scoped so legacy endpoints retain text errors.
        .merge(
            Router::new()
                .route(
                    "/api/users/{id}/external-proxies",
                    get(api::get_external_access).put(api::save_external_access),
                )
                .route("/api/proxies", get(api::list_all_proxies))
                .route("/api/proxies/order", put(api::reorder_proxies))
                .route("/api/proxy-list/order", get(api::proxy_list_order).put(api::save_proxy_list_order))
                .route("/api/nodes/{id}/proxies", get(api::list_proxies).post(api::create_proxy))
                .route("/api/nodes/{id}/singbox/config/preview", get(api::preview_singbox_config))
                .route("/api/nodes/{id}/singbox/config/status", get(api::config_sync_status))
                .route("/api/nodes/{id}/singbox/config/check", post(api::check_singbox_config))
                .route("/api/nodes/{id}/singbox/config/apply", post(api::apply_singbox_config))
                .route(
                    "/api/proxies/{id}",
                    get(api::get_proxy).put(api::update_proxy).delete(api::delete_proxy),
                )
                .route("/api/users", get(api::list_users).post(api::create_user))
                .route("/api/proxy-traffic/summary", get(api::proxy_traffic_overview))
                .route("/api/proxy-traffic/user-summary-rows", get(api::proxy_traffic_user_summary_rows))
                .route("/api/proxy-traffic/user-rows", get(api::proxy_traffic_user_rows))
                .route("/api/proxy-traffic/node-rows", get(api::proxy_traffic_node_rows))
                .route("/api/proxy-traffic/users", get(api::proxy_user_traffic))
                .route("/api/proxy-traffic/users/{id}", get(api::proxy_user_traffic_by_node))
                .route("/api/proxy-traffic/users/{id}/reset", post(api::reset_proxy_user_traffic))
                .route("/api/proxy-traffic/nodes", get(api::proxy_node_traffic))
                .route("/api/proxy-traffic/nodes/{id}/reset", post(api::reset_proxy_node_traffic))
                .route("/api/users/{id}", get(api::get_user).put(api::update_user).delete(api::delete_user))
                .route(
                    "/api/users/{user_id}/proxies",
                    get(api::get_user_authorizations).put(api::replace_user_authorizations),
                )
                .route("/api/users/{user_id}/uuid", post(api::reset_user_uuid))
                .route(
                    "/api/users/{user_id}/proxies/{proxy_id}",
                    put(api::put_user_proxy).delete(api::delete_user_proxy),
                )
                .layer(tower_http::limit::RequestBodyLimitLayer::new(64 * 1024))
                .layer(axum::middleware::map_response(api::api_json_errors))
                .with_state(app.clone()),
        )
        .layer(axum::middleware::from_fn(api::same_origin_writes))
        .layer(axum::middleware::map_response(api::plain_errors))
        // Agents, merged after those layers: `install.sh` and the agent print these
        // replies beside their own English output, so they are left as written.
        .merge(
            Router::new()
                .route("/api/agent/ws", get(agent_ws::handler))
                .route("/api/agent/echo", get(agent_ws::echo))
                .route("/api/agent/components", get(components::installer))
                .route("/api/agent/register", post(api::agent_register))
                .route("/install.sh", get(install_script))
                .route("/agent/{arch}", get(agent_binary))
                .route("/sing-box/{asset}", get(sing_box_asset))
                .layer(tower_http::limit::RequestBodyLimitLayer::new(64 * 1024))
                .with_state(app.clone()),
        )
        .layer(tower_http::compression::CompressionLayer::new().compress_when(compressible()))
        .with_state(app)
}

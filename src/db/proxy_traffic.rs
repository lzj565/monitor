use super::*;

impl Db {
    pub fn proxy_user_traffic(&self) -> Result<Vec<ProxyUserTrafficSummary>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT u.id,u.username,COALESCE(SUM(t.uplink_bytes),0),COALESCE(SUM(t.downlink_bytes),0),
                    MAX(t.last_seen_at),MAX(t.reset_at),u.traffic_limit
             FROM users u LEFT JOIN proxy_user_traffic t ON t.user_id=u.id
             GROUP BY u.id ORDER BY u.id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(ProxyUserTrafficSummary {
                    user_id: r.get(0)?,
                    username: r.get(1)?,
                    uplink_bytes: r.get(2)?,
                    downlink_bytes: r.get(3)?,
                    last_seen_at: r.get(4)?,
                    reset_at: r.get(5)?,
                    traffic_limit: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn proxy_traffic_user_summary_rows(
        &self,
        query: Option<&str>,
        page: i64,
        page_size: i64,
        now: i64,
    ) -> Result<ProxyTrafficPage<ProxyTrafficUserSummaryRow>> {
        let conn = self.conn();
        let pattern = query.map(|q| format!("%{q}%"));
        let today =
            DateTime::from_timestamp(now, 0).context("invalid timestamp")?.with_timezone(&Local).date_naive();
        let total = conn.query_row(
            "SELECT COUNT(*) FROM users WHERE (?1 IS NULL OR username LIKE ?1 COLLATE NOCASE)",
            [&pattern],
            |r| r.get(0),
        )?;
        let mut stmt = conn.prepare(
            "SELECT u.id,u.username,COALESCE(SUM(t.uplink_bytes),0) AS up,
                    COALESCE(SUM(t.downlink_bytes),0) AS down,u.traffic_limit,u.traffic_reset_day
             FROM users u LEFT JOIN proxy_user_traffic t ON t.user_id=u.id
             WHERE (?1 IS NULL OR u.username LIKE ?1 COLLATE NOCASE)
             GROUP BY u.id ORDER BY up+down DESC,u.id LIMIT ?2 OFFSET ?3",
        )?;
        let items = stmt
            .query_map(params![pattern, page_size, (page - 1).saturating_mul(page_size)], |r| {
                let uplink_bytes: i64 = r.get(2)?;
                let downlink_bytes: i64 = r.get(3)?;
                Ok(ProxyTrafficUserSummaryRow {
                    user_id: r.get(0)?,
                    username: r.get(1)?,
                    uplink_bytes,
                    downlink_bytes,
                    total_bytes: uplink_bytes.saturating_add(downlink_bytes),
                    traffic_limit: r.get(4)?,
                    next_reset_date: next_user_reset_date(today, r.get(5)?),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(ProxyTrafficPage { items, page, page_size, total })
    }

    pub fn proxy_user_traffic_by_node(&self, user_id: i64) -> Result<Vec<ProxyUserTrafficByNode>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT t.user_id,t.node_id,n.name,t.uplink_bytes,t.downlink_bytes,t.last_seen_at,t.reset_at
             FROM proxy_user_traffic t JOIN node n ON n.id=t.node_id
             WHERE t.user_id=?1 ORDER BY n.sort,n.id",
        )?;
        let rows = stmt
            .query_map([user_id], |r| {
                Ok(ProxyUserTrafficByNode {
                    user_id: r.get(0)?,
                    node_id: r.get(1)?,
                    node_name: r.get(2)?,
                    uplink_bytes: r.get(3)?,
                    downlink_bytes: r.get(4)?,
                    last_seen_at: r.get(5)?,
                    reset_at: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn proxy_node_traffic(&self) -> Result<Vec<ProxyNodeTrafficSummary>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT n.id,n.name,COALESCE(t.uplink_bytes,0),COALESCE(t.downlink_bytes,0),t.last_seen_at,t.reset_at
             FROM node n LEFT JOIN proxy_node_traffic t ON t.node_id=n.id ORDER BY n.sort,n.id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(ProxyNodeTrafficSummary {
                    node_id: r.get(0)?,
                    node_name: r.get(1)?,
                    uplink_bytes: r.get(2)?,
                    downlink_bytes: r.get(3)?,
                    last_seen_at: r.get(4)?,
                    reset_at: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Overview totals use the user table as the single business-traffic
    /// dimension. `active_users` means sampled recently, not necessarily
    /// transferring bytes at this instant.
    pub fn proxy_traffic_overview(&self, active_since: i64) -> Result<ProxyTrafficOverview> {
        let conn = self.conn();
        let (uplink_bytes, downlink_bytes, active_users) = conn.query_row(
            "SELECT COALESCE(SUM(uplink_bytes),0),COALESCE(SUM(downlink_bytes),0),
                    COUNT(DISTINCT CASE WHEN last_seen_at>=?1 THEN user_id END)
             FROM proxy_user_traffic",
            [active_since],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)),
        )?;
        Ok(ProxyTrafficOverview {
            uplink_bytes,
            downlink_bytes,
            total_bytes: uplink_bytes.saturating_add(downlink_bytes),
            active_users,
        })
    }

    /// Stored user counters at their native `(user_id,node_id)` granularity.
    pub fn proxy_traffic_user_rows(
        &self,
        query: Option<&str>,
        node_id: Option<i64>,
        sort: &str,
        descending: bool,
        page: i64,
        page_size: i64,
    ) -> Result<ProxyTrafficPage<ProxyTrafficUserRow>> {
        let conn = self.conn();
        let pattern = query.map(str::trim).filter(|q| !q.is_empty()).map(|q| format!("%{q}%"));
        let total: i64 = conn.query_row(
            "SELECT COUNT(*) FROM proxy_user_traffic t
             JOIN users u ON u.id=t.user_id JOIN node n ON n.id=t.node_id
             WHERE (?1 IS NULL OR t.node_id=?1)
               AND (?2 IS NULL OR u.username LIKE ?2 COLLATE NOCASE OR n.name LIKE ?2 COLLATE NOCASE)",
            params![node_id, pattern],
            |r| r.get(0),
        )?;
        let order_by = traffic_order_by(sort, descending, "t.uplink_bytes", "t.downlink_bytes");
        let sql = format!(
            "SELECT t.user_id,u.username,t.node_id,n.name,t.uplink_bytes,t.downlink_bytes,t.last_seen_at
             FROM proxy_user_traffic t
             JOIN users u ON u.id=t.user_id JOIN node n ON n.id=t.node_id
             WHERE (?1 IS NULL OR t.node_id=?1)
               AND (?2 IS NULL OR u.username LIKE ?2 COLLATE NOCASE OR n.name LIKE ?2 COLLATE NOCASE)
             ORDER BY {order_by},t.user_id,t.node_id LIMIT ?3 OFFSET ?4"
        );
        let mut stmt = conn.prepare(&sql)?;
        let offset = page.saturating_sub(1).saturating_mul(page_size);
        let items = stmt
            .query_map(params![node_id, pattern, page_size, offset], |r| {
                let uplink_bytes: i64 = r.get(4)?;
                let downlink_bytes: i64 = r.get(5)?;
                Ok(ProxyTrafficUserRow {
                    user_id: r.get(0)?,
                    username: r.get(1)?,
                    node_id: r.get(2)?,
                    node_name: r.get(3)?,
                    uplink_bytes,
                    downlink_bytes,
                    total_bytes: uplink_bytes.saturating_add(downlink_bytes),
                    last_seen_at: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(ProxyTrafficPage { items, page, page_size, total })
    }

    /// One row per server hosting proxies, backed by `proxy_node_traffic`.
    /// Protocol metadata is an aggregate of the configured proxies on that
    /// server; traffic itself is never inferred from user counters.
    pub fn proxy_traffic_node_rows(
        &self,
        query: Option<&str>,
        node_id: Option<i64>,
        sort: &str,
        descending: bool,
        pagination: (i64, i64),
        include_proxies: bool,
    ) -> Result<ProxyTrafficPage<ProxyTrafficNodeRow>> {
        let (page, page_size) = pagination;
        let conn = self.conn();
        let pattern = query.map(str::trim).filter(|q| !q.is_empty()).map(|q| format!("%{q}%"));
        let scope = "(EXISTS(SELECT 1 FROM proxies p0 WHERE p0.node_id=n.id) OR t.node_id IS NOT NULL)";
        let total_sql = format!(
            "SELECT COUNT(*) FROM node n LEFT JOIN proxy_node_traffic t ON t.node_id=n.id
             WHERE {scope} AND (?1 IS NULL OR n.id=?1) AND (?2 IS NULL OR n.name LIKE ?2 COLLATE NOCASE)"
        );
        let total: i64 = conn.query_row(&total_sql, params![node_id, pattern], |r| r.get(0))?;
        let order_by =
            traffic_order_by(sort, descending, "COALESCE(t.uplink_bytes,0)", "COALESCE(t.downlink_bytes,0)");
        let sql = format!(
            "SELECT n.id,n.name,COALESCE(t.uplink_bytes,0),COALESCE(t.downlink_bytes,0),t.last_seen_at,
                    GROUP_CONCAT(DISTINCT p.protocol)
             FROM node n LEFT JOIN proxy_node_traffic t ON t.node_id=n.id
             LEFT JOIN proxies p ON p.node_id=n.id AND p.enabled=1
             WHERE {scope} AND (?1 IS NULL OR n.id=?1) AND (?2 IS NULL OR n.name LIKE ?2 COLLATE NOCASE)
             GROUP BY n.id ORDER BY {order_by},n.sort,n.id LIMIT ?3 OFFSET ?4"
        );
        let mut stmt = conn.prepare(&sql)?;
        let offset = page.saturating_sub(1).saturating_mul(page_size);
        let mut items: Vec<ProxyTrafficNodeRow> = stmt
            .query_map(params![node_id, pattern, page_size, offset], |r| {
                let uplink_bytes: i64 = r.get(2)?;
                let downlink_bytes: i64 = r.get(3)?;
                let protocols: Option<String> = r.get(5)?;
                Ok(ProxyTrafficNodeRow {
                    proxies: Vec::new(),
                    node_id: r.get(0)?,
                    node_name: r.get(1)?,
                    protocols: protocols
                        .unwrap_or_default()
                        .split(',')
                        .filter(|protocol| !protocol.is_empty())
                        .map(str::to_owned)
                        .collect(),
                    uplink_bytes,
                    downlink_bytes,
                    total_bytes: uplink_bytes.saturating_add(downlink_bytes),
                    last_seen_at: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        if include_proxies && !items.is_empty() {
            let ids = items.iter().map(|row| row.node_id.to_string()).collect::<Vec<_>>().join(",");
            let sql = format!(
                "SELECT node_id,id,name,protocol,enabled,include_node_name
                 FROM proxies WHERE node_id IN ({ids}) ORDER BY id"
            );
            let mut stmt = conn.prepare(&sql)?;
            let mut proxies = HashMap::<i64, Vec<TrafficProxySummary>>::new();
            for row in stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    TrafficProxySummary {
                        id: r.get(1)?,
                        name: r.get(2)?,
                        protocol: r.get(3)?,
                        enabled: r.get(4)?,
                        include_node_name: r.get(5)?,
                    },
                ))
            })? {
                let (id, proxy) = row?;
                proxies.entry(id).or_default().push(proxy);
            }
            for row in &mut items {
                row.proxies = proxies.remove(&row.node_id).unwrap_or_default();
            }
        }
        Ok(ProxyTrafficPage { items, page, page_size, total })
    }

    pub fn reset_due_user_traffic(&self, now: i64) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        reset_due_user_traffic(&tx, now)?;
        tx.commit()?;
        Ok(())
    }

    pub fn reset_proxy_user_traffic(&self, user_id: i64, now: i64) -> Result<bool> {
        let conn = self.conn();
        let exists: bool =
            conn.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE id=?1)", [user_id], |r| r.get(0))?;
        if !exists {
            return Ok(false);
        }
        conn.execute(
            "UPDATE proxy_user_traffic SET uplink_bytes=0,downlink_bytes=0,reset_at=?2,updated_at=?2
             WHERE user_id=?1",
            params![user_id, now],
        )?;
        Ok(true)
    }

    pub fn reset_proxy_node_traffic(&self, node_id: i64, now: i64) -> Result<bool> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let exists: bool =
            tx.query_row("SELECT EXISTS(SELECT 1 FROM node WHERE id=?1)", [node_id], |r| r.get(0))?;
        if !exists {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO proxy_node_traffic(node_id,uplink_bytes,downlink_bytes,reset_at,created_at,updated_at)
             VALUES(?1,0,0,?2,?2,?2)
             ON CONFLICT(node_id) DO UPDATE SET uplink_bytes=0,downlink_bytes=0,reset_at=excluded.reset_at,
                                                updated_at=excluded.updated_at",
            params![node_id, now],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Books one complete Core snapshot atomically. Missing counters for a
    /// currently configured user or inbound are zero; the first observation
    /// establishes a baseline and contributes no historical Core bytes.
    pub fn record_proxy_traffic(
        &self,
        node_id: i64,
        users: &HashMap<String, ProxyTrafficCounter>,
        inbounds: &HashMap<String, ProxyTrafficCounter>,
        now: i64,
    ) -> Result<()> {
        anyhow::ensure!(
            users.values().chain(inbounds.values()).all(|c| c.uplink >= 0 && c.downlink >= 0),
            "Core traffic counters must be non-negative"
        );
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        reset_due_user_traffic(&tx, now)?;
        let proxy_ids = {
            let mut stmt = tx.prepare(
                "SELECT id FROM proxies WHERE node_id=?1 AND enabled=1 AND protocol IN ('vless','hysteria2','snell') ORDER BY id",
            )?;
            let rows = stmt.query_map([node_id], |r| r.get::<_, i64>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let configured_users = {
            let mut stmt = tx.prepare(
                "SELECT DISTINCT u.id,u.username FROM users u
                 JOIN user_proxy_authorizations a ON a.user_id=u.id
                 JOIN proxies p ON p.id=a.proxy_id
                 WHERE p.node_id=?1 AND p.protocol IN ('vless','hysteria2','snell') AND p.enabled=1 AND a.enabled=1 AND u.enabled=1
                       AND (u.expires_at IS NULL OR u.expires_at>?2)
                 ORDER BY u.id",
            )?;
            let rows =
                stmt.query_map(params![node_id, now], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let mut inbound_total = ProxyTrafficCounter::default();
        for proxy_id in proxy_ids {
            let tag = format!("proxy-{proxy_id}");
            let reading = inbounds.get(&tag).copied().unwrap_or_default();
            inbound_total.uplink = inbound_total
                .uplink
                .checked_add(reading.uplink)
                .context("inbound uplink total exceeds SQLite integer range")?;
            inbound_total.downlink = inbound_total
                .downlink
                .checked_add(reading.downlink)
                .context("inbound downlink total exceeds SQLite integer range")?;
        }

        for (user_id, username) in configured_users {
            let current = users.get(&username).copied().unwrap_or_default();
            let previous: Option<(i64, i64, Option<i64>, Option<i64>)> = tx
                .query_row(
                    "SELECT uplink_bytes,downlink_bytes,last_uplink_counter,last_downlink_counter
                     FROM proxy_user_traffic WHERE user_id=?1 AND node_id=?2",
                    params![user_id, node_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let (total_up, total_down) = match previous {
                Some((up, down, last_up, last_down)) => (
                    up.checked_add(counter_delta(current.uplink, last_up))
                        .context("user uplink total exceeds SQLite integer range")?,
                    down.checked_add(counter_delta(current.downlink, last_down))
                        .context("user downlink total exceeds SQLite integer range")?,
                ),
                None => (0, 0),
            };
            tx.execute(
                "INSERT INTO proxy_user_traffic(user_id,node_id,uplink_bytes,downlink_bytes,
                                                last_uplink_counter,last_downlink_counter,last_seen_at,created_at,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?7,?7)
                 ON CONFLICT(user_id,node_id) DO UPDATE SET uplink_bytes=excluded.uplink_bytes,
                     downlink_bytes=excluded.downlink_bytes,last_uplink_counter=excluded.last_uplink_counter,
                     last_downlink_counter=excluded.last_downlink_counter,last_seen_at=excluded.last_seen_at,
                     updated_at=excluded.updated_at",
                params![user_id, node_id, total_up, total_down, current.uplink, current.downlink, now],
            )?;
        }

        let previous: Option<(i64, i64, Option<i64>, Option<i64>)> = tx
            .query_row(
                "SELECT uplink_bytes,downlink_bytes,last_uplink_counter,last_downlink_counter
                 FROM proxy_node_traffic WHERE node_id=?1",
                [node_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let (total_up, total_down) = match previous {
            Some((up, down, last_up, last_down)) => (
                up.checked_add(counter_delta(inbound_total.uplink, last_up))
                    .context("node uplink total exceeds SQLite integer range")?,
                down.checked_add(counter_delta(inbound_total.downlink, last_down))
                    .context("node downlink total exceeds SQLite integer range")?,
            ),
            None => (0, 0),
        };
        tx.execute(
            "INSERT INTO proxy_node_traffic(node_id,uplink_bytes,downlink_bytes,last_uplink_counter,
                                             last_downlink_counter,last_seen_at,created_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?6,?6)
             ON CONFLICT(node_id) DO UPDATE SET uplink_bytes=excluded.uplink_bytes,
                 downlink_bytes=excluded.downlink_bytes,last_uplink_counter=excluded.last_uplink_counter,
                 last_downlink_counter=excluded.last_downlink_counter,last_seen_at=excluded.last_seen_at,
                 updated_at=excluded.updated_at",
            params![node_id, total_up, total_down, inbound_total.uplink, inbound_total.downlink, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn user_traffic_overview(&self, user_id: i64, reset_day: u32, now: i64) -> Result<serde_json::Value> {
        let conn = self.conn();
        let (up,down): (i64,i64) = conn.query_row(
            "SELECT COALESCE(SUM(uplink_bytes),0),COALESCE(SUM(downlink_bytes),0) FROM proxy_user_traffic WHERE user_id=?1",
            [user_id], |r| Ok((r.get(0)?,r.get(1)?)))?;
        let today =
            DateTime::from_timestamp(now, 0).context("invalid timestamp")?.with_timezone(&Local).date_naive();
        let next = next_user_reset_date(today, reset_day);
        Ok(serde_json::json!({
            "uplink_bytes": up, "downlink_bytes": down,
            "next_reset_date": next.map(|date| date.to_string()),
            "reset_days_remaining": next.map(|date| (date-today).num_days()),
        }))
    }
}

fn next_user_reset_date(today: chrono::NaiveDate, reset_day: u32) -> Option<chrono::NaiveDate> {
    if reset_day == 0 {
        return None;
    }
    (1..=32).map(|days| today + chrono::Days::new(days)).find(|date| period_start(*date, reset_day) == *date)
}

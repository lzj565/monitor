use super::*;

impl Db {
    /// Creates a node and returns its id.
    ///
    /// One transaction: `accumulate` reads the `traffic` row on every report, so
    /// a node lacking one cannot report. The node also takes every `auto_join`
    /// probe here, at most [`Self::MAX_PROBES_PER_NODE`] rows, a limit
    /// `save_ping_task` enforces.
    pub fn create_node(&self, n: &Node, token: &str) -> Result<i64> {
        self.create_node_with_components(n, token, &InstallChoices::default())
    }
    pub fn create_node_with_components(
        &self,
        n: &Node,
        token: &str,
        choices: &InstallChoices,
    ) -> Result<i64> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let id = next_id(&tx, "node")?;
        tx.execute(
            // A new node goes first, where the one who just added it looks. The
            // caller sends sort 0, which would tie with whatever the last reorder
            // placed first.
            "INSERT INTO node (id, name, token, sort, public, price, currency, billing_cycle,
                               expires_at, remark, traffic_limit, traffic_mode, traffic_reset_day, created_at,
                               group_name, traffic_reset_time, billing_timezone, traffic_base)
             VALUES (?14,?1,?2,(SELECT COALESCE(MIN(sort),1)-1 FROM node),?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?15,?16,?17)",
            params![
                n.name,
                token,
                n.public,
                n.price,
                n.currency,
                n.billing_cycle,
                n.expires_at,
                n.remark,
                n.traffic_limit,
                n.traffic_mode,
                n.traffic_reset_day,
                Utc::now().timestamp(),
                "",
                id,
                n.traffic_reset_time,
                n.billing_timezone,
                if n.traffic_base == 1000 { 1000 } else { 1024 }
            ],
        )?;
        // Created in a group, it joins that group's rows as a node moved into it
        // later would, rather than drag the group's tab to the front.
        if !n.group.is_empty() {
            Self::gather_into_group(&tx, &[id], &n.group)?;
            tx.execute("UPDATE node SET group_name=?1 WHERE id=?2", params![n.group, id])?;
        }
        // Only a registration without `--name` arrives unnamed; the panel
        // requires a name.
        if n.name.is_empty() {
            tx.execute("UPDATE node SET name = ?1 WHERE id = ?2", params![format!("节点 {id}"), id])?;
        }
        seed_components(&tx, id, choices)?;
        tx.execute("INSERT INTO traffic (node_id) VALUES (?1)", [id])?;
        tx.execute(
            "INSERT INTO ping_node (task_id, node_id) SELECT id, ?1 FROM ping_task WHERE auto_join",
            [id],
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// How many nodes were created at or after `ts`. Bounds what one registration
    /// window can add; see `api::REGISTER_LIMIT`.
    pub fn nodes_created_since(&self, ts: i64) -> Result<i64> {
        Ok(self.conn().query_row("SELECT COUNT(*) FROM node WHERE created_at >= ?1", [ts], |r| r.get(0))?)
    }

    /// Records when the node last reported, with the capacities that report
    /// carried. Written with each metric row and once more as the session ends,
    /// so an offline node shows the disk it last had rather than the one it
    /// connected with. A capacity absent from `metrics` keeps its stored value.
    pub fn touch_seen(&self, id: i64, ts: i64, metrics: &serde_json::Value) -> Result<()> {
        let n = |k: &str| metrics.get(k).and_then(serde_json::Value::as_i64);
        self.batched()?
            .prepare_cached(
                "UPDATE node SET last_seen=?2, mem_total=COALESCE(?3,mem_total),
                                 swap_total=COALESCE(?4,swap_total), disk_total=COALESCE(?5,disk_total)
                 WHERE id=?1",
            )?
            .execute(params![id, ts, n("mem_total"), n("swap_total"), n("disk_total")])?;
        Ok(())
    }

    /// False when no node has this id.
    pub fn update_node(&self, id: i64, n: &NodePatch) -> Result<bool> {
        self.update_nodes(&[id], n)
    }

    /// Applies one patch to every node in `ids` in a single transaction. False,
    /// with nothing written, when any of them no longer exists: a batch applied
    /// to part of what was selected would leave the panel to work out which part.
    pub fn update_nodes(&self, ids: &[i64], n: &NodePatch) -> Result<bool> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        if let Some(group) = n.group.as_deref().filter(|g| !g.is_empty()) {
            Self::gather_into_group(&tx, ids, group)?;
        }
        {
            let mut update = tx.prepare(
                "UPDATE node SET name=COALESCE(?2,name), public=COALESCE(?3,public),
                                 price=COALESCE(?4,price), currency=COALESCE(?5,currency),
                                 billing_cycle=COALESCE(?6,billing_cycle),
                                 expires_at=CASE WHEN ?7 THEN ?8 ELSE expires_at END,
                                 remark=COALESCE(?9,remark), traffic_limit=COALESCE(?10,traffic_limit),
                                 traffic_mode=COALESCE(?11,traffic_mode),
                                 traffic_reset_day=COALESCE(?12,traffic_reset_day),
                                 notify=COALESCE(?13,notify), country_pin=COALESCE(?14,country_pin),
                                 ipv4_pin=COALESCE(?15,ipv4_pin), ipv6_pin=COALESCE(?16,ipv6_pin),
                                 group_name=COALESCE(?17,group_name),
                                 public_remark=COALESCE(?18,public_remark),
                                 traffic_reset_time=COALESCE(?19,traffic_reset_time),
                                 billing_timezone=COALESCE(?20,billing_timezone),
                                 traffic_base=COALESCE(?21,traffic_base)
                 WHERE id=?1",
            )?;
            for id in ids {
                let found = update.execute(params![
                    id,
                    n.name,
                    n.public,
                    n.price,
                    n.currency,
                    n.billing_cycle,
                    n.expires_at.is_some(),
                    n.expires_at.as_ref().and_then(|v| v.as_deref()),
                    n.remark,
                    n.traffic_limit,
                    n.traffic_mode,
                    n.traffic_reset_day,
                    n.notify,
                    n.country_pin,
                    n.ipv4_pin,
                    n.ipv6_pin,
                    n.group,
                    n.public_remark,
                    n.traffic_reset_time,
                    n.billing_timezone,
                    n.traffic_base
                ])?;
                // Dropping the transaction uncommitted rolls back the nodes
                // already updated.
                if found == 0 {
                    return Ok(false);
                }
            }
        }
        tx.commit()?;
        Ok(true)
    }

    /// Moves nodes about to enter `group` behind its last member, or to the end of
    /// the list when it has none. Themes order groups by first appearance, so a
    /// node entering from elsewhere in the list would otherwise drag its group's
    /// tab along. A whole group taking a new name stays where it is.
    fn gather_into_group(tx: &rusqlite::Transaction, ids: &[i64], group: &str) -> Result<()> {
        let list = tx
            .prepare("SELECT id, group_name FROM node ORDER BY sort, id")?
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let (entering, mut rest): (Vec<_>, Vec<_>) =
            list.into_iter().partition(|(id, from)| ids.contains(id) && from != group);
        let Some((_, first)) = entering.first() else { return Ok(()) };
        let renamed = !first.is_empty()
            && entering.iter().all(|(_, from)| from == first)
            && !rest.iter().any(|(_, g)| g == first || g == group);
        if renamed {
            return Ok(());
        }
        let at = rest.iter().rposition(|(_, g)| g == group).map_or(rest.len(), |last| last + 1);
        rest.splice(at..at, entering);
        let mut update = tx.prepare("UPDATE node SET sort=?2 WHERE id=?1")?;
        for (sort, (id, _)) in rest.iter().enumerate() {
            update.execute(params![id, sort as i64])?;
        }
        Ok(())
    }

    pub fn set_expiry(&self, id: i64, date: &str) -> Result<()> {
        self.conn().execute("UPDATE node SET expires_at=?2 WHERE id=?1", params![id, date])?;
        Ok(())
    }

    pub fn set_down_since(&self, id: i64, ts: i64) -> Result<()> {
        self.conn().execute("UPDATE node SET down_since=?2 WHERE id=?1", params![id, ts])?;
        Ok(())
    }

    pub fn reorder_nodes(&self, ids: &[i64]) -> Result<()> {
        self.reorder("node", ids)
    }

    pub fn reorder_proxies(&self, ids: &[i64]) -> Result<()> {
        self.reorder("proxies", ids)
    }

    pub fn reorder_ping_tasks(&self, ids: &[i64]) -> Result<()> {
        self.reorder("ping_task", ids)
    }

    /// Renumbers `sort` from a list that must name every row exactly once, so a
    /// tab that missed an insert or a delete cannot renumber around it.
    pub(super) fn reorder(&self, table: &str, ids: &[i64]) -> Result<()> {
        let unique: HashSet<_> = ids.iter().collect();
        if unique.len() != ids.len() {
            refuse!("排序里有重复的条目");
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let count: i64 = tx.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?;
        if count as usize != ids.len() {
            refuse!("列表已在别处改动，刷新后再排序");
        }
        let sql = format!("UPDATE {table} SET sort=?2 WHERE id=?1");
        for (sort, id) in ids.iter().enumerate() {
            if tx.execute(&sql, params![id, sort as i64])? != 1 {
                refuse!("列表已在别处改动，刷新后再排序");
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// False when no node has this id.
    pub fn delete_node(&self, id: i64) -> Result<bool> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM user_entry_preferences WHERE entry_key IN (SELECT 'proxy:'||id FROM proxies WHERE node_id=?1)",[id])?;
        tx.execute("DELETE FROM ping_record WHERE node_id=?1", [id])?;
        let deleted = tx.execute("DELETE FROM node WHERE id=?1", [id])? > 0;
        tx.commit()?;
        Ok(deleted)
    }

    /// Replaces a node's token, which immediately locks out the old one. False
    /// when no node has this id.
    pub fn reset_token(&self, id: i64, token: &str) -> Result<bool> {
        Ok(self.conn().execute("UPDATE node SET token=?2 WHERE id=?1", params![id, token])? > 0)
    }

    pub fn node_by_token(&self, token: &str) -> Result<Option<i64>> {
        Ok(self.conn().query_row("SELECT id FROM node WHERE token = ?1", [token], |r| r.get(0)).optional()?)
    }

    /// Stores the facts an agent sends on connect and again whenever they change,
    /// and reports whether the node still requires a country lookup for `source`,
    /// the address `agent_ws::country_source` chose. An empty `source` has no
    /// country and is never owed one. Capacities are not among them, even where an agent still
    /// sends them: they change with every mount, and [`Db::touch_seen`] keeps
    /// them from the reports.
    ///
    /// A new source invalidates the previous country, so the two move together in
    /// one statement: `SET` reads the row as it was, so the comparison is against
    /// the stored address rather than the one being written. The pair replaced
    /// moves to `country_prev_ip` / `country_prev` if it had an answer, and a
    /// source equal to that address takes its answer back without a lookup.
    pub fn save_facts(&self, id: i64, f: &serde_json::Value, ip: &str, source: &str) -> Result<bool> {
        // Six of these -- os, kernel, arch, virt, cpu_name, agent_version -- go
        // straight into the anonymous public frame, which is rebuilt and pushed to
        // every viewer every two seconds, so without a ceiling one node would
        // determine that frame's size. 128 rather than 64: a real PRETTY_NAME runs
        // to about 60 characters and a CPU model to about 50.
        let s = |k: &str| reported_text(f.get(k).and_then(|v| v.as_str()).unwrap_or(""), 128);
        let n = |k: &str| f.get(k).and_then(|v| v.as_i64()).unwrap_or(0);
        let conn = self.conn();
        conn.execute(
            "UPDATE node SET hostname=?2, os=?3, kernel=?4, arch=?5, virt=?6, cpu_name=?7,
                             cpu_cores=?8, agent_version=?9, ip=?10, ipv4=?11, ipv6=?12, country_ip=?13,
                             country=CASE WHEN country_ip=?13 THEN country
                                          WHEN country_prev_ip=?13 THEN country_prev ELSE '' END,
                             country_prev_ip=CASE WHEN country_ip=?13 OR country='' THEN country_prev_ip
                                                  ELSE country_ip END,
                             country_prev=CASE WHEN country_ip=?13 OR country='' THEN country_prev
                                               ELSE country END
             WHERE id=?1",
            params![
                id,
                s("hostname"),
                s("os"),
                s("kernel"),
                s("arch"),
                s("virt"),
                s("cpu_name"),
                n("cpu_cores"),
                s("agent_version"),
                ip,
                s("ipv4"),
                s("ipv6"),
                source
            ],
        )?;
        let blank: bool = conn.query_row("SELECT country = '' FROM node WHERE id=?1", [id], |r| r.get(0))?;
        Ok(blank && !source.is_empty())
    }

    /// Whether the node still lacks a country for `source`: false once a lookup
    /// has landed, or once the node has moved to another address.
    pub fn country_owed(&self, id: i64, source: &str) -> Result<bool> {
        let owed = self
            .current()
            .query_row(
                "SELECT country = '' FROM node WHERE id=?1 AND country_ip=?2",
                params![id, source],
                |r| r.get(0),
            )
            .optional()?;
        Ok(owed.unwrap_or(false))
    }

    /// Records the country a lookup returned, unless the node moved to another
    /// address while the lookup was outstanding. This is the same rule
    /// `save_facts` encodes in its `CASE`: the country belongs to the address it
    /// was asked about, so a late answer for an address the node has left is not
    /// an answer about the node. Kept apart from the panel's own writes:
    /// `update_node` never touches this column.
    pub fn set_country(&self, id: i64, cc: &str, source: &str) -> Result<()> {
        self.conn()
            .execute("UPDATE node SET country=?2 WHERE id=?1 AND country_ip=?3", params![id, cc, source])?;
        Ok(())
    }
}

impl Db {
    /// Records where the hub saw a node over the address family its session is
    /// not in. Kept apart from `save_facts`, which an agent's hello rewrites: the
    /// two arrive on different connections, in no fixed order.
    pub fn set_ip_other(&self, id: i64, ip: &str) -> Result<()> {
        // Unchanged is not written: a reconnecting agent, or a token holder
        // repeating the request, would otherwise cost a write transaction each.
        self.conn().execute("UPDATE node SET ip_other=?2 WHERE id=?1 AND ip_other<>?2", params![id, ip])?;
        Ok(())
    }
}

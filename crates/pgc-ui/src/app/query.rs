//! Query tabs (D-011, D-019, D-020, D-041): their connections, running statements,
//! transactions, cancel, and the tab's connection label (D-043).

use pgc_db::{ConnId, DbEvent, ExecuteRequest, TxStatus};

use super::result_export::take_export_rows;
use super::state::TabWait;
use super::{App, Tab, TabBody, Target, TextView};
use crate::dialog::{Button, Dialog, DialogKind};
use crate::export::ToWriter;
use crate::query_tab::{LineMap, MessageKind, QueryConn, QueryConnState, Sent};
use crate::tree::{ConnState, RowKind};

impl App {
    /// Server and database for a new query tab: the database of the selected tree row
    /// (the database itself or an object below it) on a connected server (D-049).
    pub(super) fn query_target(&self) -> Option<(usize, String)> {
        let row = self.tree.selected()?;
        if self.tree.servers[row.server].state != ConnState::Connected {
            return None;
        }
        let db = match row.kind {
            RowKind::Node(nid) | RowKind::Loading(nid) => self.tree.database_name_of(nid),
            RowKind::Server => None,
        }?;
        Some((row.server, db))
    }

    /// A new, empty query tab bound to `binding` (server uid, database), or to the
    /// tree selection's database.
    pub(super) fn new_query_tab(&mut self, binding: Option<(u64, String)>) {
        let view = TextView::new(false, self.tab_width());
        let id = self.add_query_tab(view);
        if let Some(q) = self.query_mut() {
            q.binding = binding;
        }
        self.bind_query_tab(id);
    }

    /// A new query tab bound to `binding` with `text` in it as unsaved text (closing
    /// asks to save it), and the keys in its editor (D-049, D-056).
    pub(super) fn new_query_tab_with(&mut self, binding: (u64, String), text: &str) {
        self.new_query_tab(Some(binding));
        let editor = &mut self.tabs[self.active_tab].view.editor;
        editor.set_text(text);
        editor.set_modified(true);
        self.focus = super::Focus::Tabs;
    }

    /// Opens the query tab's own connection (D-011, D-041).
    pub(super) fn bind_query_tab(&mut self, tab: u64) {
        let Some(i) = self.tab_index(tab) else {
            return;
        };
        // reconnect to the same database if the tab had one
        let previous = self.tabs[i]
            .query()
            .and_then(|q| q.binding.clone())
            .and_then(|(uid, db)| self.tree.index_of(uid).map(|s| (s, db)))
            .filter(|(s, _)| self.tree.servers[*s].state == ConnState::Connected);
        let Some((si, database)) = previous.or_else(|| self.query_target()) else {
            if let Some(q) = self.tabs[i].query_mut() {
                q.info("Not connected — select a database in the tree, then press F5.");
            }
            return;
        };
        let server = &self.tree.servers[si];
        let (uid, ssl_mode, root) = (
            server.uid,
            server.conn.ssl_mode,
            server.conn.ssl_root_cert.clone(),
        );
        let handle = self.open_connection(si, &database, Target::Query(tab));
        let id = handle.id;
        if let Some(q) = self.tabs[i].query_mut() {
            q.binding = Some((uid, database.clone()));
            q.conn = Some(QueryConn {
                id,
                database: database.clone(),
                handle,
                cancel: None,
                state: QueryConnState::Connecting,
                ssl_mode,
                ssl_root_cert: root,
            });
            q.info(format!("Connecting to {database}…"));
        }
    }

    pub(super) fn on_query_event(&mut self, conn: ConnId, tab: u64, event: DbEvent) {
        let Some(i) = self.tab_index(tab) else {
            self.connections.remove(&conn);
            return;
        };
        let Tab { view, body, .. } = &mut self.tabs[i];
        let TabBody::Query(_, q) = body else {
            return;
        };
        let editor = &view.editor;
        let line_of = |c: usize| editor.line_of_char(c);
        let lines = LineMap { line_of: &line_of };
        match event {
            DbEvent::Connected {
                cancel, version, ..
            } => {
                if let Some(c) = q.conn.as_mut() {
                    c.state = QueryConnState::Connected;
                    c.cancel = Some(cancel);
                    let db = c.database.clone();
                    q.info(format!("Connected to {db} (PostgreSQL {version})"));
                }
                self.run_queued(tab);
            }
            DbEvent::ConnectFailed { error, .. } => {
                self.connections.remove(&conn);
                q.conn = None;
                q.info(format!("Cannot connect: {error}"));
                q.show_messages = true;
            }
            DbEvent::Query { run, event, .. } => {
                if run != q.last_run {
                    return;
                }
                let Some(event) = take_export_rows(q, event) else {
                    return;
                };
                let finished = q.apply(event, &lines);
                if q.export.is_some() {
                    self.pump_export(tab);
                }
                if finished {
                    self.query_finished(tab);
                }
            }
            DbEvent::Notice { notice, .. } => q.notice(&notice, &lines),
            DbEvent::Closed { error, .. } => {
                self.connections.remove(&conn);
                q.connection_gone();
                q.info(match error {
                    Some(e) => format!("Session lost: {e}"),
                    None => "Session closed".to_owned(),
                });
                // a COMMIT sent for closing will not be answered
                self.commit_lost(tab);
                self.drop_tab_lookups(tab);
                self.row_edit_lost(tab);
            }
            DbEvent::Lookup { key, result, .. } => self.lookup_loaded(key, result),
            DbEvent::RowEdited { key, edited, .. } => self.row_edited(tab, key, edited),
            DbEvent::Nodes { .. }
            | DbEvent::Definition { .. }
            | DbEvent::Model { .. }
            | DbEvent::Plan { .. } => {}
        }
    }

    fn query_finished(&mut self, tab: u64) {
        let Some(i) = self.tab_index(tab) else {
            return;
        };
        // the run has ended: "the server did not react to the cancel request" is not
        // a question any more (its Close session would end an idle session)
        self.dialogs
            .retain(|d| d.kind != DialogKind::CancelWait { tab });
        let Some(q) = self.tabs[i].query_mut() else {
            return;
        };
        // the window status line replaces "Executing…" with how the run ended (D-043)
        if i == self.active_tab {
            self.status = match q.finished {
                Some(f) if f.failed => format!("{} — see Messages", f.text()),
                Some(f) => f.text(),
                None if q.on_messages() => "Query failed — see Messages".to_owned(),
                None => String::new(),
            };
        }
        // the COMMIT sent for closing / quitting went through: no error and the tag is
        // COMMIT (in a failed transaction the server answers ROLLBACK, D-019)
        let committed = q.finished.is_some_and(|f| !f.failed)
            && q.tx == TxStatus::Idle
            && q.messages
                .iter()
                .rev()
                .find(|m| m.kind == MessageKind::Command)
                .is_some_and(|m| m.text == "COMMIT");
        // was this run the COMMIT that closing the tab, or many tabs, waited for?
        let closes = self.closing.waited(tab, TabWait::Commit);
        let of_bulk = self.closing.commit_answered(tab);
        match (closes || of_bulk, committed) {
            (true, true) if closes => self.close_tab(tab),
            (true, true) => self.maybe_finish_bulk(),
            // nothing was committed: the tab stays, with the reason in Messages, and
            // quitting / disconnecting stops
            (true, false) => {
                if let Some(q) = self.tabs[i].query_mut() {
                    q.show_messages = true;
                    q.results_visible = true;
                }
                self.closing.commits_off();
                self.active_tab = i;
                self.status = "The transaction was not committed — see Messages".to_owned();
            }
            // quitting / disconnecting may have waited for this run (a tab that was
            // busy when the COMMITs were sent)
            (false, _) => self.maybe_finish_bulk(),
        }
    }

    /// F5: the selection, or the whole text, as one request (D-019, D-020).
    pub(super) fn execute(&mut self) {
        self.execute_tab(self.tabs[self.active_tab].id);
    }

    /// The window status line, when tab `i` is the one shown.
    fn tab_status(&mut self, i: usize, text: &str) {
        if i == self.active_tab {
            self.status = text.to_owned();
        }
    }

    /// The tab's connection is open: runs what waited for it (D-056).
    pub(super) fn run_queued(&mut self, tab: u64) {
        let queued = self
            .tab_index(tab)
            .and_then(|i| self.tabs[i].query_mut())
            .is_some_and(|q| std::mem::take(&mut q.run_on_connect));
        if queued {
            self.execute_tab(tab);
        }
    }

    /// F5 in tab `tab`, also when it is not the active one.
    pub(super) fn execute_tab(&mut self, tab: u64) {
        let Some(i) = self.tab_index(tab) else {
            return;
        };
        let Some(q) = self.tabs[i].query() else {
            return;
        };
        if q.conn.is_none() {
            self.bind_query_tab(tab);
        }
        let Some(q) = self.tabs[i].query() else {
            return;
        };
        let problem = if q.conn.is_none() {
            Some("Select a database in the tree first")
        } else if q.busy() {
            Some("A query is already running")
        } else if q.export.is_some() {
            Some("An export is running")
        } else if !q.connected() {
            Some("Still connecting…")
        } else {
            None
        };
        if let Some(problem) = problem {
            self.tab_status(i, problem);
            return;
        }
        let plpgsql = q.plpgsql;
        let editor = &self.tabs[i].view.editor;
        let (text, offset) = match editor.selection() {
            Some((a, _)) => (editor.selected_text().unwrap_or_default(), a),
            None => (editor.text(), 0),
        };
        if text.trim().is_empty() {
            return;
        }
        let sent = if plpgsql {
            match crate::query_tab::wrap_plpgsql(&text) {
                Ok((sql, prefix)) => Sent {
                    offset,
                    sql: sql.into(),
                    prefix,
                    user_len: text.chars().count(),
                    statements: std::cell::OnceCell::new(),
                },
                Err(e) => {
                    self.error(&e);
                    return;
                }
            }
        } else {
            Sent::new(offset, &text)
        };
        self.send_query(i, sent.sql.to_string(), sent, true);
    }

    /// Sends `sql` for the query tab at index `i`.
    fn send_query(&mut self, i: usize, sql: String, sent: Sent, use_modes: bool) {
        self.next_run += 1;
        let run = self.next_run;
        let batch_rows = self.settings.query.batch_rows.max(1) as usize;
        let Some(q) = self.tabs[i].query_mut() else {
            return;
        };
        let Some(conn) = q.conn.as_ref() else {
            return;
        };
        let request = ExecuteRequest {
            run,
            sql,
            batch_rows,
            auto_begin: use_modes && !q.auto_commit,
            auto_rollback: use_modes && q.auto_rollback,
        };
        conn.handle.execute(request);
        q.start_run(run, sent);
        self.tab_status(i, "Executing…");
    }

    /// COMMIT / ROLLBACK in the query tab at index `i` (D-019). False when it could
    /// not be sent (not connected, or something runs there).
    pub(super) fn send_simple(&mut self, i: usize, sql: &str) -> bool {
        let Some(q) = self.tabs[i].query() else {
            return false;
        };
        if !q.connected() || q.busy() {
            return false;
        }
        self.send_query(i, sql.to_owned(), Sent::new(0, sql), false);
        true
    }

    /// COMMIT in tab `tab`; false when it could not be sent.
    pub(super) fn send_commit(&mut self, tab: u64) -> bool {
        self.tab_index(tab)
            .is_some_and(|i| self.send_simple(i, "COMMIT"))
    }

    /// "Commit" when a tab with an open transaction closes: committed, it closes.
    pub(super) fn commit_and_close(&mut self, tab: u64) {
        if self.send_commit(tab) {
            self.closing.wait(tab, TabWait::Commit);
        }
    }

    /// The session of tab `tab` is gone: a COMMIT sent for closing will not be
    /// answered — the tab stays, closing many tabs stops.
    fn commit_lost(&mut self, tab: u64) {
        self.closing.waited(tab, TabWait::Commit);
        if self.closing.commit_answered(tab) {
            self.closing.commits_off();
        }
    }

    /// Alt+Shift+C: PostgreSQL's cancel request (D-019).
    pub(super) fn cancel_query(&mut self) {
        let Some(q) = self.query_mut() else {
            return;
        };
        if let Some(e) = q.export.as_mut() {
            // D-042: stop the export; the writer deletes the file
            e.abort_reason
                .get_or_insert_with(|| "Export cancelled".to_owned());
            let _ = e.writer.send(ToWriter::Abort);
            self.status = "Cancelling export…".to_owned();
            return;
        }
        if q.conn.is_some() && q.running.is_some_and(|r| r.paused) {
            // a paused result: end it, the remaining rows are dropped (D-019)
            q.close_paused();
            self.status = "Closing the result…".to_owned();
            return;
        }
        let (Some(running), Some(conn)) = (q.running.as_mut(), q.conn.as_ref()) else {
            return;
        };
        if let Some(cancel) = &conn.cancel {
            pgc_db::cancel_query(cancel, conn.ssl_mode, conn.ssl_root_cert.clone());
            running
                .cancel_requested
                .get_or_insert_with(std::time::Instant::now);
            self.status = "Cancel requested…".to_owned();
        }
    }

    /// After `cancel_wait_secs` without reaction: offer to close the connection (D-041).
    pub(super) fn check_cancel_wait(&mut self) {
        let wait =
            std::time::Duration::from_secs(u64::from(self.settings.query.cancel_wait_secs.max(1)));
        let mut ask = Vec::new();
        for tab in &mut self.tabs {
            if let Some(r) = tab.query_mut().and_then(|q| q.running.as_mut())
                && !r.asked
                && r.cancel_requested.is_some_and(|t| t.elapsed() >= wait)
            {
                r.asked = true;
                ask.push(tab.id);
            }
        }
        for id in ask {
            self.dialogs.push(Dialog::confirm_buttons(
                DialogKind::CancelWait { tab: id },
                "Cancel",
                "The server did not react to the cancel request.\nClose this query tab's session?",
                &[
                    (Button::Close, "&Close session"),
                    (Button::Wait, "&Keep waiting"),
                ],
            ));
        }
    }

    pub(super) fn abort_query_conn(&mut self, tab: u64) {
        let Some(i) = self.tab_index(tab) else {
            return;
        };
        if let Some(q) = self.tabs[i].query_mut()
            && let Some(conn) = q.conn.take()
        {
            conn.handle.abort();
            self.connections.remove(&conn.id);
            q.connection_gone();
            q.info("Session closed (the server did not react to the cancel request)");
        }
        // what waited for this run will not come (as when the session is lost): a
        // later run must not close the tab or go on quitting
        self.commit_lost(tab);
        self.drop_tab_lookups(tab);
    }

    /// Where a query tab is connected: `server · user@database` or its state (D-043).
    pub fn tab_connection_label(&self, tab: &Tab) -> String {
        let Some(q) = tab.query() else {
            // object and default tabs: where the object comes from, then read only
            return match tab.server {
                Some(uid) => format!(
                    "{} · read only",
                    self.place_label(uid, tab.database.as_deref())
                ),
                None => "read only".to_owned(),
            };
        };
        let Some((uid, db)) = &q.binding else {
            return "No database – select one in the tree".to_owned();
        };
        let place = self.place_label(*uid, Some(db));
        connection_label(
            place,
            q.conn
                .as_ref()
                .map(|c| c.state == QueryConnState::Connected),
        )
    }

    /// `server · user@database` (or `server · user` without a database).
    pub(super) fn place_label(&self, uid: u64, db: Option<&str>) -> String {
        let (server, user) = self
            .tree
            .servers
            .iter()
            .find(|s| s.uid == uid)
            .map(|s| (s.conn.name.as_str(), s.conn.username.as_str()))
            .unwrap_or(("?", ""));
        match (user.is_empty(), db) {
            (true, Some(db)) => format!("{server} · {db}"),
            (false, Some(db)) => format!("{server} · {user}@{db}"),
            (true, None) => server.to_owned(),
            (false, None) => format!("{server} · {user}"),
        }
    }

    /// Server version of the active query tab's server.
    pub(super) fn tab_server_version(&self) -> Option<pgc_core::ServerVersion> {
        let (uid, _) = self.query()?.binding.as_ref()?;
        self.tree.servers.iter().find(|s| s.uid == *uid)?.version
    }
}

/// `place`, with the state of a tab's own connection when it is not open: `connected`
/// is `None` without a connection, `Some(false)` while it is being opened (D-043).
pub(super) fn connection_label(place: String, connected: Option<bool>) -> String {
    match connected {
        Some(true) => place,
        Some(false) => format!("{place} – connecting…"),
        None => format!("{place} – not connected"),
    }
}

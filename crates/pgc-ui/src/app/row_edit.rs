//! Editing one row of a result set (D-076): `Enter` on a row opens a dialog with a
//! field per column; OK updates the row by its primary key on the query tab's own
//! session and reads it back into the grid.

use pgc_db::{RowEditOutcome, RowEditRequest, RowEdited, Value};
use pgc_sql::RenderContext;

use super::App;
use super::lookups::LookupTarget;
use super::state::{RowEditState, RowRef};
use crate::dialog::{Button, Dialog, DialogKind, Widget, intern};
use crate::row_edit::{self, EditSource};

/// Widest the name and type before a field get; longer ones are cut.
const MAX_LABEL: usize = 40;

fn value_id(i: usize) -> &'static str {
    intern(&format!("v{i}"))
}

fn null_id(i: usize) -> &'static str {
    intern(&format!("n{i}"))
}

/// The field a widget id (`v3`, `n3`) belongs to.
fn field_of(id: &str) -> Option<usize> {
    id.strip_prefix('v')
        .or_else(|| id.strip_prefix('n'))?
        .parse()
        .ok()
}

/// `text` cut to `width` characters (the last one `…`).
fn cut(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(width.saturating_sub(1)).collect();
    out.push('…');
    out
}

impl App {
    /// The row under the grid cursor, when it can be edited now: a query tab whose
    /// session is free, a result set of one table (D-076).
    pub(super) fn row_edit_target(&self) -> Result<RowRef, &'static str> {
        let tab = self.tabs[self.active_tab].id;
        let q = self.query().ok_or("Not a query tab")?;
        if q.on_messages() {
            return Err("Not on a result set");
        }
        let rs = q.results.get(q.active_result).ok_or("No result set")?;
        if q.running.is_some() || q.export.is_some() {
            return Err("Wait until the result is complete (or closed)");
        }
        if !q.connected() {
            return Err("The query tab is not connected");
        }
        if rs.rows.get(rs.row).is_none() {
            return Err("The result has no rows");
        }
        if row_edit::source_table(&rs.columns).is_none() {
            return Err("Only a result whose columns all come from one table can be edited");
        }
        if let Some(Err(_)) = &rs.edit {
            return Err("The rows of this result cannot be edited");
        }
        Ok(RowRef {
            tab,
            run: q.last_run,
            set: q.active_result,
            row: rs.row,
        })
    }

    /// Whether `Enter` / *Edit row…* does something: a row to edit, or in Messages a
    /// message with a place to jump to (D-019).
    pub(super) fn edit_row_enabled(&self) -> bool {
        match self.query() {
            Some(q) if q.on_messages() => q
                .messages
                .get(q.message_cursor)
                .is_some_and(|m| m.jump.is_some()),
            Some(_) => self.row_edit_target().is_ok(),
            None => false,
        }
    }

    /// `Enter` on a row of a result set: the dialog, once the table is known.
    pub(super) fn edit_row(&mut self) {
        let at = match self.row_edit_target() {
            Ok(at) => at,
            Err(why) => {
                // a result read before shows why its rows cannot be edited
                let known = self
                    .query()
                    .and_then(|q| q.results.get(q.active_result))
                    .and_then(|rs| rs.edit.clone());
                self.status = match known {
                    Some(Err(e)) => e.replace('\n', " "),
                    _ => why.to_owned(),
                };
                return;
            }
        };
        let Some(q) = self.query() else {
            return;
        };
        let Some(rs) = q.results.get(at.set) else {
            return;
        };
        if rs.edit.is_some() {
            self.open_row_edit_dialog(at);
            return;
        }
        if q.tx == pgc_db::TxStatus::Failed {
            self.status = "Transaction aborted – ROLLBACK needed".to_owned();
            return;
        }
        let Some(table) = row_edit::source_table(&rs.columns) else {
            return;
        };
        let Some(handle) = q.conn.as_ref().map(|c| c.handle.clone()) else {
            return;
        };
        let Some(version) = q
            .binding
            .as_ref()
            .and_then(|(uid, _)| self.tree.servers.iter().find(|s| s.uid == *uid))
            .and_then(|s| s.version)
        else {
            return;
        };
        let render = RenderContext {
            version,
            show_system: true,
        };
        let sql = match self.sql.render("row_edit", "table.sql", render) {
            Ok(sql) => sql,
            Err(e) => {
                self.error(&format!("Row edit SQL: {e}"));
                return;
            }
        };
        self.next_key += 1;
        self.template_lookups
            .insert(self.next_key, LookupTarget::RowSource { at });
        handle.lookup_with(self.next_key, sql, vec![Some(table.to_string())]);
        self.status = "Reading the table of the result…".to_owned();
    }

    /// Answer to the table query of [`Self::edit_row`]: remembered with the result set,
    /// then the dialog opens.
    pub(super) fn row_source_loaded(
        &mut self,
        at: RowRef,
        result: Result<Vec<Vec<String>>, String>,
    ) {
        let Some(i) = self.tab_index(at.tab) else {
            return;
        };
        let Some(q) = self.tabs[i].query_mut() else {
            return;
        };
        if q.last_run != at.run {
            return;
        }
        let Some(rs) = q.results.get_mut(at.set) else {
            return;
        };
        let rows = match result {
            Ok(rows) => rows,
            // not remembered: it may work the next time (a lock, a failed transaction)
            Err(e) => {
                self.status = format!("Cannot read the table of the result: {e}");
                return;
            }
        };
        let edit = row_edit::prepare(&rows, &rs.columns);
        rs.edit = Some(edit.clone());
        match edit {
            Err(e) => self.status = e.replace('\n', " "),
            Ok(_) => {
                self.status.clear();
                // still where Enter was pressed: no other dialog came meanwhile
                if self.active_tab == i && self.dialogs.is_empty() {
                    self.open_row_edit_dialog(at);
                }
            }
        }
    }

    fn open_row_edit_dialog(&mut self, at: RowRef) {
        let Some(i) = self.tab_index(at.tab) else {
            return;
        };
        let Some(rs) = self.tabs[i].query().and_then(|q| q.results.get(at.set)) else {
            return;
        };
        let (Some(Ok(src)), Some(row)) = (&rs.edit, rs.rows.get(at.row)) else {
            return;
        };
        let labels: Vec<String> = src
            .fields
            .iter()
            .map(|f| format!("{} {}", f.name, f.type_name))
            .collect();
        let label_width = labels
            .iter()
            .map(|l| l.chars().count())
            .max()
            .unwrap_or(0)
            .min(MAX_LABEL)
            + 2;
        let screen = self.frame.screen;
        let width = (label_width as u16 + 70)
            .min(screen.width.saturating_sub(4))
            .max(40);
        let mut widgets = Vec::new();
        let mut escaped = Vec::new();
        let mut nulls = Vec::new();
        for (n, (f, label)) in src.fields.iter().zip(&labels).enumerate() {
            let value = row.get(n).cloned().flatten();
            let esc = value.as_deref().is_some_and(row_edit::needs_escape);
            let text = match value.as_deref() {
                Some(v) if esc => row_edit::escape(v),
                Some(v) => v.to_owned(),
                None => String::new(),
            };
            let label = cut(label, label_width - 2);
            if f.read_only {
                let shown = if value.is_none() { "[null]" } else { &text };
                widgets.push(Widget::label(&format!("{label:<label_width$}{shown}")));
            } else {
                let hot_safe = label.replace('&', "&&");
                widgets.push(Widget::field(
                    value_id(n),
                    &hot_safe,
                    &text,
                    label_width as u16,
                ));
                widgets.push(Widget::checkbox(null_id(n), "NULL", value.is_none()).inline());
            }
            escaped.push(esc);
            nulls.push(value.is_none());
        }
        widgets.push(Widget::button(Button::Ok, "&OK", true));
        widgets.push(Widget::button(Button::Cancel, "&Cancel", false));
        let title = format!(
            "Edit row – {}",
            pgc_core::quote::quote_qualified(&[&src.schema, &src.table])
        );
        let mut d =
            Dialog::new(DialogKind::EditRow { tab: at.tab }, &title, width, widgets).scrolling();
        // (before the first frame the screen is not known: the next update sizes it)
        if !screen.is_empty() {
            d.fit_text(screen);
        }
        let original = row.clone();
        self.dialogs.push(d);
        self.row_edit = Some(RowEditState {
            at,
            original,
            escaped,
            nulls,
            sending: None,
        });
    }

    /// Keeps a field and its NULL box in step: checking NULL empties the field, typing
    /// into the field of a NULL value clears the box.
    pub(super) fn sync_row_dialog(&mut self) {
        let Some(st) = self.row_edit.as_mut() else {
            return;
        };
        let Some(d) = self
            .dialogs
            .iter_mut()
            .find(|d| matches!(d.kind, DialogKind::EditRow { .. }))
        else {
            // closed (Esc, Cancel); an update on its way still refreshes the row
            if st.sending.is_none() {
                self.row_edit = None;
            }
            return;
        };
        for (i, was) in st.nulls.iter_mut().enumerate() {
            let (v, n) = (value_id(i), null_id(i));
            let Some(text) = d.text(v) else {
                continue;
            };
            let checked = d.checked(n);
            if checked && !*was {
                d.set_text(v, "");
                st.escaped[i] = false;
            } else if checked && !text.is_empty() {
                d.set_checked(n, false);
            }
            *was = d.checked(n);
        }
    }

    /// `F4` in the row dialog: the focused field's value in a multi-line box.
    pub(super) fn open_value_box(&mut self) {
        let Some(d) = self.dialogs.last() else {
            return;
        };
        if !matches!(d.kind, DialogKind::EditRow { .. }) {
            return;
        }
        let Some(field) = d.field_id().and_then(field_of) else {
            return;
        };
        let Some(st) = self.row_edit.as_ref() else {
            return;
        };
        let Some(text) = d.text(value_id(field)) else {
            return;
        };
        let value = if st.escaped.get(field).copied().unwrap_or(false) {
            row_edit::unescape(text)
        } else {
            text.to_owned()
        };
        let name = d
            .widgets
            .iter()
            .find(|w| w.id == value_id(field))
            .map(|w| w.label.text.clone())
            .unwrap_or_default();
        let screen = self.frame.screen;
        let rows = screen.height.saturating_sub(12).clamp(3, 30);
        let width = screen.width.saturating_sub(8).clamp(40, 120);
        let mut b = Dialog::new(
            DialogKind::EditRowValue { field },
            &name,
            width,
            vec![
                Widget::memo("text", "&Value", &value, rows),
                Widget::button(Button::Ok, "&OK", true),
                Widget::button(Button::Cancel, "&Cancel", false),
            ],
        );
        b.focus_on("text");
        self.dialogs.push(b);
    }

    /// OK in the multi-line box: the text goes back into its field.
    pub(super) fn value_box_done(&mut self, dialog: &Dialog, field: usize) {
        let text = dialog.memo_text("text").unwrap_or_default();
        let Some(st) = self.row_edit.as_mut() else {
            return;
        };
        let Some(d) = self.dialogs.last_mut() else {
            return;
        };
        let esc = row_edit::needs_escape(&text);
        if let Some(e) = st.escaped.get_mut(field) {
            *e = esc;
        }
        let shown = if esc { row_edit::escape(&text) } else { text };
        d.set_text(value_id(field), &shown);
        d.set_checked(null_id(field), false);
        if let Some(n) = st.nulls.get_mut(field) {
            *n = false;
        }
    }

    /// OK in the row dialog: the changed columns are written; the dialog stays until
    /// the answer comes.
    pub(super) fn row_dialog_ok(&mut self, dialog: Dialog) {
        let Some(st) = self.row_edit.as_ref() else {
            return;
        };
        if st.sending.is_some() {
            self.dialogs.push(dialog);
            return;
        }
        let at = st.at;
        let Some(i) = self.tab_index(at.tab) else {
            return;
        };
        let Some(q) = self.tabs[i].query() else {
            return;
        };
        let Some(Some(Ok(src))) = q.results.get(at.set).map(|rs| rs.edit.as_ref()) else {
            return;
        };
        let new = new_values(&dialog, src, st);
        let Some(statements) = row_edit::statements(src, &st.original, &new) else {
            self.status = "Nothing changed".to_owned();
            self.row_edit = None;
            return;
        };
        if q.last_run != at.run || q.running.is_some() || q.export.is_some() {
            self.dialogs.push(dialog);
            self.error(super::CONNECTION_BUSY);
            return;
        }
        let Some(handle) = q.conn.as_ref().map(|c| c.handle.clone()) else {
            self.dialogs.push(dialog);
            self.error("The query tab is not connected.");
            return;
        };
        self.next_key += 1;
        let key = self.next_key;
        handle.edit_row(RowEditRequest {
            key,
            update: statements.update,
            update_params: statements.update_params,
            select: statements.select,
            select_params: statements.select_params,
            auto_begin: !q.auto_commit,
            auto_rollback: q.auto_rollback,
        });
        if let Some(st) = self.row_edit.as_mut() {
            st.sending = Some(key);
        }
        self.dialogs.push(dialog);
        self.status = "Updating the row…".to_owned();
    }

    /// Answer to [`Self::row_dialog_ok`].
    pub(super) fn row_edited(&mut self, tab: u64, key: u64, edited: RowEdited) {
        if let Some(q) = self.tab_index(tab).and_then(|i| self.tabs[i].query_mut()) {
            q.tx = edited.status;
            for note in &edited.notes {
                q.info(note.clone());
            }
        }
        let Some(st) = self.row_edit.as_mut() else {
            return;
        };
        if st.sending != Some(key) {
            return;
        }
        st.sending = None;
        let at = st.at;
        match edited.result {
            Ok(RowEditOutcome::Updated(values)) => {
                self.replace_row(at, values);
                self.close_row_dialog();
                self.status = "Row updated".to_owned();
            }
            Ok(RowEditOutcome::Gone) => {
                self.close_row_dialog();
                self.status =
                    "Row updated; its key no longer finds it (a trigger changed or removed it)"
                        .to_owned();
            }
            Ok(RowEditOutcome::NotFound) => {
                self.status.clear();
                self.error(
                    "No row was updated: its primary key no longer finds it\n\
                     (changed or deleted meanwhile).",
                );
            }
            Err(m) => {
                self.status.clear();
                self.error(&crate::query_tab::format_message(&m, None));
            }
        }
    }

    /// The session of query tab `tab` was lost: an update on its way is not answered.
    pub(super) fn row_edit_lost(&mut self, tab: u64) {
        if let Some(st) = self.row_edit.as_mut()
            && st.at.tab == tab
            && st.sending.take().is_some()
        {
            self.error(
                "The session was lost before the answer came:\nthe row may not have been updated.",
            );
        }
    }

    fn replace_row(&mut self, at: RowRef, values: Vec<Value>) {
        if let Some(q) = self
            .tab_index(at.tab)
            .and_then(|i| self.tabs[i].query_mut())
            && q.last_run == at.run
            && let Some(rs) = q.results.get_mut(at.set)
        {
            rs.replace_row(at.row, values);
        }
    }

    fn close_row_dialog(&mut self) {
        self.dialogs.retain(|d| {
            !matches!(
                d.kind,
                DialogKind::EditRow { .. } | DialogKind::EditRowValue { .. }
            )
        });
        self.row_edit = None;
    }
}

/// The values of the dialog's fields (a read-only field keeps its value).
fn new_values(dialog: &Dialog, src: &EditSource, st: &RowEditState) -> Vec<Value> {
    (0..src.fields.len())
        .map(|i| {
            let original = st.original.get(i).cloned().flatten();
            if src.fields[i].read_only {
                return original;
            }
            if dialog.checked(null_id(i)) {
                return None;
            }
            let text = dialog.text(value_id(i)).unwrap_or("");
            let value = if st.escaped.get(i).copied().unwrap_or(false) {
                row_edit::unescape(text)
            } else {
                text.to_owned()
            };
            Some(value.into())
        })
        .collect()
}

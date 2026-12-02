//! Editing one row of a result set (D-076).

use pgc_db::{Column, QueryEvent, RowEditOutcome, RowEdited, ServerMessage};

use super::*;

const CONN: ConnId = 99;
const TABLE: u32 = 16_400;

fn col(name: &str, table_oid: u32, column_id: i16) -> Column {
    Column {
        name: name.to_owned(),
        type_oid: 25,
        table_oid,
        column_id,
    }
}

/// A connected query tab bound to a PostgreSQL 17 server, with a finished result
/// set of `columns` and `rows`; the results have the focus.
fn tab_with_result(
    columns: Vec<Column>,
    rows: Vec<Vec<pgc_db::Value>>,
) -> (App, tempfile::TempDir) {
    let (mut a, d) = app();
    a.frame.screen = Rect::new(0, 0, 100, 30);
    let uid = add_server(&mut a, "local");
    a.tree.by_uid(uid).unwrap().version = Some(pgc_core::ServerVersion(170_000));
    connected_tab(&mut a, CONN);
    let q = a.query_mut().unwrap();
    q.binding = Some((uid, "shop".to_owned()));
    q.start_run(1, Sent::new(0, ""));
    let none = |_: usize| 0;
    let lines = LineMap { line_of: &none };
    for event in [
        QueryEvent::ResultStart {
            columns,
            title: None,
        },
        QueryEvent::Rows { rows, more: false },
        QueryEvent::Command {
            tag: "SELECT 2".into(),
        },
        QueryEvent::Finished {
            elapsed: std::time::Duration::from_millis(1),
            status: TxStatus::Idle,
        },
    ] {
        q.apply(event, &lines);
    }
    a.focus = Focus::Results;
    (a, d)
}

fn orders() -> (App, tempfile::TempDir) {
    tab_with_result(
        vec![
            col("id", TABLE, 1),
            col("note", TABLE, 2),
            col("total", TABLE, 3),
        ],
        vec![
            vec![Some("1".into()), Some("first".into()), Some("10".into())],
            vec![Some("2".into()), Some("a\nb".into()), None],
        ],
    )
}

/// Rows of `sql/row_edit/*/table.sql` for `orders`: `total` is generated.
fn table_rows(with_key: bool) -> Vec<Vec<String>> {
    let row = |n: &str, name: &str, ty: &str, ro: bool, pk: bool| {
        [
            "public",
            "orders",
            n,
            name,
            ty,
            ty,
            if ro { "true" } else { "false" },
            if pk && with_key { "true" } else { "false" },
        ]
        .map(str::to_owned)
        .to_vec()
    };
    vec![
        row("1", "id", "integer", false, true),
        row("2", "note", "text", false, false),
        row("3", "total", "numeric", true, false),
    ]
}

/// Enter: the table is read through the tab's session; its answer opens the dialog.
fn open(a: &mut App, rows: Vec<Vec<String>>) {
    key(a, "Enter");
    let (&key, _) = a
        .template_lookups
        .iter()
        .find(|(_, t)| matches!(t, LookupTarget::RowSource { .. }))
        .expect("the table is read");
    a.update(
        Msg::Db(DbEvent::Lookup {
            id: CONN,
            key,
            result: Ok(rows),
        }),
        &Hits::default(),
    );
}

fn sending(a: &App) -> u64 {
    a.row_edit
        .as_ref()
        .and_then(|s| s.sending)
        .expect("an update on its way")
}

fn answer(a: &mut App, key: u64, result: Result<RowEditOutcome, ServerMessage>) {
    a.update(
        Msg::Db(DbEvent::RowEdited {
            id: CONN,
            key,
            edited: RowEdited {
                result,
                status: TxStatus::Idle,
                notes: Vec::new(),
            },
        }),
        &Hits::default(),
    );
}

#[tokio::test]
async fn enter_edits_the_row_and_reads_it_back() {
    let (mut a, _d) = orders();
    assert!(a.is_enabled(Command::EditRow));
    open(&mut a, table_rows(true));
    let d = a.dialogs.last().expect("the row dialog");
    assert!(matches!(d.kind, DialogKind::EditRow { .. }));
    assert_eq!(d.title, "Edit row – public.orders");
    assert_eq!(d.text("v0"), Some("1"));
    // the generated column is shown, not edited
    assert_eq!(d.text("v2"), None);
    let screen = screen_text(&a);
    assert!(screen.contains("total numeric"), "{screen}");
    assert!(screen.contains("[ ] NULL"), "{screen}");

    // change the note; OK sends the update and waits for the answer
    key(&mut a, "Tab");
    key(&mut a, "Tab");
    assert_eq!(a.dialogs.last().unwrap().focused_id(), Some("v1"));
    typing(&mut a, "!");
    key(&mut a, "Enter");
    let k = sending(&a);
    assert_eq!(a.status, "Updating the row…");
    assert!(
        a.dialogs
            .last()
            .is_some_and(|d| matches!(d.kind, DialogKind::EditRow { .. }))
    );
    // OK again while it is on its way sends nothing more
    key(&mut a, "Enter");
    assert_eq!(sending(&a), k);

    // the row as the database has it now (a trigger may have changed it)
    let now = vec![
        Some("1".into()),
        Some("first! (checked)".into()),
        Some("11".into()),
    ];
    answer(&mut a, k, Ok(RowEditOutcome::Updated(now.clone())));
    assert!(a.dialogs.is_empty());
    assert!(a.row_edit.is_none());
    assert_eq!(a.status, "Row updated");
    assert_eq!(a.query().unwrap().results[0].rows[0], now);
}

#[tokio::test]
async fn nothing_changed_sends_nothing() {
    let (mut a, _d) = orders();
    open(&mut a, table_rows(true));
    key(&mut a, "Enter");
    assert!(a.dialogs.is_empty());
    assert!(a.row_edit.is_none());
    assert_eq!(a.status, "Nothing changed");
}

#[tokio::test]
async fn null_box_and_multi_line_box() {
    let (mut a, _d) = orders();
    a.query_mut().unwrap().results[0].row = 1;
    open(&mut a, table_rows(true));
    // a value with a line break is shown escaped
    let d = a.dialogs.last().unwrap();
    assert_eq!(d.text("v1"), Some("a\\nb"));

    // F4: the value in a multi-line box; OK puts it back (escaped)
    a.dialogs.last_mut().unwrap().focus_on("v1");
    key(&mut a, "F4");
    let b = a.dialogs.last().unwrap();
    assert!(matches!(b.kind, DialogKind::EditRowValue { field: 1 }));
    assert_eq!(b.memo_text("text").as_deref(), Some("a\nb"));
    key(&mut a, "Enter");
    typing(&mut a, "c");
    key(&mut a, "Tab");
    key(&mut a, "Enter");
    let d = a.dialogs.last().unwrap();
    assert!(matches!(d.kind, DialogKind::EditRow { .. }));
    assert_eq!(d.text("v1"), Some("a\\nb\\nc"));

    // checking NULL empties the field; typing into it clears the box
    a.dialogs.last_mut().unwrap().focus_on("n1");
    key(&mut a, "Space");
    let d = a.dialogs.last().unwrap();
    assert!(d.checked("n1"));
    assert_eq!(d.text("v1"), Some(""));
    a.dialogs.last_mut().unwrap().focus_on("v1");
    typing(&mut a, "x");
    assert!(!a.dialogs.last().unwrap().checked("n1"));
    // F4 works only in the row dialog
    assert!(a.is_enabled(Command::EditValue));
}

#[tokio::test]
async fn a_failed_update_keeps_the_dialog() {
    let (mut a, _d) = orders();
    open(&mut a, table_rows(true));
    a.dialogs.last_mut().unwrap().focus_on("v1");
    typing(&mut a, "x");
    key(&mut a, "Enter");
    let k = sending(&a);
    answer(&mut a, k, Ok(RowEditOutcome::NotFound));
    assert_eq!(a.dialogs.len(), 2, "an error over the row dialog");
    assert!(
        a.dialogs[1].widgets[0]
            .label
            .text
            .contains("no longer finds it")
    );
    key(&mut a, "Enter");
    // the typed value is still there; a server error is shown the same way
    assert_eq!(a.dialogs.last().unwrap().text("v1"), Some("firstx"));
    key(&mut a, "Enter");
    let k = sending(&a);
    let error = ServerMessage {
        severity: "ERROR".into(),
        message: "new row violates check constraint".into(),
        ..Default::default()
    };
    answer(&mut a, k, Err(error));
    assert!(
        a.dialogs[1].widgets[0]
            .label
            .text
            .starts_with("ERROR:  new row violates check constraint")
    );
    assert_eq!(
        a.query().unwrap().results[0].rows[0][1].as_deref(),
        Some("first")
    );
}

#[tokio::test]
async fn only_one_table_with_a_primary_key() {
    // an expression column: not editable
    let (mut a, _d) = tab_with_result(
        vec![col("id", TABLE, 1), col("now", 0, 0)],
        vec![vec![Some("1".into()), Some("x".into())]],
    );
    assert!(!a.is_enabled(Command::EditRow));
    key(&mut a, "Enter");
    assert!(a.template_lookups.is_empty());
    assert!(a.status.contains("one table"), "{}", a.status);

    // a table without a primary key: said once, then the item is off
    let (mut a, _d) = orders();
    open(&mut a, table_rows(false));
    assert!(a.dialogs.is_empty());
    assert!(a.status.contains("has no primary key"), "{}", a.status);
    assert!(!a.is_enabled(Command::EditRow));

    // while a result is still running
    let (mut a, _d) = orders();
    a.query_mut().unwrap().start_run(2, Sent::new(0, ""));
    assert!(!a.is_enabled(Command::EditRow));
}

/// The context menu of a result set has *Edit row…*; in Messages Enter still jumps.
#[tokio::test]
async fn context_menu_and_messages() {
    let (mut a, _d) = orders();
    key(&mut a, "F2");
    let screen = screen_text(&a);
    assert!(screen.contains("Edit row…"), "{screen}");
    a.popup = None;
    key(&mut a, "Alt+M");
    assert!(a.query().unwrap().on_messages());
    assert!(!a.is_enabled(Command::EditRow), "no message with a place");
}

/// More columns than rows on the screen: the fields scroll with the focus; the wheel
/// scrolls too.
#[tokio::test]
async fn many_columns_scroll() {
    let n = 40;
    let columns: Vec<Column> = (0..n)
        .map(|i| col(&format!("c{i}"), TABLE, i as i16 + 1))
        .collect();
    let row: Vec<pgc_db::Value> = (0..n).map(|i| Some(i.to_string().into())).collect();
    let (mut a, _d) = tab_with_result(columns, vec![row]);
    let rows: Vec<Vec<String>> = (0..n)
        .map(|i| {
            let (num, name) = ((i + 1).to_string(), format!("c{i}"));
            let pk = if i == 0 { "true" } else { "false" };
            [
                "public", "wide", &num, &name, "integer", "integer", "false", pk,
            ]
            .map(str::to_owned)
            .to_vec()
        })
        .collect();
    open(&mut a, rows);
    let screen = a.frame.screen;
    let shown = |a: &App, id: &str| {
        let d = a.dialogs.last().unwrap();
        let areas = d.widget_areas(d.area(screen));
        let i = d.widgets.iter().position(|w| w.id == id).unwrap();
        areas[i].height > 0
    };
    let area = a.dialogs.last().unwrap().area(screen);
    assert!(area.height <= screen.height, "{area:?}");
    assert!(shown(&a, "v0") && shown(&a, "n0"));
    assert!(!shown(&a, "v39"));
    // to the last field: the first ones scroll out
    for _ in 0..(2 * n - 1) {
        key(&mut a, "Tab");
    }
    assert_eq!(a.dialogs.last().unwrap().focused_id(), Some("n39"));
    assert!(shown(&a, "v39") && shown(&a, "n39"));
    assert!(!shown(&a, "v0"));
    let text = screen_text(&a);
    assert!(text.contains("c39 integer"), "{text}");
    assert!(text.contains('▲'), "{text}");
    // the wheel back to the top; the focus stays on a shown field
    a.dialogs.last_mut().unwrap().scroll_wheel(-100);
    assert!(shown(&a, "v0"));
    let focused = a.dialogs.last().unwrap().focused_id().unwrap();
    assert!(shown(&a, focused), "{focused}");
}

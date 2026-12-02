//! Central application state and the `update` function (Elm style). Input events,
//! database events and timers arrive as [`Msg`]s; `update` is the only place that
//! mutates state.
//!
//! `impl App` is spread over the submodules by area (tree pane, query tabs, closing,
//! ...); this file has the state, the message loop and the command dispatch.

mod ai;
mod autocomplete;
mod closing;
mod command_line;
mod connections;
mod dashboard;
mod db_stats;
mod definition;
mod editing;
mod file_jobs;
mod files;
mod find_object;
mod focus;
mod key_help;
mod lookups;
mod monitor;
mod mouse;
mod object_view;
mod profiler;
mod profiler_restore;
mod query;
mod result_export;
mod results;
mod row_edit;
mod settings_dialog;
mod state;
mod statement_pane;
mod template_editor;
mod templates;
#[cfg(test)]
mod tests;
mod top_rows;
mod tree_pane;

use std::collections::HashMap;
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use pgc_core::paths::Paths;
use pgc_core::settings::Settings;
use pgc_db::conninfo::Resolved;
use pgc_db::{ConnId, DbEvent, EventSink};
use pgc_editor::{Action, Editor, SearchOptions};
use pgc_sql::SqlCatalog;

pub use self::ai::{AiEvent, AiModels, AiMsg, AiProgress};
use self::closing::Bulk;
use self::definition::{JobKind, StructureJob};
use self::editing::editor_action;
pub use self::file_jobs::{FileEvent, FileSink};
use self::lookups::LookupTarget;
use self::profiler_restore::Recovery;
use self::state::{
    AiState, Closing, EscState, FileDialogState, LastFrame, MouseState, TemplateState,
};
use crate::clipboard::Clipboard;
use crate::dialog::{Button, Dialog, DialogEvent, DialogKind};
use crate::export::{ExportEvent, ExportSink};
use crate::keymap::{Command, Context, Keymap};
use crate::keys::KeyCombo;
use crate::menu::{self, MenuDef, MenuEvent, MenuState, Popup};
use crate::query_tab::QueryState;
use crate::theme::{Theme, ThemeSet};
use crate::tree::{ConnState, RowKind, Tree};
use crate::view::Hits;

/// Messages processed by [`App::update`].
#[derive(Debug)]
pub enum Msg {
    Input(Event),
    /// The `Esc` + digit window with this sequence number expired (D-032).
    EscTimeout(u64),
    /// The tree cursor rested long enough: load the default tab (D-037).
    DefinitionTimer(u64),
    /// Typing in Find object paused: search (D-055).
    FindTimer(u64),
    /// Time for another slice of the editors' background lexer scan (D-038).
    ScanTick,
    /// Periodic tick while a query runs (elapsed time, cancel wait, D-041).
    Tick,
    Db(DbEvent),
    /// Time for the next refresh of tab `.0` (dashboard, profiler) if `.1` is its
    /// latest timer (D-057, D-058).
    TabTimer(u64, u64),
    /// From a result export's writer thread (D-042).
    Export(ExportEvent),
    /// From a background file task (D-072).
    File(FileEvent),
    /// The answer of an AI request (D-073).
    Ai(AiEvent),
    /// The provider's list of models (D-073).
    AiModels(AiModels),
    /// A step of a running AI request (D-073).
    AiProgress(AiProgress),
}

/// Side effects requested by `update`, carried out by the event loop.
#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    /// Send the timer's message after its delay.
    Timer(Timer),
    /// Put this text into the terminal's clipboard with OSC 52 (D-023).
    Osc52(String),
}

/// A message the event loop sends back after a delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timer {
    /// `Msg::EscTimeout(seq)` after the Esc timeout (D-032).
    Esc(u64),
    /// `Msg::DefinitionTimer(seq)` after the definition delay (D-037).
    Definition(u64),
    /// `Msg::FindTimer(seq)` after the same delay (D-055).
    Find(u64),
    /// `Msg::ScanTick` soon (D-038).
    Scan,
    /// `Msg::Tick` after the tick interval (D-041).
    Tick,
    /// `Msg::TabTimer(tab, seq)` after `after` (D-057, D-058).
    Tab { tab: u64, seq: u64, after: Duration },
}

/// How long `Esc` waits for a digit (D-032).
const ESC_TIMEOUT: Duration = Duration::from_secs(1);
/// Status refresh / cancel-wait check interval while a query runs.
const TICK: Duration = Duration::from_millis(250);
/// Pause between background lexer slices (D-038).
const SCAN_TICK: Duration = Duration::from_millis(5);
/// How long the tree cursor must rest before the default tab loads (D-037).
const DEFINITION_DELAY: Duration = Duration::from_millis(200);

impl Timer {
    pub fn delay(self) -> Duration {
        match self {
            Timer::Esc(_) => ESC_TIMEOUT,
            Timer::Definition(_) | Timer::Find(_) => DEFINITION_DELAY,
            Timer::Scan => SCAN_TICK,
            Timer::Tick => TICK,
            Timer::Tab { after, .. } => after,
        }
    }

    pub fn msg(self) -> Msg {
        match self {
            Timer::Esc(seq) => Msg::EscTimeout(seq),
            Timer::Definition(seq) => Msg::DefinitionTimer(seq),
            Timer::Find(seq) => Msg::FindTimer(seq),
            Timer::Scan => Msg::ScanTick,
            Timer::Tick => Msg::Tick,
            Timer::Tab { tab, seq, .. } => Msg::TabTimer(tab, seq),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Tree,
    /// The editor / text view of the active tab.
    Tabs,
    /// The results pane of the active query tab (D-041).
    Results,
}

/// Content of a tab: an editor (D-038), read-only for object views (D-037).
#[derive(Debug)]
pub struct TextView {
    /// Shown as the pane title (object name).
    pub title: String,
    pub editor: Editor,
    pub loading: bool,
    /// The text is an object's definition (not an info text or an error), so it can
    /// be edited in a new query tab (D-049).
    pub definition: bool,
    /// Last text loaded with `set_text` (identical text is not reloaded).
    shown: String,
}

impl TextView {
    pub fn new(read_only: bool, tab_width: usize) -> Self {
        Self {
            title: String::new(),
            editor: Editor::new("", read_only, tab_width),
            loading: false,
            definition: false,
            shown: String::new(),
        }
    }

    /// Shows `text` under `title` (cursor to the top when the text changes).
    fn set_text(&mut self, title: String, text: String) {
        if self.title != title || self.shown != text {
            self.editor.set_text(&text);
            self.shown = text;
        }
        self.title = title;
        self.loading = false;
        self.definition = false;
    }

    /// Replaces the text, keeping the title.
    fn load(&mut self, text: String) {
        let title = std::mem::take(&mut self.title);
        self.set_text(title, text);
    }

    pub fn is_empty(&self) -> bool {
        self.editor.is_empty()
    }
}

/// The kinds of tabs in the right pane and what each holds (D-009).
#[derive(Debug)]
pub enum TabBody {
    /// The default object tab.
    Default,
    /// An object opened with "Show in new tab" (F3).
    Object,
    /// Query tab number `.0`: connection, results, messages (D-019).
    Query(u32, Box<QueryState>),
    /// A server dashboard (D-057).
    Dashboard(Box<crate::dashboard::Dashboard>),
    /// An SQL profiler (D-058).
    Profiler(Box<crate::profiler::Profiler>),
    /// Database statistics (D-062).
    DbStats(Box<crate::db_stats::DbStats>),
    /// A developer template being edited (D-074); its body is the tab's editor.
    Template(Box<crate::template_tab::TemplateTab>),
}

#[derive(Debug)]
pub struct Tab {
    /// Stable id (definition answers are matched by it).
    pub id: u64,
    pub body: TabBody,
    /// Object tabs: the server whose object they show (closed with it, D-043); the
    /// default tab: the server of the selected tree row.
    pub server: Option<u64>,
    /// Object and default tabs: the database of the shown object, for the tab status.
    pub database: Option<String>,
    pub view: TextView,
    /// The lower part (results, statement pane) had the focus last (`Alt+2`, D-060).
    pub lower_focused: bool,
}

impl Tab {
    /// Query tabs: connection, results, messages (D-019).
    pub fn query(&self) -> Option<&QueryState> {
        match &self.body {
            TabBody::Query(_, q) => Some(q),
            _ => None,
        }
    }

    pub fn query_mut(&mut self) -> Option<&mut QueryState> {
        match &mut self.body {
            TabBody::Query(_, q) => Some(q),
            _ => None,
        }
    }

    /// Dashboard tabs (D-057).
    pub fn dashboard(&self) -> Option<&crate::dashboard::Dashboard> {
        match &self.body {
            TabBody::Dashboard(d) => Some(d),
            _ => None,
        }
    }

    pub fn dashboard_mut(&mut self) -> Option<&mut crate::dashboard::Dashboard> {
        match &mut self.body {
            TabBody::Dashboard(d) => Some(d),
            _ => None,
        }
    }

    /// Profiler tabs (D-058).
    pub fn profiler(&self) -> Option<&crate::profiler::Profiler> {
        match &self.body {
            TabBody::Profiler(p) => Some(p),
            _ => None,
        }
    }

    pub fn profiler_mut(&mut self) -> Option<&mut crate::profiler::Profiler> {
        match &mut self.body {
            TabBody::Profiler(p) => Some(p),
            _ => None,
        }
    }

    /// Database statistics tabs (D-062).
    pub fn db_stats(&self) -> Option<&crate::db_stats::DbStats> {
        match &self.body {
            TabBody::DbStats(s) => Some(s),
            _ => None,
        }
    }

    pub fn db_stats_mut(&mut self) -> Option<&mut crate::db_stats::DbStats> {
        match &mut self.body {
            TabBody::DbStats(s) => Some(s),
            _ => None,
        }
    }

    /// Template tabs (D-074).
    pub fn template(&self) -> Option<&crate::template_tab::TemplateTab> {
        match &self.body {
            TabBody::Template(t) => Some(t),
            _ => None,
        }
    }

    pub fn template_mut(&mut self) -> Option<&mut crate::template_tab::TemplateTab> {
        match &mut self.body {
            TabBody::Template(t) => Some(t),
            _ => None,
        }
    }

    /// The editor of the tab that has the keys: its text — in a template tab the raw
    /// header or the preview while they are focused (D-074).
    pub fn focused_editor(&self) -> &Editor {
        use crate::template_tab::Part;
        match self.template() {
            Some(t) if t.raw && t.part == Part::Header => &t.header,
            Some(t) if t.part == Part::Preview => &t.preview,
            _ => &self.view.editor,
        }
    }

    /// [`Self::focused_editor`], to edit.
    pub fn focused_editor_mut(&mut self) -> &mut Editor {
        use crate::template_tab::Part;
        let part = self.template().map(|t| (t.part, t.raw));
        match (part, &mut self.body) {
            (Some((Part::Header, true)), TabBody::Template(t)) => &mut t.header,
            (Some((Part::Preview, _)), TabBody::Template(t)) => &mut t.preview,
            _ => &mut self.view.editor,
        }
    }

    /// The text of the tab differs from its file (query and template tabs).
    pub fn modified(&self) -> bool {
        match &self.body {
            TabBody::Query(..) => self.view.editor.modified(),
            TabBody::Template(t) => t.modified(&self.view.editor),
            _ => false,
        }
    }

    /// The dashboard, profiler or statistics of the tab, as what they share (D-057,
    /// D-058, D-062).
    pub(crate) fn monitor(&self) -> Option<&dyn crate::monitor::MonitorTab> {
        match &self.body {
            TabBody::Dashboard(d) => Some(&**d),
            TabBody::Profiler(p) => Some(&**p),
            TabBody::DbStats(s) => Some(&**s),
            TabBody::Default | TabBody::Object | TabBody::Query(..) | TabBody::Template(_) => None,
        }
    }

    pub(crate) fn monitor_mut(&mut self) -> Option<&mut dyn crate::monitor::MonitorTab> {
        match &mut self.body {
            TabBody::Dashboard(d) => Some(&mut **d),
            TabBody::Profiler(p) => Some(&mut **p),
            TabBody::DbStats(s) => Some(&mut **s),
            TabBody::Default | TabBody::Object | TabBody::Query(..) | TabBody::Template(_) => None,
        }
    }

    /// Label in the tab strip.
    pub fn label(&self) -> String {
        match &self.body {
            TabBody::Default => "Default".to_owned(),
            TabBody::Object => self.view.title.clone(),
            TabBody::Dashboard(d) => d.label.clone(),
            TabBody::Profiler(p) => p.label.clone(),
            TabBody::DbStats(s) => s.label.clone(),
            TabBody::Template(t) => t.label(),
            TabBody::Query(n, q) => {
                let name = q
                    .file
                    .as_ref()
                    .and_then(|f| f.file_name())
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_else(|| format!("Query {n}"));
                format!("{name}{}", q.label_suffix())
            }
        }
    }
}

/// What a connection id belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Server(u64),
    /// Server uid, database node id.
    Database(u64, u64),
    /// Query tab id (D-011: one connection per query tab).
    Query(u64),
    /// A definition export / load; the job is in `App::jobs` (D-048).
    Structure,
    /// Dashboard tab id (D-057).
    Dashboard(u64),
    /// Profiler tab id (D-058).
    Profiler(u64),
    /// The session that reads an execution plan for this profiler tab (D-075).
    Plan(u64),
    /// Database statistics tab id (D-062).
    DbStats(u64),
}

pub struct App {
    pub paths: Paths,
    pub settings: Settings,
    /// The saved connections as `settings.toml` had them when this pgtc last read or
    /// wrote it: what the file has more now, another pgtc has added (D-035).
    servers_seen: Vec<pgc_core::settings::SavedConnection>,
    pub keymap: Keymap,
    pub themes: ThemeSet,
    pub theme: Theme,
    pub menus: Vec<MenuDef>,
    pub menu: Option<MenuState>,
    pub popup: Option<Popup>,
    pub dialogs: Vec<Dialog>,
    pub focus: Focus,
    pub tree: Tree,
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    pub status: String,
    /// Quick search text while searching (D-036).
    pub search: Option<String>,
    /// The open autocomplete list (D-052).
    pub(crate) completion: Option<crate::completion::Popup>,
    /// The open Find object dialog (D-055).
    find: Option<find_object::FindState>,
    find_seq: u64,
    /// The tree opening down to a found object (D-055).
    reveal: Option<find_object::Reveal>,
    /// F4 list: input text and selected row last seen, to tell typing from choosing
    /// (D-054).
    psql_seen: (String, usize),
    /// Autocomplete list of the F4 input (D-054); its `analysis.prefix` is the argument.
    pub(crate) psql_completion: Option<crate::completion::Popup>,
    sql: SqlCatalog,
    /// Tree queries in flight: request key → group node id.
    pending: HashMap<u64, u64>,
    /// Definition queries in flight: request key → tab id.
    pending_defs: HashMap<u64, u64>,
    /// ... and the session each was sent on: when that is lost, there is no answer.
    def_sessions: HashMap<u64, ConnId>,
    /// Latest definition request of the default tab (older answers are dropped).
    default_key: u64,
    /// Row the default tab shows; `def_seq` invalidates older timers.
    followed: Option<RowKind>,
    /// What the info text of the followed group was made from (node, number of
    /// children, loading): it is built again only when this changes.
    followed_info: Option<(u64, Option<usize>, bool)>,
    def_seq: u64,
    next_tab: u64,
    clipboard: Clipboard,
    /// Effects produced by commands, returned from the next `update`.
    effects: Vec<Effect>,
    next_run: u64,
    tick_scheduled: bool,
    /// Developer templates (D-046): the open form, the picker, the row being edited.
    pub templates: TemplateState,
    /// Lookups on their way: key → what they fill (template choice lists, D-046; also
    /// the lookups of autocomplete, D-052, and of the generate commands, D-054).
    template_lookups: HashMap<u64, LookupTarget>,
    /// Result export (D-042): events from writer threads, last id.
    export_sink: Option<ExportSink>,
    /// Where the background file tasks report to (D-072); `None`: done in place.
    file_sink: Option<FileSink>,
    /// The AI assistant (D-073).
    ai: AiState,
    next_export: u64,
    /// Definition exports / loads reading a database's structure (D-048).
    jobs: HashMap<ConnId, StructureJob>,
    /// Last find options and replacement (F3, D-038).
    last_search: Option<(SearchOptions, String)>,
    /// A scan tick is already scheduled.
    scan_scheduled: bool,
    next_key: u64,
    sink: EventSink,
    connections: HashMap<ConnId, Target>,
    next_conn: ConnId,
    next_query: u32,
    /// What the last frame drew, and where (D-019, D-045).
    pub(crate) frame: LastFrame,
    /// Mouse: a border being dragged, the last click (D-019, D-045, D-067).
    mouse: MouseState,
    /// The folder of the file dialogs (D-070).
    files: FileDialogState,
    /// Closing tabs, quitting, disconnecting: what is asked and waited for (D-019,
    /// D-043, D-058).
    closing: Closing,
    /// `Esc` waiting for a digit (D-032).
    esc: EscState,
    /// The row edit dialog of a query tab (D-076).
    row_edit: Option<state::RowEditState>,
    /// Logging settings the profiler left changed, and putting them back (D-058).
    recovery: Recovery,
}

const ESC: KeyEvent = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
/// Lines lexed per background scan tick (D-038).
const SCAN_BUDGET_LINES: usize = 100_000;

impl App {
    /// Builds the app: loads colour schemes and `keymap.toml`, creates the tree of saved
    /// connections, and adds/connects the command-line connection (D-031).
    pub fn new(
        paths: Paths,
        settings: Settings,
        sink: EventSink,
        startup: Option<Resolved>,
    ) -> Self {
        let mut problems = Vec::new();

        let (themes, warnings) = ThemeSet::load(&paths.user_themes_dir());
        for w in &warnings {
            tracing::warn!("colour scheme: {w}");
        }
        if !warnings.is_empty() {
            problems.push("colour schemes");
        }

        let mut keymap = Keymap::default();
        let keymap_file = paths.keymap_file();
        match std::fs::read_to_string(&keymap_file) {
            Ok(text) => match keymap.apply_overrides(&text) {
                Ok(warnings) => {
                    for w in &warnings {
                        tracing::warn!("{}: {w}", keymap_file.display());
                    }
                    if !warnings.is_empty() {
                        problems.push("keymap.toml");
                    }
                }
                Err(e) => {
                    tracing::warn!("{}: {e}", keymap_file.display());
                    problems.push("keymap.toml");
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                tracing::warn!("{}: {e}", keymap_file.display());
                problems.push("keymap.toml");
            }
        }

        let mut theme = themes.get(&settings.ui.color_scheme).clone();
        theme.ascii = settings.ui.ascii_frames;
        let status = if problems.is_empty() {
            "Ready".to_owned()
        } else {
            format!("Problems in {} — see the log file", problems.join(", "))
        };
        let tree = Tree::new(&settings.servers);
        let recovery = Recovery::load(paths.profiler_restore_file());
        let settings_clipboard = settings.clipboard.clone();
        let tab_width = settings.editor.tab_width as usize;

        let mut app = Self {
            paths,
            servers_seen: settings.servers.clone(),
            settings,
            keymap,
            themes,
            theme,
            menus: menu::menu_bar(),
            menu: None,
            popup: None,
            dialogs: Vec::new(),
            focus: Focus::Tree,
            tree,
            tabs: vec![Tab {
                id: 0,
                body: TabBody::Default,
                server: None,
                database: None,
                view: TextView::new(true, tab_width),
                lower_focused: false,
            }],
            active_tab: 0,
            status,
            search: None,
            completion: None,
            find: None,
            find_seq: 0,
            reveal: None,
            psql_seen: (String::new(), 0),
            psql_completion: None,
            sql: SqlCatalog::new(),
            pending: HashMap::new(),
            pending_defs: HashMap::new(),
            def_sessions: HashMap::new(),
            default_key: 0,
            followed: None,
            followed_info: None,
            def_seq: 0,
            next_tab: 0,
            clipboard: Clipboard::new(&settings_clipboard),
            effects: Vec::new(),
            next_run: 0,
            tick_scheduled: false,
            template_lookups: HashMap::new(),
            export_sink: None,
            file_sink: None,
            ai: AiState::default(),
            next_export: 0,
            jobs: HashMap::new(),
            last_search: None,
            scan_scheduled: false,
            next_key: 0,
            sink,
            connections: HashMap::new(),
            next_conn: 0,
            next_query: 0,
            templates: TemplateState::default(),
            frame: LastFrame::default(),
            mouse: MouseState::default(),
            files: FileDialogState {
                dir: pgc_core::places::start_dir(),
                places: None,
                seq: 0,
                listing: None,
                probing: None,
                list_rows: 0,
                save_tab: None,
            },
            closing: Closing::default(),
            esc: EscState::default(),
            row_edit: None,
            recovery,
        };
        if let Some(resolved) = startup {
            app.startup_connection(resolved);
        }
        app
    }

    pub fn should_quit(&self) -> bool {
        self.closing.quit
    }

    /// True while `Esc` waits for a digit.
    pub fn esc_pending(&self) -> bool {
        self.esc.pending
    }

    fn modal(&self) -> bool {
        !self.dialogs.is_empty()
            || self.menu.is_some()
            || self.popup.is_some()
            || self.templates.form.is_some()
    }

    /// Keymap context of the focused panel (`None` = only `[global]`).
    pub fn context(&self) -> Option<Context> {
        match self.focus {
            Focus::Tree => Some(Context::Tree),
            // dashboard / profiler: the list has the results focus, the statement pane
            // the editor focus (D-059)
            Focus::Results if self.tabs[self.active_tab].dashboard().is_some() => {
                Some(Context::Dashboard)
            }
            Focus::Results if self.tabs[self.active_tab].profiler().is_some() => {
                Some(Context::Profiler)
            }
            Focus::Results if self.tabs[self.active_tab].db_stats().is_some() => {
                Some(Context::DbStats)
            }
            // the header list of a template tab (D-074)
            Focus::Tabs if self.template_list_focused() => Some(Context::Template),
            Focus::Tabs => Some(Context::Editor),
            Focus::Results => Some(Context::Results),
        }
    }

    /// Command bound to `key` for the current state.
    pub fn command_for(&self, key: KeyCombo) -> Option<Command> {
        if self.modal() {
            // Modal: dialog keys, plus the global keys that make sense there.
            return self.keymap.lookup_only(Context::Dialog, key).or_else(|| {
                self.keymap
                    .lookup_only(Context::Global, key)
                    .filter(|c| matches!(c, Command::Help | Command::Menu | Command::Quit))
            });
        }
        // a template tab (D-074): its own keys first — all of them in the header list,
        // in the texts only those that are not editing keys
        if self.focus == Focus::Tabs
            && let Some(t) = self.tabs[self.active_tab].template()
        {
            use crate::template_tab::Part;
            let list = self.template_list_focused();
            if let Some(c) = self.keymap.lookup_only(Context::Template, key)
                && (list
                    || matches!(
                        c,
                        Command::TemplateTest
                            | Command::TemplateHelpers
                            | Command::TemplateRawHeader
                    )
                    || (t.part == Part::Preview
                        && matches!(c, Command::NextField | Command::PrevField)))
            {
                return Some(c);
            }
            return if list {
                self.keymap.lookup_only(Context::Global, key)
            } else {
                self.keymap.lookup(Context::Editor, key)
            };
        }
        match self.context() {
            // the tab keys switch the tabs nearest to the focus; the tree has none, so
            // the global ones do nothing there (only a `[tree]` binding of its own, D-060)
            Some(Context::Tree) => self.keymap.lookup(Context::Tree, key).filter(|c| {
                !matches!(c, Command::NextTab | Command::PrevTab)
                    || self.keymap.lookup_only(Context::Tree, key).is_some()
            }),
            Some(ctx) => self.keymap.lookup(ctx, key),
            None => self.keymap.lookup_only(Context::Global, key),
        }
    }

    /// Whether a command can run now (menu items of unimplemented features are off).
    pub fn is_enabled(&self, cmd: Command) -> bool {
        let server = self.tree.selected_server();
        match cmd {
            Command::Quit | Command::Settings | Command::NewConnection => true,
            Command::FocusTree
            | Command::FocusRight
            | Command::FocusLower
            | Command::FocusUpper => true,
            // a database or an object below it, on a connected server (D-049)
            Command::NewQuery | Command::OpenFile => self.query_target().is_some(),
            Command::SaveFile | Command::SaveFileAs => {
                self.query().is_some() || self.template().is_some()
            }
            Command::TemplateManager => true,
            c if self.template().is_some() && self.template_enabled(c).is_some() => {
                self.template_enabled(c).unwrap_or(false)
            }
            Command::NextTab | Command::PrevTab => self.tabs.len() > 1,
            Command::CloseTab => self.active_tab != 0,
            Command::Connect => server.is_some_and(|s| s.state == ConnState::Disconnected),
            Command::Disconnect => server.is_some_and(|s| s.state != ConnState::Disconnected),
            Command::EditConnection | Command::DeleteConnection => server.is_some(),
            Command::RefreshTree => server.is_some_and(|s| s.state == ConnState::Connected),
            Command::ShowInNewTab => self.tree.selected().is_some(),
            Command::FindObject => self.find_scope().is_ok(),
            Command::EditInQueryTab if self.list_tab() && self.focus != Focus::Tree => {
                self.can_edit_statement()
            }
            Command::EditInQueryTab => self.edit_source().is_ok(),
            Command::ToggleResults | Command::ResultsSmaller | Command::ResultsLarger
                if self.list_tab() =>
            {
                true
            }
            Command::SelectTopRows => self.top_rows_source().is_ok(),
            Command::ToggleSystemObjects => true,
            Command::Execute => self
                .query()
                .is_some_and(|q| !q.busy() && q.export.is_none()),
            Command::CancelQuery => self
                .query()
                .is_some_and(|q| q.running.is_some() || q.export.is_some()),
            Command::FetchAll => self
                .query()
                .is_some_and(|q| q.paused() && q.export.is_none()),
            Command::NewFromTemplate => self.query().is_some(),
            Command::ExportDefinition | Command::LoadDefinition => {
                self.selected_database().is_some()
            }
            Command::InstallTemplates | Command::ShowTemplatesFolder | Command::RunSetup => true,
            Command::Help
            | Command::KeyboardShortcuts
            | Command::ThirdPartyLicences
            | Command::About => true,
            Command::ExportResult => self.query().is_some_and(|q| {
                !q.busy() && q.export.is_none() && q.results.get(q.active_result).is_some()
            }),
            Command::Commit | Command::Rollback => {
                self.query().is_some_and(|q| q.connected() && !q.busy())
            }
            Command::ToggleAutoCommit
            | Command::ToggleAutoRollback
            | Command::TogglePlpgsql
            | Command::ToggleResults
            | Command::ShowMessages => self.query().is_some(),
            Command::NextResult | Command::PrevResult => {
                self.query().is_some_and(|q| q.results.len() > 1)
            }
            Command::NextResultTab | Command::PrevResultTab => self.query().is_some(),
            Command::Psql => self
                .query()
                .is_some_and(|q| q.connected() && !q.busy() && q.export.is_none()),
            Command::AskAi => self.ai_ready().is_ok(),
            Command::AiSettings => true,
            Command::Dashboard => self.dashboard_target().is_some(),
            Command::DashboardRefresh
            | Command::DashboardPause
            | Command::DashboardInterval
            | Command::HideIdleSessions
            | Command::DurationMode
            | Command::TagSession
            | Command::ClearTags
            | Command::NextList
            | Command::PrevList
            | Command::CancelBackend
            | Command::TerminateBackend
            | Command::ShowRow
                if self.dashboard().is_some() =>
            {
                self.dashboard_enabled(cmd)
            }
            Command::SqlProfiler => self.dashboard_target().is_some(),
            Command::DbStats => self.db_stats_target().is_some(),
            Command::DbStatsRefresh => self.db_stats().is_some(),
            // a row of a result set (D-076); in Messages: jump to the line (D-019)
            Command::EditRow => self.edit_row_enabled(),
            Command::EditValue => self
                .dialogs
                .last()
                .is_some_and(|d| matches!(d.kind, DialogKind::EditRow { .. })),
            // Messages: the context menu (D-019)
            Command::Accept | Command::Copy if self.focus == Focus::Results => {
                self.query().is_some_and(|q| {
                    q.on_messages()
                        && q.messages
                            .get(q.message_cursor)
                            .is_some_and(|m| cmd == Command::Copy || m.jump.is_some())
                })
            }
            Command::CopyAllMessages => self
                .query()
                .is_some_and(|q| q.on_messages() && !q.messages.is_empty()),
            Command::Copy | Command::SelectAll if self.db_stats().is_some() => {
                self.db_stats().is_some_and(|s| !s.grid.rows.is_empty())
            }
            Command::ProfilerStartStop
            | Command::ProfilerPause
            | Command::ProfilerFilter
            | Command::ProfilerClear
            | Command::ProfilerPlan
            | Command::ShowRow => self.profiler_enabled(cmd),
            _ => false,
        }
    }

    /// On/off state shown as `[x]` / `[ ]` in front of a menu item.
    pub fn checked(&self, cmd: Command) -> Option<bool> {
        match cmd {
            Command::ToggleSystemObjects => Some(self.settings.ui.show_system_objects),
            Command::ToggleAutoCommit => self.query().map(|q| q.auto_commit),
            Command::ToggleAutoRollback => self.query().map(|q| q.auto_rollback),
            Command::TogglePlpgsql => self.query().map(|q| q.plpgsql),
            Command::TemplateRawHeader => self.template().map(|t| t.raw),
            _ => None,
        }
    }

    /// Shortcut shown next to a menu item.
    pub fn shortcut_text(&self, cmd: Command) -> Option<String> {
        self.keymap
            .shortcut(
                &[
                    Context::Global,
                    Context::Tree,
                    Context::Editor,
                    Context::Results,
                    Context::Dashboard,
                    Context::Profiler,
                    Context::DbStats,
                    Context::Template,
                ],
                cmd,
            )
            .map(|k| k.to_string())
    }

    // ---- update -------------------------------------------------------------------

    pub fn update(&mut self, msg: Msg, hits: &Hits) -> Vec<Effect> {
        self.frame.tree_height = hits.tree_rows.height as usize;
        // (an empty screen: no frame drawn yet)
        if !hits.screen.is_empty() && hits.screen != self.frame.screen {
            self.frame.screen = hits.screen;
            for d in &mut self.dialogs {
                d.fit_text(hits.screen);
            }
        }
        self.frame.grid_size = (hits.grid.height as usize, hits.grid.width as usize);
        self.frame.grid_area = hits.grid;
        // The active editor learns its size from the last frame.
        self.frame.editor_area = hits.editor;
        self.set_template_views(hits);
        if hits.editor.width > 0 && self.template().is_none() {
            let line_numbers = self.settings.editor.line_numbers;
            let editor = &mut self.tabs[self.active_tab].view.editor;
            let gutter = pgc_editor::gutter_width(editor, line_numbers);
            editor.set_view(
                hits.editor.height as usize,
                hits.editor.width.saturating_sub(gutter) as usize,
            );
        }
        let mut effects = match msg {
            Msg::Input(Event::Key(ev)) if ev.kind != KeyEventKind::Release => self.on_key(ev),
            Msg::Input(Event::Mouse(m)) => {
                self.on_mouse(m, hits);
                Vec::new()
            }
            Msg::Input(Event::Paste(text)) => {
                if let Some(d) = self.dialogs.last_mut() {
                    d.paste(&text);
                } else if let Some(form) = self.templates.form.as_mut() {
                    form.paste(&text);
                } else if self.focus == Focus::Tabs
                    && !self.modal()
                    && !self.template_list_focused()
                {
                    self.edit(Action::Insert(text));
                }
                Vec::new()
            }
            Msg::Input(_) => Vec::new(),
            Msg::EscTimeout(seq) => {
                if self.esc.pending && seq == self.esc.seq {
                    self.esc.pending = false;
                    self.dispatch(ESC);
                }
                Vec::new()
            }
            Msg::ScanTick => {
                self.scan_scheduled = false;
                for tab in &self.tabs {
                    if tab.view.editor.needs_scan() {
                        tab.view.editor.background_scan(SCAN_BUDGET_LINES);
                    }
                }
                Vec::new()
            }
            Msg::Tick => {
                self.tick_scheduled = false;
                self.check_cancel_wait();
                Vec::new()
            }
            Msg::FindTimer(seq) => {
                if seq == self.find_seq {
                    self.find_search();
                }
                Vec::new()
            }
            Msg::DefinitionTimer(seq) => {
                if seq == self.def_seq
                    && let Some(RowKind::Node(nid)) = self.followed
                {
                    self.request_definition(0, nid);
                }
                Vec::new()
            }
            Msg::Db(event) => {
                let selected = self.tree.selected();
                self.on_db(event);
                if let Some(row) = selected {
                    self.tree.select_kind(row.kind);
                }
                // a waiting search, the tree opening to a found object (D-055)
                self.after_tree_event();
                Vec::new()
            }
            Msg::Export(event) => {
                self.on_export_event(event);
                Vec::new()
            }
            Msg::File(event) => {
                self.on_file_event(event);
                Vec::new()
            }
            Msg::Ai(event) => {
                self.on_ai_event(event);
                Vec::new()
            }
            Msg::AiModels(models) => {
                self.on_ai_models(models);
                Vec::new()
            }
            Msg::AiProgress(progress) => {
                self.on_ai_progress(progress);
                Vec::new()
            }
            Msg::TabTimer(tab, seq) => {
                self.tab_timer(tab, seq);
                Vec::new()
            }
        };
        self.sync_export_dialog();
        self.sync_picker();
        self.sync_psql_dialog();
        self.sync_row_dialog();
        self.sync_ai_dialog();
        self.refresh_ai_completion();
        self.sync_ai_settings();
        self.refresh_psql_completion();
        self.sync_find_dialog();
        self.sync_template_manager();
        self.sync_param_dialog();
        self.sync_insert_dialog();
        self.sync_template_tab();
        if let Some(form) = self.templates.form.as_mut() {
            form.set_screen(hits.screen);
        }
        self.tree.clamp();
        self.tree.ensure_visible(self.frame.tree_height);
        effects.extend(self.follow_selection());
        effects.append(&mut self.effects);
        if !self.scan_scheduled && self.tabs.iter().any(|t| t.view.editor.needs_scan()) {
            self.scan_scheduled = true;
            effects.push(Effect::Timer(Timer::Scan));
        }
        let running = self
            .tabs
            .iter()
            .any(|t| t.query().is_some_and(QueryState::busy));
        if running && !self.tick_scheduled {
            self.tick_scheduled = true;
            effects.push(Effect::Timer(Timer::Tick));
        }
        if self.focus == Focus::Results
            && !self.list_tab()
            && self.db_stats().is_none()
            && self.query().is_none_or(|q| !q.results_visible)
        {
            self.focus = Focus::Tabs;
        }
        // the statement pane follows the list cursor (D-059)
        self.sync_pane();
        self.fix_list_focus();
        self.remember_part();
        // the list belongs to the editor of the active query tab, or to the focused
        // `sql` box of that tab's template form (D-052)
        let keep = match self.completion.as_ref() {
            None => true,
            Some(p) if p.in_form => {
                self.completion_in_form()
                    && self.templates.form.as_ref().is_some_and(|f| f.tab == p.tab)
            }
            Some(p) => {
                p.tab == self.tabs[self.active_tab].id && self.focus == Focus::Tabs && !self.modal()
            }
        };
        if !keep {
            self.completion = None;
        }
        effects
    }

    fn on_key(&mut self, ev: KeyEvent) -> Vec<Effect> {
        let combo = KeyCombo::from_event(&ev);
        if self.esc.pending {
            self.esc.pending = false;
            if combo.mods.is_empty()
                && let KeyCode::Char(d @ '0'..='9') = combo.code
            {
                let n = if d == '0' { 10 } else { d as u8 - b'0' };
                self.dispatch(KeyEvent::new(KeyCode::F(n), KeyModifiers::NONE));
                return Vec::new();
            }
            self.dispatch(ESC);
            if self.closing.quit {
                return Vec::new();
            }
        }
        if combo == KeyCombo::plain(KeyCode::Esc)
            && (self.completion.is_some()
                || self.psql_completion.is_some()
                || self.ai.completion.is_some())
        {
            // closes the list at once, without the Esc + digit wait (D-052, D-054,
            // D-073)
            self.completion = None;
            self.psql_completion = None;
            self.ai.completion = None;
            return Vec::new();
        }
        if combo == KeyCombo::plain(KeyCode::Esc) {
            self.esc.seq += 1;
            self.esc.pending = true;
            return vec![Effect::Timer(Timer::Esc(self.esc.seq))];
        }
        self.dispatch(ev);
        Vec::new()
    }

    /// Handles one (already Esc-resolved) key.
    fn dispatch(&mut self, ev: KeyEvent) {
        let combo = KeyCombo::from_event(&ev);
        let cmd = self.command_for(combo);
        // what the terminal sent and what it became (PGTC_LOG=pgc_ui=trace); never
        // what is typed into a password field
        if self.dialogs.last().is_some_and(Dialog::focused_masked) {
            tracing::trace!("key in a password field (not logged)");
        } else {
            tracing::trace!(
                code = ?ev.code,
                modifiers = ?ev.modifiers,
                kind = ?ev.kind,
                key = %combo,
                focus = ?self.focus,
                context = ?self.context(),
                ?cmd,
                "key"
            );
        }

        // Esc while an AI request runs cancels it (D-073) — when nothing else is open
        // that Esc closes (a dialog, a menu, the template form, the quick search)
        if !self.modal()
            && self.search.is_none()
            && ev.code == KeyCode::Esc
            && ev.modifiers.is_empty()
            && self.cancel_ai()
        {
            return;
        }
        if !self.dialogs.is_empty() {
            if cmd == Some(Command::Help) {
                self.run(Command::Help);
                return;
            }
            // autocomplete in the F8 prompt box (D-073)
            // F4 in the row edit dialog: the field in a multi-line box (D-076)
            if cmd == Some(Command::EditValue) {
                self.open_value_box();
                return;
            }
            if self.in_ai_prompt() {
                if self.ai.completion.is_some() && self.ai_completion_key(&ev, cmd) {
                    return;
                }
                if self.keymap.lookup_only(Context::Editor, combo) == Some(Command::Complete) {
                    self.open_ai_completion(false);
                    return;
                }
            }
            // the prompts of the session in the F8 prompt box (D-073)
            if matches!(cmd, Some(Command::Up | Command::Down))
                && self.ai_history_key(cmd == Some(Command::Up))
            {
                return;
            }
            let Some(dialog) = self.dialogs.last_mut() else {
                return;
            };
            // F4 list (D-054) and Find object (D-055): arrows and pages move in the
            // list while typing in the input
            // F4 input: autocomplete of the argument on request (D-054)
            if dialog.kind == DialogKind::PsqlCommand && dialog.focused_id() == Some("cmd") {
                let editor_cmd = self.keymap.lookup_only(Context::Editor, combo);
                if self.psql_completion.is_some() && self.psql_completion_key(&ev, cmd) {
                    return;
                }
                if editor_cmd == Some(Command::Complete) {
                    self.open_psql_completion();
                    return;
                }
            }
            let Some(dialog) = self.dialogs.last_mut() else {
                return;
            };
            if matches!(
                dialog.kind,
                DialogKind::FindObject | DialogKind::PsqlCommand
            ) {
                let page = dialog.list_rows_of("list").max(1) as isize;
                let step = match cmd {
                    Some(Command::Up) => Some(-1),
                    Some(Command::Down) => Some(1),
                    Some(Command::PageUp) => Some(-page),
                    Some(Command::PageDown) => Some(page),
                    _ => None,
                };
                if let Some(step) = step {
                    dialog.list_step("list", step);
                    // (only the F4 list reacts; the next `update` would do it anyway)
                    self.sync_psql_dialog();
                    return;
                }
            }
            // a memo gets the editor's keys (D-073)
            let editor = if dialog.memo_focused() {
                self.keymap
                    .lookup_only(Context::Editor, combo)
                    .and_then(editor_action)
            } else {
                None
            };
            let event = dialog.handle_key_editor(cmd, editor, &ev);
            self.dialog_event(event);
            // a `.` typed in the F8 prompt: the names in it (D-073)
            if ev.code == KeyCode::Char('.')
                && !ev
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                && self.in_ai_prompt()
            {
                self.open_ai_completion(true);
            }
            return;
        }

        if self.templates.form.is_some() {
            // an SQL box gets the editor's keys (D-046) and autocomplete (D-052)
            let in_sql = self.completion_in_form();
            let editor_cmd = if in_sql {
                self.keymap.lookup_only(Context::Editor, combo)
            } else {
                None
            };
            if in_sql {
                if self.completion.is_some() && self.completion_key(&ev, editor_cmd) {
                    return;
                }
                if editor_cmd == Some(Command::Complete) {
                    self.open_completion(true);
                    return;
                }
            }
            let typed = match ev.code {
                KeyCode::Char(c)
                    if in_sql
                        && !ev
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    Some(c)
                }
                _ => None,
            };
            let Some(form) = self.templates.form.as_mut() else {
                return;
            };
            let event = form.handle_key(cmd, editor_cmd.and_then(editor_action), &ev);
            self.form_event(event);
            if let Some(c) = typed
                && self.completion_in_form()
            {
                self.after_typing(c);
            }
            return;
        }

        if let Some(mut popup) = self.popup.take() {
            match popup.handle_key(cmd, &ev, &|c| self.is_enabled(c)) {
                MenuEvent::None => self.popup = Some(popup),
                MenuEvent::Close => {}
                MenuEvent::Run(c) => self.run(c),
            }
            return;
        }

        if let Some(mut state) = self.menu {
            let event = state.handle_key(&self.menus, cmd, &ev, &|c| self.is_enabled(c));
            match event {
                MenuEvent::None => self.menu = Some(state),
                MenuEvent::Close => self.menu = None,
                MenuEvent::Run(c) => {
                    self.menu = None;
                    self.run(c);
                }
            }
            return;
        }

        if self.search.is_some() && self.search_key(&ev, combo, cmd) {
            return;
        }

        if self.completion.is_some() && self.completion_key(&ev, cmd) {
            return;
        }

        if let Some(cmd) = cmd {
            self.run(cmd);
        } else if let KeyCode::Char(c) = ev.code
            && self.focus == Focus::Tabs
            && !self.template_list_focused()
            && !ev
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            self.edit(Action::Insert(c.to_string()));
            self.after_typing(c);
        }
    }

    /// Executes a command.
    pub fn run(&mut self, cmd: Command) {
        // keys reach here without the menus' enabled check (D-049)
        if matches!(
            cmd,
            Command::NewQuery | Command::OpenFile | Command::SaveFile | Command::SaveFileAs
        ) && !self.modal()
            && !self.is_enabled(cmd)
        {
            self.status = if matches!(cmd, Command::SaveFile | Command::SaveFileAs) {
                "Only a query tab or a template tab can be saved".to_owned()
            } else {
                "Select a database (or an object in it) of a connected server first".to_owned()
            };
            return;
        }
        let in_tree = self.focus == Focus::Tree && !self.modal();
        let in_view = self.focus == Focus::Tabs && !self.modal();
        let in_results = self.focus == Focus::Results && !self.modal();
        let in_dashboard = in_results && self.dashboard().is_some();
        let in_profiler = in_results && self.profiler().is_some();
        let in_db_stats = in_results && self.db_stats().is_some();
        match cmd {
            Command::Quit => self.request_quit(),
            Command::Menu => self.open_menu(0),
            Command::TemplateManager => self.open_template_manager(),
            // a template tab has its own parts and keys (D-074)
            c if !self.modal()
                && self.template().is_some()
                && self.template_command(c, in_view) => {}
            // direct keys for the frames (D-060)
            Command::FocusTree => self.focus = Focus::Tree,
            Command::FocusRight => self.focus_right(),
            Command::FocusLower => self.focus_lower(),
            Command::FocusUpper => self.focus_upper(),
            // F6 / Ctrl+Tab: only the tree ↔ the right frame (its part last used, D-060)
            Command::SwitchPanel if self.focus == Focus::Tree => self.focus_right(),
            Command::SwitchPanel => self.focus = Focus::Tree,
            c if in_results && self.results_command(c) => {}
            c if in_dashboard && self.dashboard_command(c) => {}
            c if in_profiler && self.profiler_command(c) => {}
            c if in_db_stats && self.db_stats_command(c) => {}
            Command::Dashboard => self.open_dashboard(),
            Command::DbStats => self.open_db_stats(),
            Command::SqlProfiler => self.open_profiler(),
            // the statement pane of a dashboard / profiler tab (D-059)
            Command::ToggleResults if self.list_tab() => self.toggle_pane(),
            Command::ResultsSmaller if self.list_tab() => self.resize_pane(-5),
            Command::ResultsLarger if self.list_tab() => self.resize_pane(5),
            Command::EditInQueryTab if self.list_tab() && !in_tree => {
                self.edit_statement_in_query_tab();
            }
            Command::Execute => self.execute(),
            Command::CancelQuery => self.cancel_query(),
            Command::FetchAll => self.fetch_all(),
            Command::Commit => {
                self.send_simple(self.active_tab, "COMMIT");
            }
            Command::Rollback => {
                self.send_simple(self.active_tab, "ROLLBACK");
            }
            Command::ToggleAutoCommit => self.toggle_query(|q| {
                q.auto_commit = !q.auto_commit;
                format!("Auto commit {}", on_off(q.auto_commit))
            }),
            Command::ToggleAutoRollback => self.toggle_query(|q| {
                q.auto_rollback = !q.auto_rollback;
                format!("Auto rollback on error {}", on_off(q.auto_rollback))
            }),
            Command::TogglePlpgsql => self.toggle_query(|q| {
                q.plpgsql = !q.plpgsql;
                format!("PL/pgSQL mode {}", on_off(q.plpgsql))
            }),
            Command::ToggleResults => self.toggle_query(|q| {
                q.results_visible = !q.results_visible;
                String::new()
            }),
            // the shown result set ↔ Messages; without one Messages stays (D-066)
            Command::ShowMessages => self.toggle_query(|q| {
                q.show_messages = !q.on_messages();
                q.results_visible = true;
                String::new()
            }),
            Command::NextResult | Command::PrevResult => {
                let next = cmd == Command::NextResult;
                self.toggle_query(|q| {
                    let n = q.results.len();
                    if n > 0 {
                        q.show_messages = false;
                        q.active_result = if next {
                            (q.active_result + 1) % n
                        } else {
                            (q.active_result + n - 1) % n
                        };
                    }
                    String::new()
                });
            }
            // Alt+Left / Right in the results: result sets, then Messages (D-060)
            Command::NextResultTab | Command::PrevResultTab => {
                let next = cmd == Command::NextResultTab;
                self.toggle_query(|q| {
                    q.results_visible = true;
                    // positions: Messages (0), then the result sets 1..=n (D-066)
                    let n = q.results.len();
                    let at = if q.on_messages() {
                        0
                    } else {
                        q.active_result.min(n - 1) + 1
                    };
                    let to = if next {
                        (at + 1) % (n + 1)
                    } else {
                        (at + n) % (n + 1)
                    };
                    q.show_messages = to == 0;
                    if to > 0 {
                        q.active_result = to - 1;
                    }
                    String::new()
                });
            }
            Command::ResultsSmaller | Command::ResultsLarger => {
                let delta: i16 = if cmd == Command::ResultsLarger { 5 } else { -5 };
                self.toggle_query(|q| {
                    q.results_percent = (q.results_percent as i16 + delta).clamp(15, 85) as u16;
                    String::new()
                });
            }
            Command::OpenFile => self.open_file_dialog(false),
            Command::SaveFile => self.save_file(),
            Command::SaveFileAs => self.save_file_as(),
            Command::NextTab => self.active_tab = (self.active_tab + 1) % self.tabs.len(),
            Command::PrevTab => {
                self.active_tab = (self.active_tab + self.tabs.len() - 1) % self.tabs.len();
            }
            Command::CloseTab => {
                if self.active_tab == 0 {
                    self.status = "The default tab cannot be closed".to_owned();
                } else {
                    let id = self.tabs[self.active_tab].id;
                    self.request_close_tab(id, true);
                }
            }
            Command::NewQuery => self.new_query_tab(None),
            Command::Settings => self.open_settings(),
            Command::AiSettings => self.open_ai_settings(),
            Command::AskAi => self.open_ai_dialog(),
            Command::NewConnection => self.open_connection_dialog(None),
            Command::EditConnection => {
                if let Some(uid) = self.tree.selected_server().map(|s| s.uid) {
                    self.open_connection_dialog(Some(uid));
                }
            }
            Command::DeleteConnection => self.confirm_delete(),
            Command::DropObject
                if self
                    .tree
                    .selected()
                    .is_some_and(|r| r.kind == RowKind::Server) =>
            {
                self.confirm_delete();
            }
            Command::Connect => {
                if let Some(uid) = self.tree.selected_server().map(|s| s.uid) {
                    self.connect_server(uid);
                }
            }
            Command::Disconnect => {
                if let Some(uid) = self.tree.selected_server().map(|s| s.uid) {
                    self.request_bulk(Bulk::Disconnect(uid));
                }
            }
            Command::ContextMenu if self.focus == Focus::Results => {
                let a = self.frame.grid_area;
                self.open_results_menu((a.x + 2, a.y + 1));
            }
            Command::ContextMenu if !self.tree.servers.is_empty() => self.open_context_menu(),
            Command::ExportResult => self.open_export_dialog(None, None),
            Command::NewFromTemplate => self.open_template_picker(),
            Command::ExportDefinition => {
                if let Some(target) = self.selected_database() {
                    let initial = format!("{}.pgdef", target.1);
                    self.open_definition_dialog(true, &initial, target);
                }
            }
            Command::LoadDefinition => {
                if let Some(target) = self.selected_database() {
                    self.open_definition_dialog(false, "", target);
                }
            }
            Command::InstallTemplates => self.start_setup(false),
            Command::RunSetup => self.start_setup(true),
            Command::ShowTemplatesFolder => self.show_templates_folder(),
            Command::Help => self.open_key_help(),
            Command::KeyboardShortcuts => self.open_shortcuts(),
            Command::ThirdPartyLicences => self.open_licences(),
            Command::About => self.open_about(),
            Command::RefreshTree => self.refresh(),
            Command::ShowInNewTab => self.show_in_new_tab(),
            Command::EditInQueryTab => self.edit_in_query_tab(),
            Command::SelectTopRows => self.select_top_rows(),
            Command::Complete if in_view => self.open_completion(true),
            Command::Psql => self.open_psql_dialog(""),
            c if in_view && editor_action(c).is_some() => {
                if let Some(action) = editor_action(c) {
                    self.edit(action);
                }
            }
            Command::Copy if in_view => self.copy(false),
            Command::Cut if in_view => self.copy(true),
            Command::Paste if in_view => {
                let text = self.clipboard.paste();
                if !text.is_empty() {
                    self.edit(Action::Insert(text));
                }
            }
            Command::Find if in_view => self.open_find(),
            Command::FindNext if in_view => self.find_again(true),
            Command::FindPrev if in_view => self.find_again(false),
            Command::ToggleSystemObjects => self.toggle_system_objects(),
            Command::FindObject if in_tree => self.open_find_object(),
            Command::QuickSearch if in_tree && !self.tree.servers.is_empty() => {
                self.search = Some(String::new());
                self.status = "Quick search: ".to_owned();
            }
            Command::Up if in_tree => self.tree.move_cursor(-1),
            Command::Down if in_tree => self.tree.move_cursor(1),
            Command::PageUp if in_tree => self.tree.move_cursor(-(self.page() as isize)),
            Command::PageDown if in_tree => self.tree.move_cursor(self.page() as isize),
            Command::Home if in_tree => self.tree.move_cursor(isize::MIN / 2),
            Command::End if in_tree => self.tree.move_cursor(isize::MAX / 2),
            Command::Right if in_tree => self.expand(),
            Command::Left if in_tree => self.collapse(),
            Command::Accept if in_tree => self.toggle(),
            Command::Up
            | Command::Down
            | Command::PageUp
            | Command::PageDown
            | Command::Home
            | Command::End
            | Command::Left
            | Command::Right
            | Command::DocStart
            | Command::DocEnd
            | Command::Accept => {}
            c if editor_action(c).is_some() => {}
            other => {
                self.status = format!("'{}' is not available yet", other.name().replace('_', " "));
            }
        }
    }

    fn page(&self) -> usize {
        self.frame.tree_height.max(2) - 1
    }

    fn open_menu(&mut self, index: usize) {
        self.menu = Some(MenuState::open(&self.menus, index, &|c| self.is_enabled(c)));
    }

    // ---- tabs --------------------------------------------------------------------

    fn add_tab(&mut self, body: TabBody, view: TextView) -> u64 {
        self.next_tab += 1;
        let id = self.next_tab;
        self.tabs.push(Tab {
            id,
            body,
            server: None,
            database: None,
            view,
            lower_focused: false,
        });
        self.active_tab = self.tabs.len() - 1;
        self.focus = Focus::Tabs;
        id
    }

    /// A new query tab (the next number) showing `view`; not connected yet.
    fn add_query_tab(&mut self, view: TextView) -> u64 {
        self.next_query += 1;
        let state = QueryState::new(
            self.settings.query.auto_commit,
            self.settings.query.auto_rollback,
        );
        self.add_tab(TabBody::Query(self.next_query, Box::new(state)), view)
    }

    fn tab_mut(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    /// Query state of the active tab.
    fn query(&self) -> Option<&QueryState> {
        self.tabs[self.active_tab].query()
    }

    fn query_mut(&mut self) -> Option<&mut QueryState> {
        self.tabs[self.active_tab].query_mut()
    }

    /// Runs `f` on the active query tab; a non-empty result goes to the status line.
    fn toggle_query(&mut self, f: impl FnOnce(&mut QueryState) -> String) {
        if let Some(q) = self.query_mut() {
            let status = f(q);
            if !status.is_empty() {
                self.status = status;
            }
        }
    }

    fn tab_index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    // ---- dialogs ------------------------------------------------------------------

    fn error(&mut self, text: &str) {
        self.dialogs.push(Dialog::message("Error", text, true));
    }

    fn dialog_event(&mut self, event: DialogEvent) {
        match event {
            DialogEvent::None => {}
            DialogEvent::Cancelled => {
                let Some(d) = self.dialogs.pop() else {
                    return;
                };
                match d.kind {
                    DialogKind::AskAi { .. } => self.keep_ai_draft(&d),
                    DialogKind::AiModelOther => self.ai_rebuild_models(),
                    DialogKind::ConfirmProfilerSettings { tab } => self.profiler_answer(tab, false),
                    DialogKind::TemplateManager => self.templates.manager = None,
                    DialogKind::TemplateParam { field, .. } => self.param_dialog_cancelled(field),
                    DialogKind::TemplateInsert { .. } => self.templates.insert.clear(),
                    // the next file dialog starts in the folder again (D-070)
                    kind if files::is_file_dialog(&kind) => self.file_dialog_closed(),
                    _ => {}
                }
            }
            DialogEvent::Button(id) => {
                let Some(dialog) = self.dialogs.pop() else {
                    return;
                };
                match (dialog.kind.clone(), id) {
                    // Cancel in a file dialog, as Esc: the next one starts in the
                    // folder again (D-070)
                    (kind, Button::Cancel) if files::is_file_dialog(&kind) => {
                        self.file_dialog_closed()
                    }
                    (DialogKind::ConfirmProfilerRestore { server }, Button::Yes) => {
                        self.run_profiler_restore(server);
                    }
                    (DialogKind::ConfirmProfilerRestore { server }, Button::Forget) => {
                        self.forget_profiler_changes(server);
                    }
                    (DialogKind::Settings, Button::Ok) => self.apply_settings(dialog),
                    (DialogKind::AiSettings, Button::Ok) => self.apply_ai_settings(dialog),
                    (DialogKind::AiModelOther, Button::Ok) => self.ai_model_typed(&dialog),
                    (DialogKind::AiModelOther, Button::Cancel) => self.ai_rebuild_models(),
                    (DialogKind::AskAi { tab }, Button::Ok) => self.ask_ai(dialog, tab),
                    (DialogKind::AskAi { .. }, Button::Cancel) => self.keep_ai_draft(&dialog),
                    (DialogKind::FindObject, Button::Ok) => self.find_chosen(dialog),
                    (DialogKind::PsqlCommand, Button::Ok) => {
                        let text = dialog.text("cmd").unwrap_or("").to_owned();
                        self.run_psql(dialog, &text);
                    }
                    (DialogKind::Connection { server }, Button::Ok) => {
                        self.apply_connection(dialog, server)
                    }
                    (DialogKind::Login { server }, Button::Ok) => self.apply_login(&dialog, server),
                    // as disconnecting: questions first, then the server's tabs close
                    (DialogKind::ConfirmDelete { server }, Button::Yes) => {
                        self.request_bulk(Bulk::Delete(server));
                    }
                    (DialogKind::Find, Button::Cancel) => {}
                    (DialogKind::Find, button) => self.find_dialog_done(dialog, button),
                    (DialogKind::ReplaceConfirm, button) => self.replace_confirm_done(button),
                    (DialogKind::SaveChanges { tab }, Button::Yes) => {
                        self.save_before(tab, false);
                    }
                    (DialogKind::QuitSaveChanges { tab }, Button::Yes) => {
                        self.save_before(tab, true);
                    }
                    (DialogKind::QuitSaveChanges { tab }, Button::No) => {
                        if let Some(b) = self.closing.bulk.as_mut() {
                            b.skip.push(tab);
                            let what = b.what;
                            self.request_bulk(what);
                        }
                    }
                    (DialogKind::SaveChanges { tab }, Button::No) => {
                        self.request_close_tab(tab, false)
                    }
                    (DialogKind::CloseTransaction { tab }, Button::Commit) => {
                        self.commit_and_close(tab);
                    }
                    (DialogKind::CloseTransaction { tab }, Button::Rollback) => self.close_tab(tab),
                    (DialogKind::QuitTransactions, Button::Commit) => self.commit_bulk(),
                    (DialogKind::QuitTransactions, Button::Rollback) => {
                        // closing the connections rolls the transactions back
                        if let Some(b) = self.closing.bulk.take() {
                            self.finish_bulk(b.what);
                        }
                    }
                    (DialogKind::CancelWait { tab }, Button::Close) => self.abort_query_conn(tab),
                    (DialogKind::ConfirmCancelBackend { tab }, Button::Yes) => {
                        self.send_signal(tab, crate::dashboard::Signal::Cancel);
                    }
                    (DialogKind::ConfirmProfilerSettings { tab }, button) => {
                        self.profiler_answer(tab, button == Button::Yes);
                    }
                    (DialogKind::Plan { text }, Button::Copy) => self.copy_plan(dialog, &text),
                    (DialogKind::ProfilerFilter { tab }, Button::Ok) => {
                        self.apply_profiler_filter(&dialog, tab);
                    }
                    (DialogKind::ConfirmTerminateBackend { tab }, Button::Yes) => {
                        self.send_signal(tab, crate::dashboard::Signal::Terminate);
                    }
                    (kind, Button::Ok | Button::Places) if files::is_file_dialog(&kind) => {
                        self.file_dialog_done(dialog, id)
                    }
                    (
                        DialogKind::ConfirmDefinitionOverwrite {
                            server,
                            database,
                            path,
                        },
                        Button::Yes,
                    ) => self.start_job(JobKind::Export(path), (server, database)),
                    (DialogKind::TemplateManager, button) => self.manager_button(dialog, button),
                    (DialogKind::TemplateName { what, target }, Button::Ok) => {
                        self.template_name_done(dialog, what, &target);
                    }
                    (DialogKind::ConfirmTemplateDelete { op }, Button::Yes) => {
                        self.start_library_op(op);
                    }
                    (DialogKind::TemplateProps { tab }, Button::Ok) => {
                        self.template_props_done(&dialog, tab);
                    }
                    (DialogKind::TemplateParam { tab, field }, button) => {
                        self.param_dialog_button(dialog, tab, field, button);
                    }
                    (DialogKind::TemplateInsert { tab }, Button::Ok) => {
                        self.insert_chosen(&dialog, tab);
                    }
                    (DialogKind::TemplateInsert { .. }, _) => self.templates.insert.clear(),
                    (DialogKind::TemplateSave { tab }, Button::Ok) => {
                        self.template_save_chosen(dialog, tab);
                    }
                    (DialogKind::ConfirmTemplateOverwrite { tab, path }, Button::Yes) => {
                        self.write_template(tab, path, true);
                    }
                    (DialogKind::ConfirmBuiltinSave { tab }, button) => {
                        self.builtin_save_answer(tab, button);
                    }
                    (DialogKind::ConfirmTemplateParamDelete { tab, index }, Button::Yes) => {
                        self.delete_param(tab, index);
                    }
                    (DialogKind::TemplateVariant { tab }, Button::Ok) => {
                        self.template_variant_chosen(dialog, tab);
                    }
                    (DialogKind::EditRow { .. }, Button::Ok) => self.row_dialog_ok(dialog),
                    (DialogKind::EditRowValue { field }, Button::Ok) => {
                        self.value_box_done(&dialog, field);
                    }
                    (DialogKind::TemplatePicker, Button::Ok) => self.template_chosen(dialog),
                    (DialogKind::TemplateRow, Button::Ok) => self.row_done(dialog),
                    (DialogKind::ConfirmExportOverwrite { path, options }, Button::Yes) => {
                        self.start_export(path, options);
                    }
                    (DialogKind::ConfirmOverwrite { path }, Button::Yes) => self.save_chosen(path),
                    // No: the other setup steps still run (templates are kept)
                    (DialogKind::ConfirmTemplatesOverwrite { all_steps }, b) => {
                        self.finish_setup(all_steps, b == Button::Yes);
                    }
                    _ => {}
                }
            }
        }
        // a save for closing / quitting that was cancelled or failed: the tab stays
        // open, quitting stops
        // (a save being written counts too, D-072)
        let saving = self.saving()
            || self.dialogs.iter().any(|d| {
                matches!(
                    d.kind,
                    DialogKind::SaveFile
                        | DialogKind::ConfirmOverwrite { .. }
                        | DialogKind::TemplateSave { .. }
                        | DialogKind::ConfirmTemplateOverwrite { .. }
                        | DialogKind::ConfirmBuiltinSave { .. }
                )
            });
        if !saving {
            self.closing.saves_off();
        }
        if !saving
            && !self.dialogs.iter().any(|d| {
                matches!(
                    d.kind,
                    DialogKind::QuitSaveChanges { .. } | DialogKind::QuitTransactions
                )
            })
        {
            self.closing.questions_off();
        }
    }
}

/// A request on the query tab's connection would end its result (D-019, D-046, D-054).
const CONNECTION_BUSY: &str =
    "The query tab's session is busy.\nWait for the query (or close its result) first.";

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

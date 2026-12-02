# pgtc — Design Decisions

Living document. Every decision gets an ID (D-xxx), a short rationale and a status.
Status values: **Accepted** · **Proposed** · **Open** · **Deferred** · **Withdrawn**.

Short name / executable: **`pgtc`**. Long name: **Postgres terminal commander** (D-030).

---

## 1. Vision

pgtc is a PostgreSQL administration tool written in Rust that runs entirely
inside a terminal. It must be usable locally and over SSH, with no GUI, browser or
desktop dependency.

---

## 2. Decisions

### D-001 — Implementation language: Rust
- **Status:** Accepted
- **Rationale:** Single static-ish binary, no runtime to install, memory safety,
  good cross-platform story, mature PostgreSQL and terminal UI libraries.

### D-002 — Pure terminal application (TUI)
- **Status:** Accepted
- **Details:** Full-screen text UI that runs in any terminal emulator. No X11/Wayland,
  no web server, no embedded browser. It must work identically over an SSH session.
- **Consequences:**
  - Keyboard-first interaction; mouse support is optional/nice-to-have.
  - Must degrade gracefully on limited terminals (16 colors: *Terminal default* scheme,
    D-014; no Unicode box drawing: *ASCII frames* setting, D-051).
  - No reliance on OS clipboard being available (over SSH it often isn't) —
    clipboard support should be best-effort (e.g. OSC 52).

### D-003 — Target platforms
- **Status:** Accepted
- **Required:** Windows (Windows Terminal, conhost/PowerShell), Linux.
- **Desired:** macOS (Terminal.app, iTerm2).
- **Consequences:** Every dependency must be cross-platform; no Unix-only APIs
  (termios, signals) used directly — go through the terminal library abstraction.
  CI should build and test on all three OSes (*deferred* until the CI system is
  chosen, D-025, D-051).

### D-004 — Terminal UI library: ratatui + crossterm backend
- **Status:** Accepted
- **Choice:** `ratatui` (0.30.x) with the `crossterm` backend (`ratatui-crossterm`).
- **Rationale:**
  - ratatui is the most mature and actively maintained Rust TUI library
    (community successor of `tui-rs`), with a large ecosystem of widgets.
  - crossterm works natively on Windows (console API), Linux and macOS, and over SSH.
    It is ratatui's default backend.
- **Rejected alternatives:**
  - `termion` — Unix only, no Windows support.
  - `termwiz` — cross-platform but smaller community and fewer widgets.
  - `cursive` — higher-level retained-mode model, less control over complex layouts
    such as large result grids.
- **Notes:** ratatui has no built-in multi-line text editor widget — see D-015.

### D-005 — Icons and fonts (withdrawn)
- **Status:** Withdrawn (2026-11-14, D-063)
- **Was:** optional Nerd Font icons in the object tree and the tab strip, off by
  default, switched on in the Settings dialog; with icons off each icon was empty
  space of the same width.
- **Now:** pgtc has **no icons** and needs no special font. Everything is plain text;
  the two cells an icon took in tree rows and tab names are gone. The `ui.icons`
  setting no longer exists (an old `settings.toml` that still has it loads normally,
  the key is ignored).
- **Rationale:** in use the icons had no real value, while costing a setting, a font
  the user has to install on every client machine, and width in every tree row.

### D-006 — PostgreSQL client: tokio-postgres (async, tokio runtime)
- **Status:** Accepted
- **Choice:** `tokio-postgres` (rust-postgres project) on the `tokio` async runtime.
- **Rationale:**
  - Pure Rust implementation of the PostgreSQL wire protocol — no libpq / C library,
    keeps the single cross-platform binary goal.
  - Closest-to-the-protocol client that is still practical:
    - **Simple query protocol** (`simple_query`) — runs arbitrary user SQL, including
      multiple statements, DDL, `DO` blocks, `VACUUM`; values returned as text.
      Used by the SQL editor.
    - **Extended protocol** (prepared statements, typed parameters) — used for
      pgtc's own catalog/metadata queries.
    - **Query cancellation** via `CancelToken` (real PostgreSQL cancel request).
    - **COPY IN/OUT** streaming — import/export. *Later* (not in the first alpha,
      D-051): `COPY … FROM STDIN / TO STDOUT` is not supported in query tabs.
    - **LISTEN/NOTIFY** and **server notices** (`RAISE NOTICE`, warnings,
      `VACUUM VERBOSE` output) — shown in the Messages tab (D-019, D-051).
    - Column metadata (names, type OIDs) for the result grid.
  - Async: database work never blocks the UI.
  - Mature, widely used; foundation for most of the Rust PostgreSQL ecosystem.
- **Lower-level fallback:** `postgres-protocol` (message encoding/decoding used by
  tokio-postgres) is available if a feature is needed that tokio-postgres does not expose.
- **Known limitation:** no replication protocol support (logical replication streams,
  base backup). Replication *monitoring* (`pg_stat_replication`, replication slots)
  is plain SQL and unaffected.
- **Rejected alternatives:**
  - `sqlx` — application-oriented (compile-time checked queries), no query
    cancellation, awkward for ad-hoc SQL with unknown result shape.
  - `diesel`, `sea-orm` — ORMs, not suited for an admin tool.
  - libpq bindings (`pq-sys`) — require the C library on every platform.
- **TLS:** `rustls` via `tokio-postgres-rustls` — see D-007.

### D-007 — Core supporting crates
- **Status:** Accepted
- These crates form the project skeleton and are used from the first line of code.

| Need | Crate(s) | Purpose |
|------|----------|---------|
| TLS | `rustls` (via `tokio-postgres-rustls`) | Encrypted connections to PostgreSQL; pure Rust, no OpenSSL/OS TLS dependency. |
| Command-line arguments | `clap` | Argument parsing (e.g. `--setup`, connection arguments). |
| Config files | `serde` + `toml` | Settings and saved connections. |
| Config/data folder paths | own code in `pgc-core` (D-039) | Per-OS locations: Windows `%APPDATA%`, Linux `~/.config` (XDG), macOS `~/Library/Application Support`. |
| Error handling | `thiserror` + `anyhow` | `thiserror` for typed errors in library modules, `anyhow` for propagation in the application layer. |
| Logging | `tracing` + `tracing-appender` | Structured logging to a file (a TUI cannot log to the screen). |
| Password storage | none — own `.pgpass` parser | See D-008. |
| Clipboard | `arboard` + crossterm OSC 52 (`CopyToClipboard`) | See D-023. |

- Feature-specific crates are decided together with the feature (e.g. editor D-015,
  export D-021). Testing tools: deferred (D-024).

### D-008 — Password storage: .pgpass only
- **Status:** Accepted
- **Choice:** Passwords are stored only in PostgreSQL's standard password file
  (`.pgpass`). No OS credential store (`keyring` rejected).
- **Rationale:**
  - Simple; works everywhere, including headless Linux servers and SSH sessions,
    where an OS keyring is often unavailable or locked.
  - Standard PostgreSQL mechanism, shared with psql, pg_dump and other clients —
    existing user setups work immediately.
- **Details:**
  - Location: `PGPASSFILE` environment variable if set; otherwise `~/.pgpass`
    (Linux/macOS) or `%APPDATA%\postgresql\pgpass.conf` (Windows).
  - Format: `hostname:port:database:username:password`, one entry per line, `*` as
    wildcard, `\:` and `\\` escapes, lines starting with `#` are comments; first
    matching line wins (same rules as libpq).
  - On Linux/macOS the file is ignored if its permissions are wider than `0600`
    (same as libpq).
  - tokio-postgres does not read `.pgpass`; pgtc implements a small parser.
  - If no matching entry exists, the user is prompted for the password at connect time.
- **Known trade-off:** `.pgpass` is plain text, protected only by file permissions.
- **Saving passwords:** the user decides, per connection, via a **"Save password"
  checkbox** in the login/connection dialog (unchecked by default).
  - When checked and the connection succeeds, pgtc writes the entry to `.pgpass`.
  - If an entry with the same host, port, database and username already exists, it is
    replaced; otherwise a new line is appended. Other lines and comments are preserved.
  - If the file does not exist it is created; on Linux/macOS with `0600` permissions.

### D-009 — Main window layout
- **Status:** Accepted
- **Structure:** menu bar on top; below it a window split into a left and a right pane;
  the window status line at the bottom (D-063).

```
+----------------------------------------------------------------+
| Menu bar                                                       |
+---------------------------+------------------------------------+
| Connections / Object tree | [Default] [customers] [Query 1]    |
|                           +------------------------------------+
| v Server A (connected)    | -- SQL definition of the object    |
|   v Databases             |    selected in the tree            |
|     v mydb                |                                    |
|       v Schemas           | CREATE TABLE public.customers (    |
|         v public          |     id integer NOT NULL,           |
|           v Tables        |     ...                            |
|             > customers   | );                                 |
| > Server B                |                                    |
+---------------------------+------------------------------------+
| Window status line (messages)                                  |
+----------------------------------------------------------------+
```

- **Left pane — Connections and object tree:**
  - Tree view. Expandable nodes are marked `►` (collapsed) and `▼` (expanded).
  - Top level lists the configured server connections.
  - Each connected server expands into its tree of SQL objects (databases, schemas,
    tables, columns, indexes, functions, triggers, ...).
  - Multiple servers can be connected at the same time.
- **Right pane — Tabbed object view:**
  - The right pane holds **multiple tabs**.
  - **Default tab:** exactly one. Selecting an object in the tree always shows it in the
    default tab (replacing what was shown there).
  - **"Show in new tab"** (`F3`) — opens the object selected in the tree in a new tab
    (key only, not in the context menus, D-049).
  - **"New query"** — context menu option that opens a new query tab (on a database or
    an object below it, D-049).
  - An object tab shows the object selected in the tree (database, table, column,
    index, function, trigger, ...).
  - **By default shows the SQL definition** of the object.
  - Viewing the definition is the primary function for the first version.
  - **Later:** modifying the object from this view.
  - Note (D-002, keyboard-first): the context menu must also be reachable from the
    keyboard, not only by right click — `F2` (D-016).

### D-010 — PostgreSQL version support: versioned SQL templates (reused from pgAdmin)
- **Status:** Accepted
- **Problem:** catalog queries differ between PostgreSQL versions; Rust has no class
  inheritance to "override" only the queries that changed.
- **Approach (same model as pgAdmin 4):**
  - Every catalog / definition query is a separate SQL template file, organised per
    object type and per version folder:
    ```
    sql/<object>/default/   all queries (baseline)
    sql/<object>/16_plus/   only queries that differ from 16 onwards
    sql/<object>/17_plus/   ...
    ```
  - **Version resolver:** for (object, query name, server version) walk the version
    folders from newest to oldest, skip folders newer than the server, return the first
    folder that contains the file; fall back to `default`. Only changed files are
    duplicated — "inheritance per file".
  - Server version is taken from `server_version_num` after connecting.
  - **Templates:** `minijinja` (Rust implementation of Jinja2), so small in-file
    differences use conditions (`{% if server_version >= 160000 %}`) and shared
    fragments use macros — same syntax as pgAdmin.
  - Template files are **embedded in the binary** at compile time (`include_str!` /
    `include_dir`) — no loose files to distribute.
  - Values that come from the user are passed as bind parameters (`$1`, ...), never
    pasted into the SQL text by the template.
- **Reuse of pgAdmin SQL:**
  - pgAdmin 4's SQL templates (~2000 files under `web/pgadmin/browser/**/templates`)
    are reused and adapted. Reference copy: `F:\razno\pgadmin4`.
  - License: pgAdmin is under the PostgreSQL Licence (permissive). The pgAdmin
    copyright notice and license text must be kept with the reused files
    (e.g. `THIRD_PARTY_LICENSES` / header in the template folder).
  - pgAdmin-specific template filters must be implemented in minijinja:
    `qtIdent`, `qtLiteral`, `qtTypeIdent`, `hasAny`; and `_()` (translation —
    returns the text unchanged).
  - **Scope of reuse:** read-only catalog queries (`properties.sql`, `nodes.sql`,
    `stats.sql`, ...). pgAdmin's DDL-generating templates (`create.sql`, `update.sql`)
    are **not** reused for object definitions — they depend on data prepared by
    pgAdmin's Python code; see "Object definitions" below.
- **Object definitions (SQL shown in the object view):**
  - Wherever PostgreSQL provides a function that returns the definition, it is used,
    so definitions stay correct for new server versions without changes in pgtc.
    All of these exist in PostgreSQL 11:

    | Function | Returns | Since |
    |----------|---------|-------|
    | `pg_get_viewdef` | view / materialized view query | 7.x |
    | `pg_get_ruledef` | rule definition | 7.x |
    | `pg_get_indexdef` | `CREATE INDEX ...` | 7.x |
    | `pg_get_constraintdef` | PK / FK / CHECK / UNIQUE / EXCLUDE | 7.4 |
    | `pg_get_triggerdef` | `CREATE TRIGGER ...` | 7.x |
    | `pg_get_expr` | defaults, partition bounds, stored expressions | 7.x |
    | `pg_get_functiondef` | `CREATE OR REPLACE FUNCTION/PROCEDURE ...` | 8.4 |
    | `pg_get_function_arguments` / `_identity_arguments` / `_result` | function signature parts | 8.4 |
    | `pg_get_serial_sequence` | sequence owned by a column | 8.0 |
    | `pg_get_partkeydef` | `PARTITION BY ...` clause | 10 |
    | `pg_get_statisticsobjdef` | `CREATE STATISTICS ...` | 10 |

  - Objects without such a function (there is no `pg_get_tabledef`, even in PG 18) —
    tables, sequences, types, roles, databases, schemas — have their definition
    assembled by pgtc, using the functions above for the parts
    (defaults, constraints, indexes, triggers, partition key).
- **Testing:** every query runs in CI against every supported PostgreSQL version
  (e.g. Docker images), to catch version differences (*deferred* with CI, D-051;
  until then the ignored real-server tests are run by hand).
- **Minimum supported PostgreSQL version: 11** — same as pgAdmin 4 (its oldest
  version folder is `11_plus`; folders for older versions have been removed).

### D-011 — Connection design and handling of new server versions
- **Status:** Accepted (initial concept, may be refined)
- **Goal:** a new PostgreSQL release should need little or no rework.
- **Server version is a number:**
  - After connecting, `server_version_num` (e.g. `170002`) is read and stored as a number.
  - No code enumerates known versions (no `match` over 16, 17, ...). The template
    resolver (D-010) picks the newest version folder not newer than the server, so a new
    major version automatically uses the newest existing queries.
  - Result: a new PostgreSQL release needs no code change unless its catalog changed;
    then only a new SQL file or a feature entry is added.
- **Unknown newer versions:** connection is allowed; a non-blocking warning is shown
  (e.g. "PostgreSQL 19 – not yet verified with pgtc").
- **Feature table — version checks in one place:**
  - One table in code maps features to the first version that has them, e.g.
    ```rust
    (Feature::LastSeqScan,      160000),
    (Feature::NullsNotDistinct, 150000),
    ```
  - Templates and code test features (`{% if has("LastSeqScan") %}`), not raw version
    numbers. Supporting a new version feature = one line in the table + template change.
- **Saved connection (configuration file, D-007):** name, host, port, maintenance
  database, username, SSL mode. Password comes from `.pgpass` (D-008).
- **Runtime connections:**
  - A PostgreSQL connection is bound to a single database, so a connected server opens
    additional connections on demand:
    - one per database expanded in the object tree; collapsing the database closes
      it and drops what was loaded below it (expanding again connects and loads
      again), so no session of the tree keeps a database from being dropped;
      collapsing the server row does the same for all its databases (the server
      connection stays);
    - one per query tab — a long-running query does not block the tree and can be
      cancelled independently.
  - Each connection runs in its own async task (tokio, D-006). The UI communicates with
    it through channels (requests in, results/notices out) and never waits on the
    database.
- **Testing new versions:** CI runs against a list of PostgreSQL versions; supporting a
  new release starts by adding it to that list (*deferred* with CI, D-051).

### D-012 — Database structure export and sync from a definition (beyond pgAdmin)
- **Status:** Accepted (details in D-048)
- **Features:**
  1. **Export database definition** — save the whole structure of a database into a
     single file.
  2. **Load database definition** — compare a definition file with a live database and
     generate only the SQL needed to bring the database to the structure in the file.
     A clone is a load into an empty database.
- **File format: JSON** (`serde` + `serde_json`), file extension **`.pgdef`**.
  - Content is plain JSON; editors need a one-time association of `.pgdef` with JSON
    for syntax highlighting.
  - Suits the deeply nested structure (database → schemas → tables → columns,
    constraints, indexes, triggers ...); TOML is awkward for deep nesting, XML is
    verbose and less convenient in Rust.
  - **Deterministic output:** pretty-printed, objects always sorted by name, so two
    exports of the same structure produce identical files and changes show as clean
    diffs (git-friendly).
  - serde keeps the model independent of the format; other formats could be added later
    at low cost if needed.
  - **Format number:** the file starts with `"format": 1`; pgtc always writes it. A
    file without `format` is read as format 1 (files exported before the number
    existed). A file with a higher number than this pgtc knows is not loaded: *This
    definition file was written by a newer pgtc (format N).* The number goes up only
    when an older pgtc could no longer read a newer file correctly; a new optional
    field does not change it, and fields this pgtc does not know are ignored.
  - **Not a definition file:** a JSON file whose top level has keys, none of them a
    definition file's (`format`, `extensions`, `schemas`), is refused — some other
    JSON file picked by mistake would otherwise read as an empty database. Unknown
    keys beside known ones stay ignored; `{}` is an empty database.
- **Shared structure model:** one in-memory model (Rust structs describing the database
  structure):
  - Export = read database → model → write JSON file.
  - Load = read file → model; read the live database → model; compare the two →
    generate the sync statements.
  - The file is self-contained and can be loaded on another pgtc instance or machine.
  - Objects are stored as **structured properties** (e.g. column name, type, nullable,
    default), not only as DDL text, so the sync can generate precise `ALTER` statements.

### D-013 — Developer templates (beyond pgAdmin)
- **Status:** Accepted
- **Purpose:** the user picks a template for an object type, enters a **minimal set of
  data**, and gets the **complete, ready-to-run SQL**.
  - Example: template "Function" — user enters name, parameters and return type →
    pgtc produces the full `CREATE FUNCTION ...` statement.
- **Parameters:** each template defines its own, custom number of parameters; the
  template combined with the user-entered values produces the final SQL.
- **Version fallback — same mechanism as the catalog queries (D-010):**
  - Templates are organised in version folders; a template in `default/` works for all
    server versions.
  - If a version folder (e.g. `16_plus/`) contains the same template, that version is
    used when the current connection's server version matches; the resolver picks the
    newest folder not newer than the server version (D-011).
  - Rendering uses the same template engine (`minijinja`) as the catalog queries.
- **File extension:** `.pgtemplate` (one template per file).
- **Templates folder — the only one pgtc reads:** the user's data directory.

  | Platform | Templates folder |
  |----------|------------------|
  | Linux    | `~/.local/share/pgtc/developer_templates` |
  | macOS    | `~/Library/Application Support/pgtc/developer_templates` |
  | Windows  | `%APPDATA%\pgtc\developer_templates` |

  - The path is computed in `pgc-core` (D-028, D-039).
  - Inside the folder the version-folder layout applies (`default/`, `16_plus/`, ...).
  - No second (system-wide) folder and no merging by name: one folder, one file per
    template and version folder.
- **Templates that come with pgtc:**
  - **Embedded in the binary**, but only as the source for installing — pgtc never
    reads them directly. Without an installed templates folder the picker says
    *No developer templates — run Settings → Install templates*.
  - `pgtc --install-templates` (also `--setup`, D-047; *Settings → Install
    templates*) copies them into the templates folder; no administrator rights needed.
    - Folder **does not exist:** it is created and every template installed.
    - Folder **exists:** pgtc asks first whether to overwrite the templates that come
      with pgtc (on the command line `[y/N]`; no input means no). **Yes:** all of them
      are written, files of the same name are overwritten (so a new pgtc version
      brings its updated templates). **No:** nothing is written.
    - pgtc **never deletes** a template file; files of other names (the user's own
      templates) are never touched. Users who change a template that comes with pgtc
      save it under another name, so installing does not overwrite it.
- **Custom templates:**
  - Templates are created and changed in the **developer template editor** (*Tools →
    Developer templates…*, D-074) or written by hand and placed in the templates
    directory — the file format is the same.
  - pgtc **always scans the templates directory at runtime** and offers every
    template it finds; it must not assume that only the templates installed by default
    are present.
- **Template file format** — goals: very flexible (very different kinds of SQL) and
  still simple to write by hand.
  - One `.pgtemplate` file, two parts separated by `+++` lines:
    ```
    +++
    <parameter declarations — TOML>
    +++
    <SQL body — Jinja template (minijinja)>
    ```
  - **Header (TOML):** template metadata (`name`, `category`, `description`) and the
    parameters. pgtc builds the input dialog automatically from it.
  - **Body (Jinja):** standard Jinja syntax — `{{ value }}`, `{% if %}`, `{% for %}`,
    filters, macros — rendered with minijinja (same engine as D-010).
  - **Parameter declaration:** minimum is `name` + `type`. Optional: `label` (defaults
    to `name`), `required`, `default`, `help`, plus type-specific keys.
  - **`fill`** (`sql` only, not in `list` fields): the editor box grows to every row of
    the form left after the other fields (never below its normal 5 rows); several
    `fill` boxes share the free rows; a form that has to scroll keeps normal sizes.
    The built-in function, procedure, trigger, view and materialized view templates
    use it for their body / query.
  - **Parameter types:**

    | Type | Dialog shows | Example use |
    |------|--------------|-------------|
    | `text` | single-line input | return type, comment |
    | `identifier` | input validated as a PostgreSQL name | table, function, column names |
    | `number` | numeric input | fill factor, sequence start |
    | `bool` | checkbox | `IF NOT EXISTS`, `UNIQUE`, `SECURITY DEFINER` |
    | `choice` | dropdown — fixed `options`, live `source` (`schemas`, `tables`, `types`, `roles`, ..., D-050) or custom `query = "SELECT ..."` | schema, data type, owner |
    | `sql` | multi-line editor; `fill = true`: it takes the free rows of the form | function body, CHECK expression, WHERE clause |
    | `list` | table where the user adds/removes rows; own `fields` (sub-parameters) | function arguments, table columns, index columns |

  - **Context variables** available in every body: server version and feature checks
    (`{% if has("NullsNotDistinct") %}`, D-011) and the current database (D-046).
    Templates do not refer to the tree selection; pgtc fills choice defaults from it
    automatically (D-046).
  - **Filters:** `ident` quotes identifiers correctly (plus the filters from D-010),
    so template authors do not handle quoting themselves.
  - **Deliberately not supported (for now):** conditional show/hide of fields,
    cross-field validation, multi-page wizards — `{% if %}` in the body covers most cases.
  - **Result:** the generated SQL is shown as a live, read-only preview in the dialog;
    *OK* inserts it at the cursor of the query tab's editor (D-046). It is never
    executed automatically.
  - **Example — "Function" template:**
    ```
    +++
    name        = "Function"
    category    = "Functions"
    description = "Create a PL/pgSQL function"

    [[param]]
    name    = "schema"
    type    = "choice"
    source  = "schemas"
    default = "public"

    [[param]]
    name     = "name"
    label    = "Function name"
    type     = "identifier"
    required = true

    [[param]]
    name  = "args"
    label = "Arguments"
    type  = "list"
      [[param.fields]]
      name = "arg_name"
      type = "identifier"
      [[param.fields]]
      name   = "arg_type"
      type   = "choice"
      source = "types"

    [[param]]
    name    = "returns"
    label   = "Return type"
    type    = "text"
    default = "void"

    [[param]]
    name    = "language"
    type    = "choice"
    options = ["plpgsql", "sql"]
    default = "plpgsql"
    +++
    CREATE OR REPLACE FUNCTION {{ schema|ident }}.{{ name|ident }}(
    {%- for a in args %}
        {{ a.arg_name|ident }} {{ a.arg_type }}{% if not loop.last %},{% endif %}
    {%- endfor %}
    )
    RETURNS {{ returns }}
    LANGUAGE {{ language }}
    AS $$
    BEGIN
        -- TODO
    END;
    $$;
    ```

### D-014 — Menu bar and colour schemes
- **Status:** Accepted (initial version, may be refined)
- **Menu bar:** `File` · `View` · `Query` (D-041) · `Tools` · `Settings` · `Help`
- **File**
  - New connection… / Edit connection… / Delete connection… (D-035)
  - Connect / Disconnect
  - New query
  - Open SQL file… / Save SQL file (`Ctrl+S`) / Save SQL file as… (D-064)
  - Export database definition (`.pgdef`)… (D-012)
  - Load database definition (`.pgdef`)… (D-012)
  - Quit
- **View**
  - Refresh object tree
  - Edit in new query tab (`Ctrl+E`, D-049)
  - Select top 100 rows (`Ctrl+B` in the tree, D-056)
  - Find object… (`Ctrl+F` in the tree, D-055)
  - Next tab / Previous tab / Close tab
- **Tools**
  - Generate SQL from developer template… (D-013)
  - Developer templates… — create and edit templates (D-074)
  - psql command… (D-054)
  - Server dashboard (D-057)
  - SQL profiler (D-058)
  - Ask AI… (`F8` in a query tab, D-073)
- **Settings**
  - Settings… — dialog with colour scheme, ASCII frames, ... (contents: D-051)
  - AI… — AI provider, model and API key (D-073)
  - Install templates — same as `--install-templates` (D-013)
  - Run setup — same as `--setup`: every installation step (D-047)
  - Show templates folder — displays the path of the templates folder (a terminal
    app cannot open a file manager, especially over SSH)
- **Help**
  - Keyboard shortcuts — a scrolling window (Close button, `↑↓` / `PgUp` / `PgDn` /
    `Home` / `End` / mouse wheel) listing every bound key of the **active keymap**
    (user overrides show), grouped Everywhere · Object tree · Editor and object view ·
    Results · Dialogs and lists; each row is the key(s) and a short description of
    the command. Then "Other keys" (`Esc` + digit, `F9` + letter, `Alt` + letter),
    "If a key does not work" (D-053) and the path of `keymap.toml`. This is the list
    of **all** keys; **`F1` opens another window with only the keys that work now**
    (D-063).
  - Third-party licences — the same kind of window: the pgAdmin SQL licence (D-010)
    with a *Used by* note (pgtc's catalog queries adapted from pgAdmin's SQL templates),
    then the licences of all Rust crates in the program, each licence text with the
    crates it applies to. The crate list is generated with **`cargo-about`** (a
    build-time tool, not a dependency) into `THIRD_PARTY_LICENSES/rust-crates.txt`
    (config `about.toml`, template `about.hbs` beside it), committed and embedded;
    regenerated when dependencies change. It accepts only the D-017 licences, so a
    non-permissive dependency makes generation fail.
  - About pgtc — name, version, copyright, licence (PostgreSQL Licence) and a pointer
    to Third-party licences. No links until the project has a public address.
- **Rule:** every command-line action (e.g. `--setup`, `--install-templates`) also
  has a menu entry.
- **Colour schemes:**
  - Selected in the Settings dialog with a **combo box**; applied immediately and saved
    to the configuration.
- **Frame style (mc look):** windows (the object tree pane and the tab pane) have
  **double-line frames**; separators inside a window are **single lines** joined to
  the frame (`╟───╢`), e.g. the editor / results split and the grid column lines.
  Both windows start on the row under the menu bar. The tree window looks like the
  tab window: inside it, a **title strip** over the whole width with *Connections*
  centered, `─`, the tree rows (no frame title, no bottom rows). The tab window has no title (the tab strip
  names the tab, the tab status says where it comes from); inside it, top to bottom:
  **tab strip**, `─`, editor, `─`, **Results / Messages labels**, `─`, results, `─`,
  **tab status row** (D-019, D-043). Labels and status are rows of their own between
  separator lines, not text in the frame lines.
- **Focus colour:** the active tab of a strip (and the tree's title strip) has the
  colour `tabs.active` **only while its part has the focus** — the tree's title while
  the tree is focused, the main tab while the right frame is, the Results / Messages /
  result-set label while the results are. Otherwise it has `tabs.active_unfocused`
  (still apart from `tabs.inactive`), so one coloured strip shows where the focus is. The window status line is the
  bottom row of the screen, in its own colour `status.window` (the coloured line that
  was the key-hint bar, D-063). Dialogs, menus and combo lists keep
  single-line frames. Same for every colour scheme.
- **Combo boxes** (drop-downs) work the same in every dialog and in the developer
  template form (one shared implementation):
  - Closed: `Enter` / `Space` / click opens the list; `Left` / `Right` change the value.
  - Open: a framed list under the field (above it when there is no room);
    `Up` / `Down` / `PgUp` / `PgDn` / `Home` / `End` move, `Enter` / `Space` / click
    picks, `Esc` or a click outside closes, `Tab` closes and moves on, the wheel
    scrolls. Lists longer than the list box are filtered by typing.
  - Built-in schemes: **Classic** (default — Midnight Commander look, D-016),
    **Dark**, **Light**, and **Terminal default** (uses only the terminal's own 16
    colours — for limited terminals, D-002); plus **Tokyo Night** (its "Night"
    palette) and **Dracula**, which use exact 24-bit colours and need a terminal with
    true colour support.
  - **Readability rules** (checked by a test for every built-in scheme on the
    Windows Terminal "Campbell", xterm and VGA palettes; "Terminal default" on dark and
    light terminals): text roles have contrast ≥ 3 (quiet roles such as hints, borders,
    comments ≥ 2); selected / focused items, inputs, the menu bar, status line, grid
    header and cursor differ visibly from their surroundings; hotkey letters differ by
    colour **and are underlined** in the 16-colour schemes.
  - The text cursor is also drawn in reverse video (editor, dialog inputs), so it is
    visible whatever cursor colour the terminal uses.
  - Scheme files use mc-like sections (core, dialog, menu, status, editor, ...).
  - User schemes: `.toml` files in a user directory
    (e.g. Linux `~/.local/share/pgtc/themes`, equivalent per-OS paths via
    `pgc-core`, D-039), scanned at runtime. No scheme editor in the app — same rule as
    developer templates (D-013).
- **Menu activation:** `F9`, then arrows and highlighted hotkey letters (as in
  Midnight Commander, D-016).

### D-015 — SQL editor widget: own widget on `ropey`, own SQL lexer
- **Status:** Accepted
- **Requirements:** user friendly, and fast with **very large SQL scripts**.
- **Choice:** pgtc's own editor widget (on ratatui), with:
  - **Text buffer: `ropey`** — B-tree rope storing byte/char/line counts in every node;
    fast edits and fast jumps to any line/offset even in files of hundreds of MB.
    Same approach as Zed's own rope (SumTree), but MIT-licensed, published and mature
    (used by the Helix editor).
  - **Syntax highlighting: own SQL lexer (pure Rust)** — only one highlighter, for
    PostgreSQL SQL. No general multi-language highlighting.
    - Tokens: keywords, identifiers (incl. quoted), strings (incl. `E''`), numbers,
      comments (`--`, `/* */`), PostgreSQL dollar quoting (`$$ ... $$`, `$tag$`).
    - **Function and `DO` bodies are code:** a dollar quote whose previous word is
      `AS` or `DO` (also on the line before, comments between) is a body — its text
      is lexed as SQL (keywords incl. PL/pgSQL ones such as `DECLARE`, `ELSIF`,
      `LOOP`, `RAISE`, `PERFORM`, strings, comments, numbers), its `$tag$` drawn like
      a string. The first closing `$tag$` of an open body always ends it (also inside
      an unclosed string or comment of the body, and the bodies inside it — as
      PostgreSQL reads it); a body inside a body (`CREATE FUNCTION … AS $g$` in a
      `DO` block) and dollar-quoted strings with another tag work inside. Every other
      dollar quote (`SELECT $$text$$`) stays a string. The language is not known at
      the `$$`, so a body in another language (`plpython3u`) is also drawn as SQL.
    - Only the **visible lines** are lexed on each screen refresh.
    - Lexer state at the start of lines (inside block comment / dollar quote / string)
      is cached at checkpoints, built by a background scan when a file is opened; after an
      edit, re-lexing runs from the edited line until the state matches the cache again.
  - **Keys: standard editor keys** for text editing (as in Notepad / VS Code):
    Ctrl+C/X/V, Ctrl+Z/Y, Shift+arrows to select, Ctrl+F find, Ctrl+Home/End,
    Tab indent. No Vim/Emacs modes.
    - Additionally mc / Windows alternatives: `Ctrl+Insert` copy, `Shift+Insert` paste,
      `Shift+Delete` cut.
    - Commands (execute, save, ...) use mc-style F-keys (D-016).
  - Colours come from the colour schemes (D-014).
  - Planned functions: selection, undo/redo, find/replace, clipboard, highlighting.
- **Rejected alternatives:**
  - `ratatui-textarea` (fork of `tui-textarea`) — no syntax highlighting; line-list
    storage (`Vec<String>`) slows down on huge files.
  - `edtui` — Vim modal editing (not user friendly for most users); `syntect`
    highlighting slows down on big files.
  - `ratatui-code-editor` — right design (ropey + tree-sitter) but very early (0.0.3)
    and no SQL support.
  - Zed's `rope` crate — GPL-3.0 licence, not published, depends on Zed internals.
  - `tree-sitter` — full parse of large files is slower and uses several times the file
    size in memory; needs a C compiler for grammars. **Possible later addition** if
    features need a real syntax tree (autocomplete, statement-under-cursor, error
    marking).

### D-016 — General style: Midnight Commander look and keys
- **Status:** Accepted
- **Principle:** the general style of the application — screen layout, menus, dialogs,
  colours and shortcuts — follows **Midnight Commander (mc)**.
  Reference source: `F:\razno\mc` (`misc/mc.default.keymap`, `misc/skins/default.ini`).
- **Licence:** mc is GPL-3.0 — only its look, layout and key conventions are reused,
  **no source code**.
- **Screen:**
  - Overall layout as in mc (menu bar, two panels, one coloured line at the bottom),
    **with one deliberate difference: the right panel holds tabs** (default tab, object
    tabs, query tabs — D-009). mc's right panel has no tabs.
  - Menu bar always visible at the top (D-014).
  - **No key-hint bar** (D-063). The bottom line (in place of mc's `1Help 2Menu …`
    F-key bar) is the **window status line**; the keys are shown by `F1` (the keys that
    work now) and by Help → Keyboard shortcuts (all keys).
- **Keys (mc meanings, adapted):**

  | Key | mc | pgtc |
  |-----|----|-------------|
  | `F1` | Help | The keys that work now (D-063) |
  | `F2` | User menu | Context menu for the selected object |
  | `F3` | View | Show definition in a new tab |
  | `F4` | Edit | psql-style command line in a query tab (D-054) |
  | `F5` | Copy | **Execute** (in a query tab; as in pgAdmin / SSMS) · Template tab: test the template in its form (D-074) |
  | `Alt+Shift+C` | — | **Cancel running query** (as in pgAdmin, D-019) |
  | `F7` | Make dir | Query tab: insert SQL from a developer template (D-013, D-046) · Template tab: helper menu of the body editor (D-074) |
  | `F8` | Delete | Object tree: delete the selected saved connection (with confirmation, D-035). Database objects are dropped with the DROP developer templates (D-050) · Query tab: ask AI for SQL, inserted into the editor, not run (D-073) |
  | `F9` | Menu | Menu (D-014) |
  | `F10` | Quit | Quit; closes a dialog when one is open |
  | `Ctrl+Tab` / `F6` | Switch panel | Object tree ↔ right frame (D-032, D-060) |
  | `Ctrl+R` | Re-read | Object tree: refresh tree · Query tab: show/hide results pane |
  | `Ctrl+N` | — | New query tab (global) |
  | `Alt+S` / `Ctrl+S` | Quick search | Quick search in the tree |
  | `Ctrl+F` | Find object | Find an object below the selected tree row (D-055) |
  | `Ctrl+B` | — | Object tree: select the top 100 rows of the table / view in a new query tab (D-056) |
  | `Esc` + digit | F-key substitute | Same — for SSH sessions and macOS where F-keys often do not reach the program |

- **Text editing keys:** standard keys + mc/Windows `Ctrl+Insert` / `Shift+Insert` /
  `Shift+Delete` (D-015).
- **Colours and dialogs:** the default colour scheme **Classic** reproduces the mc look —
  blue panels, cyan selection, grey dialogs with cyan focus, yellow hotkey letters,
  `[< OK >]`-style buttons; uses only the 16 basic colours, so it works on any terminal.
- **OK from any field:** `Ctrl+Enter` (`dialog_ok` in `[dialog]`) presses the default
  button of a dialog (*OK*, *Run*, …) whatever has the focus — also a focused other
  button, the template form's `sql` box and lists; an open combo list first takes its
  highlighted item. Dialogs without a default button ignore it. It works only where
  the terminal reports Ctrl+Enter (Windows natively, terminals with the kitty
  keyboard protocol, D-053); elsewhere it arrives as plain `Enter`. No second key by
  default; another one can be bound in `keymap.toml`.
- **Context-dependent keys (as in mc's keymap sections):**
  - **Global keys** — same everywhere, never redefined by a context: `F1` Help,
    `F9` Menu, `F10` Quit/Close, `Ctrl+Tab` / `F6` switch panel, `Esc` + digit F-key
    substitute.
  - **Context keys** — meaning depends on the focused panel, e.g. `Ctrl+R`:
    - object tree: refresh tree (mc meaning);
    - query tab: show / hide the results pane (SSMS meaning).
  - The **`F1` window and the menus always show the keys of the current context**.
  - Actions of another context are reached by switching focus (`Ctrl+Tab` / `F6`) or via the menu
    (e.g. View → Refresh object tree from a query tab).
- **Configurable keymap:** built-in mc-style defaults; users can override keys in a
  `keymap.toml` file in their user directory (same pattern as templates and colour
  schemes: no editor in the app, file scanned at startup). The file has one section per
  context: `[global]`, `[tree]`, `[editor]`, `[results]`, `[dialog]`, `[template]`
  (D-074).

### D-017 — pgtc licence: PostgreSQL Licence
- **Status:** Accepted
- **Requirement:** as compatible with pgAdmin as possible.
- **Choice:** the **PostgreSQL Licence** (SPDX: `PostgreSQL`) — the same licence as
  pgAdmin 4 and PostgreSQL itself. Short, permissive (BSD/MIT-like).
  Copyright holder in `LICENSE`: **Darko Prenosil**.
- **Consequences:**
  - Reused pgAdmin SQL (D-010) and pgtc's own code are under the same licence;
    code can flow in both directions without friction.
  - **Dependencies must be permissively licensed** (MIT, Apache-2.0, BSD, ISC, Zlib,
    PostgreSQL, BSL-1.0, Unicode-3.0). BSL-1.0 is used by `clipboard-win` /
    `error-code` (`arboard` on Windows); Unicode-3.0 by the Unicode data tables in
    `unicode-ident` (derive macros) and `unicode-normalization` / `unicode-properties`
    (`stringprep`, needed for SCRAM login in `postgres-protocol`). Both only require
    their notices to be shipped. This list is the `accepted` list of
    `THIRD_PARTY_LICENSES/about.toml`. Copyleft code (GPL/LGPL/AGPL) must not be included or linked —
    e.g. Zed's `rope` (D-015) and Midnight Commander's source (D-016) are excluded for
    this reason.
  - All third-party licence notices are shipped and shown under
    Help → Third-party licences (D-014): pgAdmin's and every Rust crate's, the crate
    list generated with `cargo-about`.
  - Licence compliance of dependencies is checked automatically in CI
    (e.g. `cargo-deny` with an allow-list of licences) — *deferred* with CI (D-051);
    until then `cargo about generate` (D-014) fails on a licence that is not accepted.
- **Current dependencies:** every crate in the program with its licence is listed in
  `THIRD_PARTY_LICENSES/rust-crates.txt` (generated, D-014).

### D-018 — Project structure: Cargo workspace (7 crates)
- **Status:** Accepted
- **Choice:** a Cargo workspace with seven crates. Package names use hyphens
  (`pgc-core`); in Rust code they are referenced with underscores (`pgc_core`).

| Crate | Contains | Depends on |
|-------|----------|------------|
| `pgtc` | Binary: command-line arguments (`clap`), startup, `--setup` / `--install-templates` | all |
| `pgc-ui` | ratatui application: layout, object tree, tabs, menus, dialogs, colour schemes, keymap | `pgc-editor`, `pgc-db`, `pgc-model`, `pgc-sql`, `pgc-core` |
| `pgc-editor` | SQL editor widget: ropey buffer, SQL lexer, editing keys (D-015) | ratatui, `pgc-core` |
| `pgc-db` | Connections (tokio-postgres), `.pgpass`, catalog queries, object definitions, reading the structure model from a database | `pgc-sql`, `pgc-model`, `pgc-core` |
| `pgc-sql` | Versioned template resolver, minijinja setup and filters, embedded SQL files (D-010), developer templates `.pgtemplate` (D-013) | `pgc-core` |
| `pgc-model` | Database structure model, `.pgdef` read/write, compare (diff), sync script generation (D-012, D-048) | `pgc-core` |
| `pgc-core` | Shared basics used by several crates (see below) | small utility crates only |

```
pgtc (binary)
  └─ pgc-ui ─┬─ pgc-editor ──────────────────┐
             ├─ pgc-db ──┬─ pgc-sql ──────────┤
             │           └─ pgc-model ────────┤
             └────────────────────────────────┴─ pgc-core
```

- **`pgc-core` contents:**
  - `ServerVersion` and the feature table (D-011).
  - Identifier / literal quoting (`quote_ident`, `quote_literal`) — single implementation
    used by `pgc-sql` filters and `pgc-model` DDL generation.
  - Per-OS paths (own code, D-039) for config, templates, themes, keymap; settings
    structures.
  - Common error types (`thiserror`) and logging setup (`tracing`).
- **`pgc-core` rule:** only small, stable types and functions used by **at least two**
  crates; **no heavy dependencies** (no tokio-postgres, ratatui, minijinja). It stays at
  the bottom of the dependency graph so it does not become a "junk drawer".
- **Rationale:** faster incremental builds (parallel crates, UI changes do not recompile
  the database layer); layering enforced by the compiler (no circular dependencies —
  the UI depends on the database layer, never the reverse); crates such as the editor,
  the model and the `.pgpass` parser can be tested independently.
- **Conventions:** shared dependency versions in `[workspace.dependencies]`; release
  builds use LTO so cross-crate code is optimised as one unit.
- **Known costs:** crate boundaries must be planned (moving code later is possible but
  tedious); cross-crate items must be `pub`; avoid splitting into more crates without a
  clear reason.

### D-019 — Query tab: layout, execution, cancellation, results and messages
- **Status:** Accepted
- **What is executed (`F5`):**
  - If text is **selected**, only the selection is executed.
  - If nothing is selected, the **whole script** is executed.
  - Same behaviour as pgAdmin ("Execute script") and SSMS.
- **Cancel:**
  - Action placed next to "Execute" (menu / context), shortcut **`Alt+Shift+C`**
    (same as pgAdmin). Configurable via keymap (D-016).
  - While a query runs, the status line shows that it is running and how to cancel it.
  - Sends PostgreSQL's real cancel request (`CancelToken`, D-006). If the server does
    not react within a few seconds, pgtc offers to close the tab's connection;
    because each query tab has its own connection (D-011), only that tab is affected.
- **Large result sets:**
  - **Streaming:** rows are displayed as soon as they arrive; the first rows appear
    immediately, even for slow queries.
  - **Batches:** **1,000 rows** per batch by default (same as pgAdmin's
    "Data result rows per page"), configurable in Settings.
  - When the user scrolls near the end of the loaded rows, the next batch is fetched
    automatically. A **"Fetch all"** action loads the rest. The status line shows e.g.
    "1,000 rows loaded – more available".
  - **Mechanism:** between batches pgtc stops reading from the connection and the
    server waits (backpressure). Works for any statement and script; no transaction
    or server-side cursor needed.
  - **Side effect:** while a result is paused, the query stays open on the server
    (snapshot, locks). It ends when all rows are fetched, the query is cancelled, the
    tab is closed or the next query is run. The status line makes this visible.
  - **Closing a paused result** (the cancel key on a paused result, the next
    execution, Commit / Rollback, an export that ends early) must not lose work:
    - The statement is **cancelled** only when nothing can be lost: no transaction was
      open when the run started **and** the paused result belongs to the first
      statement of the run. pgtc waits for the cancel request — until the server has
      closed the cancel connection, as libpq does (D-040) — before it sends the next
      request, so a late cancel cannot hit the next statement.
    - Otherwise (a transaction is open, auto commit is off, or the script has already
      completed a statement) the remaining rows are **read and dropped**: a cancel
      would abort the transaction and undo what was done before. The rest of the
      script then runs as usual. Closing a very large result this way takes as long
      as reading it; the status line shows *Closing the result…* and `Alt+Shift+C`
      cancels for real (which aborts the transaction, as any cancel does).
    - Closing the tab or its connection still ends the query with the connection.
  - **Memory / speed:** values are kept as text in a compact form; the result grid
    draws only the visible cells.
  - **Export:** every result set can be exported to a file — see D-021.
- **Layout (model: SQL Server Management Studio):**
  ```
  +------------------------------------------------------------+
  | SQL editor                                                 |
  |                                                            |
  +---------------------- (resizable split) -------------------+
  | [Results] [Messages]                                       |
  |  [1: customers 120 rows] [2: orders 1,000+] [3: ...]       |
  |  +------------------------------------------------------+  |
  |  | result grid of the selected result set (full height) |  |
  |  +------------------------------------------------------+  |
  +------------------------------------------------------------+
  ```
  - Editor at the top, **results pane** below, with a resizable split. The split is
    resized with the keys or by **dragging the results bar with the mouse**. The
    results bar is a row of labels (`Messages (n) │ 1: …  2: …`, D-066; the active one
    highlighted) between two single separator lines; the line above it is the drag
    handle (D-014).
  - Results pane: **Messages** first, then one tab per result set (D-066).
- **Multiple result sets:**
  - Each statement returning rows produces one result set.
  - Shown as **numbered tabs** after Messages (D-066):
    `[1: customers 120 rows] [2: orders 1,000+] [3: ...]` — one grid at a time, using the
    full height of the pane. The label shows the row count (`1,000+` while more rows are
    available, D-019 batches).
  - **After each execution the first result set is always the one shown (expanded).**
- **Messages tab** collects, in order of arrival:
  - server notices: `RAISE NOTICE` / `INFO` / `WARNING` (delivered immediately while
    the query runs — PostgreSQL equivalent of SSMS `PRINT`);
  - the command tag of each statement (`INSERT 0 5`, `UPDATE 3`, `CREATE TABLE`, ...) —
    equivalent of "(n rows affected)";
  - errors with DETAIL and HINT, and the line number derived from the error position;
    selecting an error jumps to that line in the editor;
  - total execution time at the end.
- **A run keeps its newest 10,000 messages.** A statement can raise notices without
  end, and nothing holds them back as rows are held (batches). When there are more,
  the oldest are dropped and the first line says how many (*… 123,456 earlier
  messages dropped*); errors and the total time are never dropped. The next run
  starts with an empty list, as before.
- **Positions of messages in the editor** (errors, and notices / warnings the same way;
  not NOTIFY, not `F4` catalog runs):
  - the position in the sent text (`position`) gives line and column;
  - without it, a `CONTEXT` line `PL/pgSQL function inline_code_block line N` (also
    *compilation of … near line N*) gives line N of the body of the `DO` statement
    that was running: the statement after the ones that have completed in this run
    (statements split with the editor's lexer); if that is not a `DO`, the only `DO` of
    the sent text; else no position. PL/pgSQL mode (D-020) is the same with pgtc's
    added lines left out;
  - for an error in a SQL statement inside PL/pgSQL, PostgreSQL's internal position
    and internal query give the column: the internal query is looked for in the body
    from line N on (when that context line is the first one, i.e. the statement is in
    this `DO`); not found, the jump goes to the first non-blank character of the line;
  - the message gets a psql-style line after its first line: `LINE n: <text of the
    line>` (n = editor line) and below it a `^` under the column (only `LINE n: …`
    when the column is not known); long lines are cut around the column with `...`.
    This line is part of the copied text;
  - `Enter` or a double click on the message jumps there; with a known column the
    token at the position is selected. Positions are taken when the message arrives:
    after editing they are only clamped to the end of the text (they may be off).
  - **Copy:** `Ctrl+C` / `Ctrl+Insert` copies the message under the cursor (all its
    lines); `Ctrl+A` selects all messages, then copy copies all of them; moving the
    cursor ends that selection.
  - **Context menu** (`F2` / right click) in Messages: *Jump to line*, *Copy message*,
    *Copy all messages* (`copy_all_messages`, no default key).
  - On error the Messages tab is activated automatically (the Results tab still shows
    result set 1 when switched back).
  - A run that ends **without any result set** (only command tags and notices:
    `INSERT`, DDL, `DO` with `RAISE NOTICE`, also `F4` commands) activates the
    Messages tab too. A `SELECT` with 0 rows is a result set: Results stays (the empty
    grid with its columns). A hidden results pane stays hidden; `Alt+M` switches.
- **Keys:** `Ctrl+R` shows / hides the results pane (context key, D-016).
- **Unsaved query text:** if `query.ask_save` is on (Settings, default **on**, D-043),
  closing a query tab whose text was changed since it was
  opened or last saved asks **"Save changes?"** with *Yes* / *No* / *Cancel*. *Yes* saves
  to the tab's file, or opens the Save dialog if the tab has none; the tab closes only
  after a successful save. This question comes before the open-transaction question.
  **Quitting** asks the same question for each query tab with unsaved text, one tab
  at a time (the tab is shown); *Cancel* stops quitting. Then come the open
  transactions.
- **Transactions — same as pgAdmin (simple):**
  - **Auto commit: ON** by default (Settings), toggle per query tab.
  - **Auto rollback on error: OFF** by default (Settings), toggle per query tab.
  - **Commit** and **Rollback** actions in the query tab (menu / context).
  - The executed text (selection or whole script) is sent to the server as **one
    request**, as pgAdmin does. PostgreSQL then runs a multi-statement script as one
    implicit transaction (an error rolls back the whole script; commands such as
    `VACUUM` or `CREATE DATABASE` must be run on their own).
  - **Transaction status** of the tab's connection is tracked and shown (status line and
    tab label), including the aborted state after an error.
  - Closing a tab or quitting with an open transaction asks
    **Commit / Rollback / Cancel**.

### D-020 — Query editor modes: SQL and PL/pgSQL
- **Status:** Accepted
- **Modes** (per query tab, shown in the tab label and status line):
  1. **SQL** — **default**. Executed as described in D-019.
  2. **PL/pgSQL** — procedural code with variables, `IF`, loops, etc. (PostgreSQL's
     counterpart of T-SQL; T-SQL syntax itself is not supported).
- **Switching:** *Query → PL/pgSQL mode* or `Ctrl+P` (`toggle_plpgsql` in `[editor]`
  and `[results]`) — for the active query tab only.
- **PL/pgSQL mode execution:**
  - The editor text is wrapped in an anonymous **`DO` block** and executed:
    `DO $pgc$ <editor text> $pgc$;` — if the text has no `BEGIN ... END`, it is added.
  - No `CREATE` permission is needed; nothing is created or has to be dropped.
  - `RAISE NOTICE` / `INFO` / `WARNING` output appears in the **Messages tab** (D-019),
    like `PRINT` in SSMS. Errors and notices jump to the editor line (and column) as
    in SQL mode (D-019); a position on a line pgtc added has no jump.
  - Limitation: a `DO` block cannot return result rows.
- **Multi-statement execution:** unchanged — same as pgAdmin (D-019): the text is sent as
  one request.
- **Possible later third mode:** procedural code that **returns result sets**, via a
  temporary function in `pg_temp` (needs only the default TEMP privilege) returning
  cursors, displayed in the numbered result sub-tabs (D-019).

### D-021 — Result export: CSV, XML, JSON
- **Status:** Accepted
- **Every result table** (each result set sub-tab, D-019) is exportable in three formats:
  **CSV**, **XML**, **JSON**. Available from the menu / context menu of the result grid.
- **Complete result:** the export contains the whole result, not only the rows loaded
  into the grid. Rows already loaded are written first; the remaining rows are read
  directly from the paused result stream (D-019) and written straight to the file
  without loading them into the grid. The query is **not re-executed**.
- **Streaming:** rows are written to the file as they arrive, so very large results do
  not need to fit in memory.
- **Formats** (UTF-8):
  - **CSV** — RFC 4180, header row with column names, quoting where needed;
    `NULL` written as an empty field.
    - **Separator configurable:** `,` (default), `;` (common in European Excel
      settings), `Tab`. Quoting follows the chosen separator.
    - **Optional UTF-8 BOM** at the start of the file, so Excel displays non-ASCII
      letters (č, ć, š, ž, ...) correctly.
    - Both options are offered in the export dialog and remembered in the settings.
  - **JSON** — array of objects, one object per row, keyed by column name; `NULL` as
    JSON `null`. Values are **typed** (D-042).
  - **XML** — layout in D-042: column names once in a `<columns>` header as escaped
    `name` attributes (column names are not always valid XML element names), one
    `<row>` per row with `<value>` children in column order; `NULL` marked with
    `null="true"` (same approach as pgAdmin).
    - XML 1.0 forbids most control characters (0x00–0x08, 0x0B, 0x0C, 0x0E–0x1F) even
      when escaped. A value containing such characters is written **base64-encoded**
      with the attribute `encoding="base64"` — the file stays valid and no data is lost.
  - Duplicate column names in a result (e.g. `SELECT 1 AS a, 2 AS a`) are made unique
    for JSON keys (e.g. `a`, `a_2`).
- **Escaping:** all values are written through the crates' APIs, never assembled by
  hand, so escaping is automatic:
  - `csv` quotes fields containing the separator, quotes or line breaks and doubles
    embedded quotes;
  - `serde_json` escapes `"`, `\` and control characters;
  - `quick-xml` escapes `<`, `>`, `&` (and `"`, `'` in attributes).
- **Crates:** `csv`, `serde_json`, `quick-xml` (all permissive, D-017).
- **Note:** over SSH the file is written on the machine running pgtc (the
  server), not on the user's local machine.

### D-022 — Distribution: source and release binaries
- **Status:** Accepted (updated 2026-11-20)
- pgtc is distributed as **source code** and as **prebuilt binaries** attached to
  GitHub Releases. No packages (`.deb`, `.rpm`, Homebrew, winget, ...) and no
  installers for now.
- **Release:** pushing a tag `v<version>` runs `.github/workflows/release.yml`, which
  builds every target, packs each binary with `LICENSE`, `README.md` and
  `THIRD_PARTY_LICENSES/`, and publishes the archives with a `SHA256SUMS` file as a
  GitHub Release. The tag must match the workspace version; a tag with a suffix
  (`v0.1.0-rc1`) becomes a pre-release. Nothing is published on an ordinary push.

  | Platform | Target | Archive |
  |----------|--------|---------|
  | Windows x64 | `x86_64-pc-windows-msvc` | `pgtc-<tag>-windows-x64.zip` |
  | Linux x64 | `x86_64-unknown-linux-musl` | `pgtc-<tag>-linux-x64.tar.gz` |
  | Linux ARM64 | `aarch64-unknown-linux-musl` | `pgtc-<tag>-linux-arm64.tar.gz` |
  | macOS Apple Silicon | `aarch64-apple-darwin` | `pgtc-<tag>-macos-arm64.tar.gz` |
  | macOS Intel | `x86_64-apple-darwin` | `pgtc-<tag>-macos-x64.tar.gz` |

- **Linux binaries are static (musl):** they do not depend on the distribution's
  glibc, so one file runs on any server.
- **The binaries are not signed** (no code-signing certificates): Windows SmartScreen
  warns on the first run; macOS needs the quarantine flag removed
  (`xattr -d com.apple.quarantine pgtc`).
- Building from source stays as before: `cargo build --release` or
  `cargo install --path crates/pgtc`.
- **Consequences:**
  - The templates that come with pgtc are embedded in the binary and installed into
    the user's templates folder with `--setup` / `--install-templates` (D-013).
  - CI (`.github/workflows/rust.yml`) builds and tests on Linux, Windows and macOS
    (D-003) at every push to `main`.

### D-023 — Clipboard: arboard + OSC 52, internal buffer
- **Status:** Accepted
- **Goal:** clipboard that works in as many situations as possible — locally on
  Windows / macOS / Linux (X11, Wayland) and over SSH.
- **Crates:**
  - `arboard` — system clipboard locally (Windows, macOS, Linux X11 and Wayland).
  - **OSC 52** via crossterm's `CopyToClipboard` (crossterm already used, D-004) — the
    terminal escape sequence that puts text into the clipboard of the machine where
    the **terminal** runs; works over SSH in terminals that support it (Windows
    Terminal, iTerm2, kitty, WezTerm, Alacritty, ...).
- **Copy:**
  - Text always goes into an **internal buffer** (copy/paste inside pgtc always
    works).
  - If the system clipboard is available (`arboard`), it is set there too; one
    `arboard` handle is kept alive for the whole session (required on X11/Wayland).
  - If an SSH session is detected (`SSH_CONNECTION` / `SSH_TTY`) or `arboard` is not
    available, text is also sent via **OSC 52**.
  - OSC 52 and system clipboard can each be switched on/off in Settings.
- **Paste:**
  - System clipboard (`arboard`) first; if unavailable or empty, the internal buffer.
  - **Terminal paste** (the terminal's own paste, e.g. `Ctrl+Shift+V` / right click) is
    always accepted via bracketed paste (crossterm `Event::Paste`) — this is how paste
    works over SSH, since reading the clipboard through OSC 52 is rarely supported.

### D-024 — Testing: deferred
- **Status:** Deferred — to be decided later.
- Discussed proposal (not yet accepted), kept here as a starting point:
  unit tests (`cargo test`), property tests (`proptest`), snapshot tests (`insta` +
  ratatui `TestBackend`), database integration tests against PostgreSQL 11–18 in Docker
  (skipped when no test database is configured), benchmarks (`criterion`) for the editor
  and lexer; CI checks `cargo fmt`, `cargo clippy`, `cargo-deny`.

### D-025 — Source code hosting
- **Status:** Accepted (for now)
- The source is published on **GitHub** (`github.com/pokrad/pgtc`); CI and releases
  run on **GitHub Actions** (D-022).
- Commits and pushes are made only on the owner's request.

### D-027 — Rust toolchain and edition
- **Status:** Accepted
- The toolchain is pinned in `rust-toolchain.toml` to **Rust 1.98.1** (with `rustfmt`
  and `clippy`), so the build does not depend on the developer's global default.
- **Edition 2024**, workspace resolver 3; `rust-version = "1.86"` (minimum required by
  ratatui 0.30, D-004) declared in the workspace.
- Upgrading the pinned toolchain is a deliberate change (edit the file, note it here).

### D-028 — User directories and file locations
- **Status:** Accepted
- **Flat layout** — one `pgtc` folder under the OS base directories (computed in
  `pgc-core`, D-039), no extra `config\` / `data\` sub-folders:

  | Platform | Config dir | Data dir |
  |----------|------------|----------|
  | Linux    | `~/.config/pgtc` | `~/.local/share/pgtc` |
  | macOS    | `~/Library/Application Support/pgtc` | same |
  | Windows  | `%APPDATA%\pgtc` | same |

- **Files:**
  - Config dir: `settings.toml` (settings), `keymap.toml` (key overrides, D-016).
  - Data dir: `developer_templates/` (D-013), `themes/` (D-014), `logs/` (D-029),
    `window.toml` (Windows window position, D-069).
- All paths are computed only in `pgc-core` (CLAUDE.md).

### D-029 — Log file
- **Status:** Accepted
- Log files in `<data dir>/logs/` (D-028), **rolled daily**:
  `pgtc.YYYY-MM-DD.log`; the **last 7** files are kept, older ones deleted.
- Default level **`info`**; overridable with the environment variable
  **`PGTC_LOG`** (`tracing-subscriber` filter syntax, e.g. `debug` or
  `pgc_db=trace`).
- Crates: `tracing`, `tracing-appender`, `tracing-subscriber` (MIT, D-017).
- Never logs to stdout/stderr (TUI, D-007).

### D-030 — Names
- **Status:** Accepted
- Executable, binary crate, user/system folders and environment variable use the short
  name **`pgtc`** (`crates/pgtc`, `~/.config/pgtc`, `PGTC_LOG`, `pgtc.YYYY-MM-DD.log`).
- Long application name (shown in `--help`, About): **Postgres terminal commander**.
- Internal library crates keep the `pgc-` prefix (D-018).

### D-031 — Command-line arguments: psql-compatible connection options
- **Status:** Accepted
- Connection arguments use the **same syntax as `psql`**:
  `pgtc [OPTION]... [DBNAME [USERNAME]]`

  | Option | Meaning |
  |--------|---------|
  | `-h`, `--host=HOSTNAME` | server host or socket directory |
  | `-p`, `--port=PORT` | server port |
  | `-U`, `--username=USERNAME` | user name |
  | `-d`, `--dbname=DBNAME` | database name |
  | `-w`, `--no-password` | never prompt for a password |
  | `-W`, `--password` | always prompt for a password |
  | `-?`, `--help` | help (as in psql; `-h` is the host) |
  | `-V`, `--version` | version |

- Positional `DBNAME` and `USERNAME` are used when the options are not given (as psql).
- Plus pgtc's own actions: `--setup` (all installation steps, D-047),
  `--install-templates` (D-013).
- **Defaults from environment variables (as libpq / psql):** `PGHOST`, `PGPORT`,
  `PGUSER`, `PGDATABASE`, `PGSSLMODE`, `PGSSLROOTCERT`, `PGPASSWORD`; `PGPASSFILE` for
  `.pgpass` (D-008). Built-in defaults: host `localhost`, port `5432`, user = OS user,
  database = user, SSL mode `prefer`.
- **Connection URIs:** `DBNAME` (positional or `-d`) may be
  `postgresql://[user[:password]@][host][:port][/dbname][?sslmode=...&sslrootcert=...]`
  (also `postgres://`). Precedence: URI > options > environment > defaults.
- **Startup connection:** when connection arguments are given, the connection is
  **saved automatically** (unless an identical one — same host, port, database, user,
  SSL mode — already exists) and connected at once. A password from the URI or
  `PGPASSWORD` is used for the session only (not written anywhere).

### D-033 — TLS (SSL modes)
- **Status:** Accepted
- libpq SSL modes: `disable`, `prefer` (**default**), `require`, `verify-ca`,
  `verify-full`; stored per saved connection.
  - `require` encrypts but does not check the certificate (libpq semantics) —
    unless the connection has a root certificate file: then it checks the chain
    against it, as `verify-ca` (libpq does the same when a root CA file is there);
  - `verify-ca` checks the chain; `verify-full` also the host name.
- Trust: the **OS certificate store** (`rustls-native-certs`), or only the file given as
  the connection's root certificate (`sslrootcert`), as libpq.
- Implemented with `rustls` (crypto provider `ring`, avoids a CMake/NASM build on
  Windows) via `tokio-postgres-rustls`. Client certificates: later.
- libpq's `allow` is not a mode of pgtc: in `PGSSLMODE` or a URI it is read as
  `prefer` (encrypted whenever the server offers it), with a line in the log — not
  refused.

### D-034 — Supported server versions
- **Status:** Accepted (refines D-010, D-011)
- Servers **older than PostgreSQL 11 are refused** with a message after connecting.
- Newest verified version: **18**. Newer servers connect with the non-blocking
  "PostgreSQL N – not yet verified with pgtc" warning. The number is one constant in
  `pgc-core`, raised when a release has been verified.

### D-035 — Managing saved connections; passwords; connect timeout
- **Status:** Accepted (refines D-008, D-011, D-014)
- Saved connections live in `settings.toml` (`[[servers]]`): name, host, port,
  maintenance database, user name, SSL mode, root certificate file (D-011, D-033).
- **Two pgtc with one `settings.toml`:** each writes the whole file when it saves.
  Before it does, it reads the file: a connection that is there now and was not when
  this pgtc last read or wrote it — another pgtc has saved it — is taken over, into
  the file and into this one's tree. A connection deleted here stays deleted; of a
  connection edited in both, and of every other setting, the last save counts.
  In the New / Edit connection dialog the SSL mode is a combo box (drop-down).
- **Context menu (`F2` / right click) on a server:** Connect, Disconnect, Refresh,
  Edit connection…, Delete connection (with confirmation) (D-049). `F8` (Drop) on a server
  also deletes it (with confirmation). File → Edit connection… / Delete connection… /
  Connect / Disconnect act on the server of the selected tree row (also a database
  or an object below it).
- **OK in Edit connection on a connected server:** a change of only the name or
  *AI not allowed* (D-073) applies at once (tree, tab labels; `F8` checks the flag
  each time). A change of anything that makes the connection (host, port,
  maintenance database, user, a typed password, SSL mode, root certificate file):
  the settings are saved, then the server is **disconnected and connected again**
  with them — the Disconnect path with its questions about unsaved text and open
  transactions; every tab of the server closes (query, dashboard, profiler,
  statistics tabs). *Cancel* in a question keeps the old connection open (the
  edited settings stay saved). After the new connection the tree opens down to the
  object that was selected, when it is still there. No extra "Reconnect now?"
  question.
- **Passwords (D-008):** the New / Edit connection dialog has **Password** and
  **Save password**; if connecting needs a password that is not known (dialog, URI,
  `PGPASSWORD`, `.pgpass`), a **login dialog** asks for it, also with **Save password**.
  On a wrong password the login dialog is shown again with the error. Saved entries use
  the maintenance database; the password is kept in memory for the session and reused
  for that server's per-database connections.
- **Connect timeout:** **10 s** by default, `connect_timeout_secs` in `settings.toml`,
  editable in the Settings dialog.

### D-032 — Key details: Tab, right-pane tabs, Esc + digit, mouse
- **Status:** Accepted (refines D-016)
- **`Tab` is used only by the editor and dialogs:**
  - dialogs, menus and the developer template form: `Tab` / `Shift+Tab` move between
    fields (mc);
  - SQL editor: `Tab` / `Shift+Tab` indent / unindent (D-015, D-038);
  - in the object tree and the results `Tab` does nothing.
- **Switching panels:** `Ctrl+Tab` switches the focus between the object tree and the
  right frame only (in the right frame: the part last used there; the parts are reached
  with `Alt+Up` / `Alt+Down`, D-060), from every panel. `F6` does the same, because many
  terminals never pass `Ctrl+Tab` on (the classic Windows console and SSH send a plain
  `Tab`, Windows Terminal uses it for its own tabs).
- **Right-pane tab keys** (`[global]`, configurable): next tab `Alt+Right`, previous
  tab `Alt+Left`, close tab `Ctrl+W`. The default tab cannot be closed. In the results
  and the dashboard list `Alt+Left` / `Alt+Right` switch the tabs nearest to the focus
  instead (result sets and Messages, the dashboard's lists, D-060).
- **`Esc` + digit (mc style):** `Esc` opens a **1-second** window; a digit pressed in it
  becomes `F1`..`F10` (`0` = `F10`). If nothing follows, `Esc` acts as `Esc` after the
  timeout; if another key follows, `Esc` is processed first, then that key.
- **Mouse (basic, from Phase 1):** left click on menu titles and items, right-pane tabs,
  dialog buttons / checkboxes / lists / inputs and panes (focus).
  Right click on the tree = context menu (`F2`). Mouse capture is on; terminals still
  allow text selection with `Shift`+drag.

### D-036 — Object tree contents and behaviour
- **Status:** Accepted (refines D-009, D-016)
- **Object types** (community PostgreSQL only; no EDB-only types):
  - Server: Databases, Login/Group Roles, Tablespaces.
  - Database (alphabetical, as in pgAdmin): Casts, Catalogs, Event Triggers,
    Extensions, Foreign Data Wrappers, Languages, Publications, Schemas, Subscriptions.
  - **Catalogs** (pgAdmin rules): *PostgreSQL Catalog (pg_catalog)* and *ANSI
    (information_schema)*, **always shown** whatever the system objects setting is,
    and never listed under Schemas. Each catalog has the same groups as a schema and
    the same object view and context menu. pgAdmin's *pgAgent* catalog is not used
    (`pgagent` stays an ordinary schema).
  - Schema: Tables, Views, Materialized Views, Functions, Procedures, Trigger Functions,
    Sequences, Types, Domains, Aggregates, Collations, Operators, FTS Configurations,
    FTS Dictionaries, FTS Parsers, FTS Templates, Foreign Tables.
  - Table: Columns, Constraints, Indexes, Triggers, Rules, Policies, Partitions
    (partitioned tables only; partitions have the same children as tables).
  - View: Columns, Rules, Triggers. Materialized view: Columns, Indexes. Foreign table:
    Columns.
- **System objects** (Settings → *Show system objects in the tree*; no default key,
  D-044): pgAdmin rules — `pg_toast` / `pg_temp` schemas (the catalogs have their own
  group, see above), template databases, `pg_*` roles and objects that
  belong to extensions are **hidden by default**; the toggle applies to all trees and is
  saved in `settings.toml`.
- **Quick search** (`Alt+S` / `Ctrl+S`), mc style: typed letters move the cursor to the
  next visible row whose name starts with them (case-insensitive); the same key again
  finds the next match; `Esc`, arrows or `Enter` end it; the search text is shown in the
  status line.
- **Refresh** (`Ctrl+R`): reloads the selected node's subtree, keeping the expanded state
  of objects that still exist. Group nodes show counts once loaded, e.g. `Tables (12)`.
- Tree queries are versioned templates (D-010) adapted from pgAdmin's `nodes.sql`; object
  OIDs are passed as bind parameters.

### D-037 — Object view (SQL definitions)
- **Status:** Accepted (refines D-009, D-010)
- **Content — like pgAdmin's SQL tab:** header comment (`-- Table: public.x`), the
  commented `DROP`, the `CREATE` statement(s), `OWNER`, `COMMENT ON` and `GRANT`
  statements. Tables (and partitions) also include their indexes, triggers, rules and
  policies; views their rules and triggers; materialized views their indexes.
- Definition queries are versioned templates `sql/<object>/<version>/definition.sql`
  returning `kind`, `name`, `drop`, `body`; the parts come from the `pg_get_*`
  functions where PostgreSQL has them (D-010). Identifiers inside these queries are
  quoted by the server (`quote_ident`), because they come from the catalog.
- **Rows that are not objects** show info text as SQL comments: a server shows name,
  host:port, maintenance database, user, SSL mode, version and state; a group lists the
  objects in it.
- **Server configuration:** below the version, a connected server also lists **all**
  configuration settings it shows the user (`pg_settings`, query
  `sql/server/<version>/settings.sql`), sorted by name: name, value as `SHOW` prints it
  (`current_setting`), source and — where the server reports it — the file and line it
  was set in; settings waiting for a restart are marked `(restart needed)`. Read on the
  server's maintenance connection the first time the server row is selected, then kept
  until the server is disconnected; `Ctrl+R` on the server row reads them again.
  "loading…" is shown meanwhile, an error as a comment line.
- **Keys:** the object view is read-only text and uses the `[editor]` keymap context
  (scrolling keys). Keys that edit do nothing there; to edit the text, copy it into a
  new query tab (D-049).
- **Default tab follows the tree:** the definition is requested when the cursor has
  rested for **200 ms**; older answers are dropped; "loading…" is shown meanwhile.
- **Context menu (`F2`) on tree rows:** depends on the row kind, see D-049.

### D-038 — SQL editor details
- **Status:** Accepted (refines D-015, D-016, D-032)
- **Leaving the editor:** `F6` and `Ctrl+Tab` (where the terminal delivers it) switch
  focus back to the object tree; `Tab` indents.
- **Indentation:** real tab characters; display width configurable
  (`editor.tab_width` in `settings.toml`, default 4). With a selection (also over
  several lines) `Tab` / `Shift+Tab` indent / unindent **all selected lines**; without
  a selection `Tab` inserts a tab and `Shift+Tab` unindents the current line (one tab
  or up to tab-width leading spaces).
- **Line numbers:** gutter on the left, on by default (`editor.line_numbers`).
- **Find / replace:** mc-style dialog (`Ctrl+F`): Find, Replace with, Case sensitive,
  Whole words, Regular expression; buttons Find / Replace / Replace all / Cancel.
  Replace asks per match (mc): Replace / All / Skip / Cancel. `F3` / `Shift+F3` find
  the next / previous match with the last options. Matches do not span lines.
- **Object view** (default / object tabs, D-037) uses the same widget **read-only**:
  highlighting, line numbers, cursor, selection, copy and find work; edits are ignored.
- **Keys** (`[editor]`, configurable): arrows, `Ctrl+Left/Right` word, `Home` (first
  non-blank, then column 1) / `End`, `PgUp` / `PgDn`, `Ctrl+Home` / `Ctrl+End`; `Shift`
  + any of these selects; `Ctrl+A` select all; `Ctrl+C` / `Ctrl+Insert` copy, `Ctrl+X` /
  `Shift+Delete` cut, `Ctrl+V` / `Shift+Insert` paste; `Ctrl+Z` undo, `Ctrl+Shift+Z` /
  `Alt+Shift+Z` redo; `Ctrl+Y` delete the line (D-065); `Ctrl+Backspace` /
  `Ctrl+Delete` delete word. Mouse: click places the cursor, drag selects, wheel
  scrolls.
- **Syntax colours:** `[editor]` roles in the colour schemes (text, keyword, string,
  number, comment, quoted identifier, operator, selection, line number); mc-like
  defaults in all four built-in schemes.
- **Lexer cache:** lexer state stored every 512 lines; visible lines are lexed from the
  nearest checkpoint; a background scan fills the cache after a text is loaded; an edit
  drops the checkpoints after the edited line, which are rebuilt on demand / in the
  background.

### D-039 — No `directories` crate: own per-OS path code
- **Status:** Accepted (changes D-007, D-028)
- `directories` pulled in `option-ext` (MPL-2.0), which is not on the D-017 allow-list.
  The few rules are implemented in `pgc-core` instead, from environment variables:
  - Windows: `APPDATA`, else `USERPROFILE\AppData\Roaming` (config = data);
  - Linux / other Unix: `XDG_CONFIG_HOME` / `XDG_DATA_HOME` when set to an absolute
    path (as the XDG spec says), else `~/.config` / `~/.local/share` (`HOME`);
  - macOS: `~/Library/Application Support` (config = data);
  - `.pgpass` (D-008): `PGPASSFILE`, else `%APPDATA%\postgresql\pgpass.conf` /
    `~/.pgpass` — the same rules as libpq.
- Every compiled dependency (all target platforms) is checked to be permissively
  licensed (D-017).

### D-040 — Patched tokio-postgres for the query tool
- **Status:** Accepted (refines D-006)
- tokio-postgres 0.7.18's simple-query stream drops the **command tag text**, the
  **transaction status** (ReadyForQuery) and **column type OIDs** — all needed by D-019 —
  and the **table OID and column number** of each result column (D-076).
- A copy of tokio-postgres 0.7.18 (MIT / Apache-2.0) lives in `vendor/tokio-postgres`
  and is used through `[patch.crates-io]`; the change is small and marked `pgtc patch`:
  - the codec records the status byte of every ReadyForQuery;
    `Client::transaction_status()` returns Idle / InTransaction / Failed (also after an
    error, when the result stream was dropped);
  - `SimpleQueryStream::command_tag()` returns the tag of the last CommandComplete;
  - `SimpleColumn::type_oid()` returns the column's type OID;
  - a cancel request waits until the server has closed the cancel connection (as
    libpq's `PQcancel`): the request is then processed, so a cancel that pgtc awaits
    cannot hit a later statement (D-019).
- `vendor/` is excluded from the workspace (no fmt / clippy on it). If upstream adds
  these, the patch is dropped; an upstream pull request is possible later.

### D-041 — Query tab details
- **Status:** Accepted (refines D-011, D-014, D-016, D-019, D-020)
- **Menu bar:** File · View · **Query** · Tools · Settings · Help. Query: Execute,
  Cancel, Fetch all, Commit, Rollback, Auto commit [x], Auto rollback [x], PL/pgSQL
  mode [x], Show / hide results, Results / Messages, Next / Previous result set
  (D-053). Items are disabled when no query tab is active.
- **Binding:** New query and Open SQL file use the database of the selected tree node
  (the database itself or an object below it); they are not available elsewhere
  (D-049). The tab's own connection (D-011) is opened when the tab is created; the tab
  label shows the database (`Query 1 – mydb`). A tab that lost its connection is
  unbound and F5 asks to select a database in the tree.
- **Focus:** `F6` / `Ctrl+Tab` switch object tree ↔ right frame (D-032); editor ↔
  results with `Alt+Up` / `Alt+Down` (D-060).
- **Keys** (configurable, also in the Query menu): Results / Messages `Alt+M`; next /
  previous result set `Ctrl+PgDn` / `Ctrl+PgUp` (also `Alt+PgDn` / `Alt+PgUp`, D-053); Fetch all `Alt+End`; results pane
  smaller / larger `Alt+Shift+Up` / `Alt+Shift+Down`; PL/pgSQL mode `Ctrl+P` (D-020).
  Commit, Rollback and the auto toggles: menu only (no default key).
- **Result grid (pgAdmin-like):** NULL as dimmed `[null]`; line breaks and tabs in
  values shown as `↵` / `→` (copied unchanged); column width = widest of header and
  loaded values, capped at 40 (longer values cut with `…`); numbers right-aligned;
  row-number column; cell cursor with arrows; `Ctrl+C` copies the cell, `Ctrl+A` then
  `Ctrl+C` copies the result set tab-separated with a header row.
- **File → Open / Save SQL file:** mc-style dialog with a path input and a directory
  listing (directories first, `*.sql` highlighted); Enter opens a directory or picks a
  file; Save asks before overwriting; files are UTF-8. Save / Save as: D-064.
  Paths, drives and places: D-070.
- **Cancel:** if the server has not reacted after `query.cancel_wait_secs` seconds
  (settings, default **5**), pgtc asks whether to close the tab's connection.

### D-042 — Result export details
- **Status:** Accepted (refines D-021)
- **Where:** Query → *Export result…* and the context menu of the results pane
  (`F2` / right click on the grid). No default key; bindable in `keymap.toml`. Exports
  the result set shown in the grid.
- **Dialog:** the mc-style file dialog of File → Save (folder, file name, listing)
  plus *Format* combo (CSV / JSON / XML), *Separator* combo and *UTF-8 BOM* checkbox
  (both only for CSV). Default name `result_N.<ext>`; the extension follows the
  format. Format, separator and BOM are remembered in the settings. Asks before
  overwriting.
- **JSON values:** numbers (`int2`, `int4`, `int8`, `oid`, `float4`, `float8`,
  `numeric`) as JSON numbers written exactly as PostgreSQL sent them (no float
  conversion; `NaN` / `Infinity` as strings), `bool` as `true` / `false`, `json` /
  `jsonb` embedded as JSON, everything else as strings.
- **XML layout:**
  ```xml
  <?xml version="1.0" encoding="UTF-8"?>
  <result>
    <columns><column name="id"/><column name="name"/></columns>
    <row><value>1</value><value>Čaša</value></row>
    <row><value>2</value><value null="true"/></row>
  </result>
  ```
  A value or column name with characters XML 1.0 forbids gets `encoding="base64"`.
- **Progress / cancel:** the status line shows the rows written; `Alt+Shift+C`
  cancels the export. On cancel or error the incomplete file is **deleted** and a
  message says why. If rows were already taken from the paused stream, the result is
  closed too (those rows are gone from the stream) — cancelled, or its remaining rows
  read and dropped, as D-019 says for closing a paused result.
- **Grid afterwards:** the grid keeps the rows it had loaded; the sub-tab label and the
  status line show e.g. `1,000 of 1,234,567 rows (rest exported)`. The query has then
  finished, so its snapshot / locks are released.
- **Line endings:** CSV uses CRLF (RFC 4180); JSON and XML use LF.

### D-043 — Per-tab status bar; disconnect closes the server's tabs
- **Status:** Accepted (refines D-009, D-011, D-019, D-041)
- **Per-tab status bar:** each tab has its own status row, the **last row inside the
  tab's frame**, below a separator line (below the results pane of a query tab;
  D-014): the connection and transaction part on the left, progress and `Ln, Col` on
  the right, in one full-width bar in the status colour (D-064). Each query tab has its own connection (D-011), so the user
  sees at a glance where every tab is connected.
  - Query tab: `server · user@database`, or the connection state (*connecting…*,
    *not connected*, *no database — select one in the tree*); *Executing…* /
    *n rows loaded – more available* / *Exporting…*; after a run, until the next one,
    *Execution finished in …* / *Execution failed after …* (errors and cancel count
    as failed); transaction state; *PL/pgSQL*;
    `Ln, Col`.
  - Object tabs (default tab, "Show in new tab"): at the same place as a query tab's
    connection, where the object comes from followed by *read only*
    (`server · user@database · read only`; server-level rows without the database),
    and `Ln, Col`. The default tab follows the tree selection. No tab has a title in
    its top frame line (the tab strip names the tab, D-014).
- **Close mark:** every tab except the default tab shows a `×` at the right of its
  name; clicking it closes the tab exactly like `Ctrl+W` (same questions). It is a
  plain character.
- **Window status line:** only messages (e.g. *Saved …*, *Disconnected*, hints, the
  `Esc` digit prompt). It no longer shows tab state. After a run of the active tab it
  replaces *Executing…* with *Execution finished in …* / *Execution failed after … —
  see Messages*.
- **Disconnect server** closes everything of that server: all query tabs bound to it
  and all object tabs showing its objects; the default tab is cleared. Afterwards no
  connection to that server stays open.
  - Before closing, the same questions as for quitting: *Save changes?* for each
    unsaved query tab of the server (if `query.ask_save` is on), then the
    open-transaction question (*Commit all* / *Rollback all* / *Cancel*). *Cancel*
    at any point stops the disconnect and nothing is closed.
- **Delete connection** on a server does the same after its own confirmation: the
  same questions, then the server's tabs and connections close and the server leaves
  the tree and the settings. *Cancel* at any point keeps the server and its tabs.
- **Setting `query.ask_save`** (Settings dialog checkbox, default **on**): whether
  pgtc asks to save unsaved query text when a query tab is closed — by `Ctrl+W`, by
  quitting or by disconnecting its server. Off: unsaved text is discarded without a
  question.

### D-044 — Grid lines, New query key, system objects in Settings
- **Status:** Accepted (refines D-016, D-036, D-041)
- **Result grid:** a vertical line `│` (border colour) separates the row-number
  column and every column, in the header and in the rows.
- **New query:** `Ctrl+N` (global context).
- **Show system objects** moved from the View menu into the **Settings dialog**
  (checkbox); the `Alt+.` key is removed (the command stays bindable in
  `keymap.toml`).

### D-045 — Resizable tree pane
- **Status:** Accepted (refines D-009)
- The border between the object tree and the tab area is dragged with the mouse to
  change the tree's width. Default: a third of the window; each pane keeps at least
  20 / 30 columns. The width is remembered in `settings.toml` (`ui.tree_width`).

### D-046 — Developer templates: picker, context, result
- **Status:** Accepted (refines D-013)
- **Only from a query tab:** *Generate SQL from developer template* (Tools menu, `F7` in the
  editor) works on the active query tab. The tab must have an **active connection**;
  otherwise an error is shown and nothing is generated.
- **Picker:** a tree built from the **folder structure** of the template directories,
  read inside the version folders (`default/Functions/function.pgtemplate` →
  *Functions › Function*) of the templates folder (version fallback as in D-013).
  The folder is the category, so the
  header key `category` is not needed; the label is the header `name` (else the file
  name). A **search box** at the top filters the tree by name and description; the
  selected template's description is shown below the tree.
- **Parameters** are fixed by the template and all shown in the dialog (no adding or
  removing of parameters). Widgets per type as in D-013:
  - `list`: the rows of the value are shown as a list with *Add*, *Edit*, *Delete*,
    *Up*, *Down*; *Add* / *Edit* open a small dialog with the row's `fields`.
  - `sql`: a multi-line SQL editor box in its own single frame, the parameter name
    as the frame's title; 5 rows, or the free rows of the form with `fill` (D-013).
    Autocomplete works in it as in a query tab (D-052).
  - `identifier`: validated as a PostgreSQL name.
- **Live choice lists** (`source`, `query`) are read through the **query tab's own
  connection**, so they list the objects of the tab's database. Sources: see D-050.
  Objects are schema-qualified; a value of such a choice has `schema` and `name`, and
  `{{ value|ident }}` gives the quoted qualified name (`"sales"."orders"`).
- **Defaults from the object browser:** if the object selected in the tree belongs to
  the **same server and database** as the tab, it pre-fills choice parameters of the
  matching source (a selected table → `tables`; its schema → `schemas`). Otherwise
  it is treated as if nothing were selected and the template's own `default` is used.
  The user can always pick another value in the combo.
- **Preview and result:** the dialog shows the generated SQL in a read-only box that
  updates as the fields change. Errors (missing required value, invalid identifier,
  template error) are shown in the preview. *OK* inserts the SQL **at the cursor** of
  the tab's editor (replacing a selection); it is not executed.
- **Window:** drawn like every dialog (margin of dialog colour, single frame, shadow),
  as large as the screen between the menu bar and the status line. Form on the left,
  preview on the right, divided by a vertical line joined to the frame (`┬ … ┴`); the
  window title is centred over the form, the preview has its title row (*Preview*)
  under its own line (`├───┤`). On narrow screens the preview is below the form,
  divided by a horizontal line with the title (`├─ Preview ──┤`). A line across the
  window (`├───┤`) separates the help of the focused field and the *OK* / *Cancel*
  row.

### D-047 — `--setup`; no font installation
- **Status:** Accepted
- **`pgtc --setup`** runs every installation step, one after another. Today that is
  only install templates (D-013); later steps are added to the same list.
  - One line per step says what was done or why it failed; a failed step does not stop
    the next one; the exit code is non-zero if any step failed.
  - The single-step switch `--install-templates` stays.
  - Installing templates into an existing templates folder asks first (D-013); *No*
    skips only that step.
  - Menu entry (rule "every command-line action has a menu entry"): **Settings → Run
    setup**; the result of each step is shown in a message.
- **Fonts are not bundled or installed** (pgtc has no icons, D-005 withdrawn): a terminal app cannot choose
  the terminal's font, so installing fonts would still leave per-terminal, per-platform
  steps to the user. `--install-font` and Settings → Install fonts are removed.

### D-048 — Definition export and load: details
- **Status:** Accepted (refines D-012)
- **Both commands need a database selected in the tree** (menu items disabled
  otherwise); that database is the source (export) or the target (load). No selection
  dialogs besides the file dialog.
- **Where:** File menu, and the context menu (`F2` / right click) of a database in the
  tree, below a separator after the common items (D-037).
- **Export database definition:** exports **everything** in the selected database (the
  object types below); asks only for the file name.
- **Load database definition:** asks for a `.pgdef` file, reads the **live structure** of
  the selected (existing) database, compares the two and generates **only the statements
  that are needed** (`CREATE` / `ALTER`, and drop + create where an object must be
  replaced, e.g. a changed view or function signature). The script opens in a new query
  tab connected to that database for review; it is never run automatically. If nothing
  differs, a message says so and no tab opens.
  - **No drops of objects that exist only in the database** (tables, columns, functions,
    ...): the load adds and changes, it never removes.
  - **Replacing:** objects that cannot be altered are dropped and created again
    (constraints, indexes, triggers, rules, policies, views, materialized views,
    functions whose result type changed, generated columns whose expression changed).
  - **Views — the chain:** a view or materialized view that differs is always
    dropped and created again (never `CREATE OR REPLACE`), and with it every view of
    the database that depends on it or on a function that is dropped — also views
    that exist only in the database, created again as they are there. The `DROP`s
    come first in the script, dependents before what they depend on; the views are
    created again in dependency order, with their indexes, triggers and rules,
    including those that exist only in the database. A view that is the same and
    depends on nothing replaced is not touched. Tables are never part of the chain:
    they are dropped only by the rule below. A view that is created again gets its
    owner and privileges from the file (below).
  - **Functions:** a function of the file is the function of the database with the
    same name and **argument types** (the names of its parameters do not make another
    function). `CREATE OR REPLACE` when only the body or an attribute differs; drop
    and create when the result type differs, a parameter has another name or mode,
    or a default is no longer there.
  - **A dropped function that tables use** — in a column default, a generated
    column, a constraint, an index, a trigger, a rule or a policy: those parts are
    dropped before the function and created again after it, also parts and whole
    tables that exist only in the database; a generated column is computed again.
    The tables and their rows stay. A part is recognised by the function's qualified
    name in its definition.
  - **Inheritance:** a table's `INHERITS` list is in the model; its inherited columns
    and constraints are not among its own. A new table is created with `INHERITS`;
    an existing one gets `ALTER TABLE … INHERIT`. A parent only the database has is
    kept.
  - **Identity columns:** the options of the identity's sequence (start, increment,
    minimum, maximum, cache, cycle) are in the model and written when they are not
    the usual ones; differing options are set with `ALTER COLUMN … SET …`. A column
    of an existing table that becomes an identity continues after the rows that are
    there (`setval`).
  - **A column's type:** `ALTER COLUMN … TYPE … USING column::type`; a default is
    dropped before the change and set again after it.
  - **New enum labels** are added at the start of the script, with a note: a label
    cannot be used in the transaction that adds it, so a script that uses it at once
    must have those statements run on their own first. A
    column that is ordinary on one side and generated on the other is **not**
    replaced — that would drop its values: the script has a `-- NOTE:` for it.
  - **Extensions** are created with `CASCADE`, so one that needs another does not
    depend on the order of the names. The script sets `check_function_bodies = false`
    when it has functions and resets it at its end (the session is the query tab's).
  - **Tables are never dropped without a copy.** A table is re-created only when its
    partitioning changed. The script first copies it with its data into
    `_TableCopy_<name>` (same schema), drops it, creates it as in the file (plus
    columns and parts that exist only in the database), loads the rows back
    (identity values continue after them) and re-attaches owned sequences. Its
    partitions are dropped with it and created again (with their parts that exist
    only in the database) — also a partition whose own partitioning changed; their
    rows are in the parent's copy and come back through the parent. At the end
    of the script a commented-out `DROP TABLE _TableCopy_<name>` line lists each copy,
    so the user drops the copies once sure the migration went well.
  - **No `CREATE DATABASE`:** the target is always an existing database.
  - Renamed objects cannot be recognised; they appear as a new object.
- **Object types** (first alpha): extensions, schemas, types (enum, composite, domain,
  range), sequences, tables (columns with type / NOT NULL / default / identity /
  generated; constraints PK / unique / FK / check / exclude; indexes; partitioning),
  views, materialized views, functions and procedures, triggers, rules, policies,
  comments. Objects belonging to an extension are covered by its `CREATE EXTENSION`.
  Roles: only those the database needs (below). Not included for now:
  tablespaces, foreign data wrappers / foreign tables,
  publications, subscriptions, event triggers, casts, operators, aggregates,
  collations, full-text search objects.
- **Structured vs. definition text:** tables, sequences and types are fully structured;
  views, functions, triggers, rules and policies keep name and key properties plus the
  server's definition text (`pg_get_*`), and are replaced as a whole when it differs.
- **Roles, owners and privileges** (agreed 2026-11-22, replaces "never set by the
  load"):
  - **In the file:** the owner and the privileges (ACL) of every schema, type,
    sequence, table, view, materialized view and function; column privileges; the
    database's own privileges (`CONNECT`, `TEMPORARY`, `CREATE`); default privileges
    (`ALTER DEFAULT PRIVILEGES`). Privileges are stored as PostgreSQL has them, a
    missing ACL as its built-in default; the owner's own privileges are not listed.
  - **The roles the database needs:** every role that owns an object, is granted a
    privilege, is named by a policy or by default privileges — and the roles those
    are members of. Per role: `LOGIN`, `INHERIT`, `CREATEDB`, `CREATEROLE`,
    `REPLICATION`, `BYPASSRLS`, `SUPERUSER`, connection limit, `VALID UNTIL`,
    memberships, comment. Never a password. Predefined `pg_*` roles are not listed.
  - **Load, first section — roles:** `CREATE ROLE` for every role of the file that
    the target's cluster does not have, then the missing memberships
    (`GRANT role TO role`). A role that exists is left as it is (roles are
    cluster-wide); attributes that differ get a `-- NOTE:`. A `LOGIN` role is created
    without a password, with a note to set one. `SUPERUSER` is never written: such a
    role is created without it, with a note.
  - **Load, last section — owners and privileges** (before the list of table
    copies): `ALTER … OWNER TO` where the owner differs (a sequence owned by a column
    follows its table); then `GRANT` for the privileges the target lacks; then
    `ALTER DEFAULT PRIVILEGES … GRANT`; the database's privileges through a `DO`
    block with `current_database()`. An object the script creates, or creates again,
    counts as owned by the role that read the target, with the built-in privileges.
  - **Never revoked:** privileges that exist only in the target stay; each gets a
    `-- NOTE:` to revoke it by hand if it is not wanted.
  - No switch in the load: the two sections are headed in the script, which is
    reviewed before it runs. Changing owners needs a superuser or membership in the
    new owner role; the server's error says so.
- **Not in the file:** server version, pgtc version, timestamps or any other header —
  only the structure.
- **Ordering:** the script is ordered by a dependency graph (topological sort) built
  from `pg_depend` and from references in the model (column types, foreign keys,
  sequences, functions used by defaults, ...); dependency cycles between tables are
  broken by adding foreign keys afterwards with `ALTER TABLE … ADD CONSTRAINT`.
- **Menus:** Tools → *Create database from definition* and *Compare & sync databases*
  are removed; File keeps *Export database definition…* and *Load database
  definition…*.

### D-049 — Menu and context menu rules
- **Status:** Accepted (refines D-009, D-035, D-037, D-041, D-048)
- **New query, Open SQL file… (`Ctrl+N` too):** only when the selected tree row is a
  database or an object below it, on a connected server; the new tab is bound to that
  database. Disabled on servers, server-level rows (Databases group, roles,
  tablespaces, …) and without a selection. A key for a disabled command only shows a
  hint in the status line.
- **Save SQL file / Save SQL file as…:** only when the active tab is a query tab (not
  the object view), D-064.
- **Edit in new query tab** (`Ctrl+E`, `edit_in_query_tab` in `[editor]` and `[tree]`;
  View menu; context menu): the whole definition shown in the read-only view (the
  default tab — from the tree, the one of the selected object — or an `F3` object tab)
  goes into a **new query tab bound to the same server and database**, with its own
  connection (D-011), as unsaved text (closing asks to save, D-019); SQL mode, cursor
  at the start. In a query tab the key does nothing. Refused with a status-line hint
  (same rules as *New query*): while the definition loads, on info texts and errors
  (no definition), on server-level objects (roles, tablespaces — no database, no
  maintenance-database fallback), on a server that is not connected. (It replaces the
  earlier *Open in query tab* on `F4`, removed on 2026-11-09.)
- **Context menus (`F2` / right click), by row kind** (items that do not apply are left
  out; `│` = separator):

  | Row | Items |
  |-----|-------|
  | Server | Connect, Disconnect │ Refresh │ Edit connection…, Delete connection |
  | Server-level groups and objects | Refresh |
  | Database | New query, Edit in new query tab, Open SQL file… │ Refresh │ Export / Load database definition… |
  | Objects below a database | New query, Edit in new query tab, Select top 100 rows (tables, views and rows below them, D-056), Open SQL file… │ Refresh |
- **Show in new tab** is not in any context menu; `F3` opens the selected object in a
  new tab.
- The File menu keeps its layout; its items are disabled by the same rules.

### D-050 — DROP templates and more choice sources
- **Status:** Accepted (refines D-013, D-046)
- **Built-in DROP templates**, each in the folder of its CREATE template
  (`Tables/drop_table.pgtemplate`, ...): Drop schema, table, view, materialized view,
  function, procedure, index, trigger, sequence, type, domain, role.
- **Names:** built-in templates are named by their action — "Create table", "Drop table",
  ... (file names stay `table.pgtemplate`, `drop_table.pgtemplate`, ...).
- **Options** of every DROP template: **IF EXISTS** (checkbox, off) and **Dependent
  objects** RESTRICT / CASCADE (default RESTRICT, so nothing else is dropped by
  accident). DROP ROLE has no CASCADE.
- **Drop role:** optional **Reassign owned objects to** (a role); when set, the script
  starts with `REASSIGN OWNED BY … TO …;` and `DROP OWNED BY …;` and a comment that
  both act on the current database only.
- **Choice sources** (built into pgtc, so the tree selection pre-fills them, D-046):

  | Source | Lists | Value (`{{ v|ident }}`) |
  |--------|-------|-------------------------|
  | `schemas` | schemas | `"s"` |
  | `tables` | tables, partitioned and foreign tables | `"s"."t"` |
  | `views` | plain views | `"s"."v"` |
  | `materialized_views` | materialized views | `"s"."m"` |
  | `sequences` | sequences | `"s"."q"` |
  | `functions` | functions with their argument types | `"s"."f"(integer, text)` |
  | `procedures` | procedures with their argument types | `"s"."p"(integer)` |
  | `types` | data types for columns (common built-in types + own types); `ident` writes a built-in name (no schema) as it is | `integer`, `"s"."t"` |
  | `user_types` | own types (enum, composite, range, base), no domains | `"s"."t"` |
  | `domains` | domains | `"s"."d"` |
  | `indexes` | indexes that can be dropped alone (not those of constraints or partitions) | `"s"."i"` |
  | `triggers` | triggers with their table (not partition clones) | `"trg" ON "s"."t"` |
  | `roles` | roles | `"r"` |

  System schemas and extension members are left out. Function values also have
  `args`, trigger values `table`.
- **Defaults from the tree** (D-046) for every source above: the selected object, or
  the nearest one above it (a selected trigger also gives its table).

### D-051 — Settings dialog contents, ASCII frames, notifications, deferred CI
- **Status:** Accepted (refines D-002, D-005, D-006, D-014, D-019, D-023, D-041)
- **Settings dialog** (one column, groups separated by an empty row, fits a 24-row
  terminal):
  - *Appearance:* Colour scheme (combo, D-014), **ASCII frames**.
  - *Tree and connections:* Connect timeout (s) (D-035), Show system objects (D-044).
  - *Query tabs:* Rows per batch (`query.batch_rows`, default 1,000, D-019), Cancel
    wait (s) (`query.cancel_wait_secs`, default 5, D-041), Auto commit and Auto
    rollback on error **for new query tabs** (`query.auto_commit` /
    `query.auto_rollback`, D-019; open tabs keep their own toggles), Ask to save
    query tabs when closing (D-043).
  - *Clipboard:* System clipboard (`clipboard.system`) and OSC 52
    (`clipboard.osc52`) on/off (D-023), applied at once.
  - Numbers are checked on OK (batch 1–1,000,000, waits 1–3,600 s); a wrong value
    shows an error and keeps the dialog open.
  - Only in `settings.toml`: `editor.tab_width`, `editor.line_numbers` (D-038),
    `ui.tree_width` (D-045), export options (remembered by the export dialog, D-042).
- **ASCII frames** (`ui.ascii_frames`, default off, D-002): for terminals or fonts
  without box-drawing characters. Window (double) frames use `+` corners, `=`
  horizontal and `|` vertical lines; single frames (dialogs, menus, combo lists) and
  inner separators use `+`, `-`, `|` (`+---+`; also where inner lines join a single
  frame, `├ ┤ ┬ ┴`, through the theme's junction helper); grid and results-bar column lines
  `|`. Other symbols (`…`, `×`, `▼`, `►`, `↵`,
  arrows) are not box drawing and stay.
- **LISTEN / NOTIFY** (D-006): a notification received on a query tab's connection
  is added to that tab's Messages tab, like a notice:
  `NOTIFY:  channel "name" (pid 1234): payload` (payload left out when empty). It
  arrives whenever the server sends it, also between runs.
- **COPY** to / from the client (`COPY … FROM STDIN`, `TO STDOUT`) is *later*; the
  server's error is shown as usual.
- **CI is deferred** until the code is published and a CI system chosen (D-025): the
  CI parts of D-003, D-010, D-011, D-017 and D-022 wait for it.

### D-052 — Autocomplete in the SQL editor
- **Status:** Accepted (refines D-015, D-019)
- **Own completion inside pgtc**, no language server: an external server (e.g. the
  Postgres Language Server) would be a second program to install (D-022, also on the
  SSH host), brings C code (libpg_query) and needs its own database login (D-008,
  D-035). Completion uses pgtc's own lexer, the query tab's connection and versioned
  catalog SQL (D-010). It is a heuristic, not a parser: subqueries, CTE columns and
  unusual syntax may not resolve. A real syntax tree (tree-sitter, D-015) stays a
  possible later addition.
- **Only in query tabs** (not the read-only object view) and in the `sql` boxes of the
  developer template form of a query tab (D-046) — only on a connected tab, never
  inside strings, comments or quoted identifiers — but inside a function or `DO` body
  (D-015), which is SQL: there a statement is the text between `;` inside the body,
  and the body's `$tag$` ends a statement too (in PL/pgSQL `SELECT … INTO v` it still
  offers tables after `INTO`; a heuristic). In the form the list uses the query
  tab's connection and names, analyses the text of the box itself, is drawn over the
  form at the cursor, and `Esc` closes only the list (the form stays open). The `F4`
  command line has its own, smaller completion of object names (D-054).
- **Trigger:** `Ctrl+Space` and `Alt+/` (`complete` in `[editor]`; some terminals do
  not pass `Ctrl+Space` on), and **automatically** after typing `.` and after typing the
  **3rd letter** of a name. Opened automatically, the list appears only when it has
  entries; opened by key with nothing to offer, the status line says *No suggestions*.
- **Inside an open transaction** the automatically opened list asks the server for
  nothing: it offers the names read before and the keywords. A query nobody asked
  for would take the transaction's snapshot (`REPEATABLE READ`) or wait on a lock in
  it. The key reads the names. Every query of pgtc's own on a query tab's session —
  these names, the `F4` commands (D-054), choice lists (D-046), the schema read for
  the AI assistant (D-073) — runs in a **savepoint** when a transaction is open, so
  its failure (a statement or lock timeout) does not fail the transaction.
- **Context** (from the lexer, in the statement around the cursor, between `;`):
  - after `FROM` / `JOIN` / `UPDATE` / `INTO` / `TABLE` (and after `,` in a `FROM`
    list) → schemas and tables, views, materialized views, foreign tables;
  - after `name.` → if `name` is a table or alias of the statement
    (`FROM orders o` → `o.`), its columns; if it is a schema, the tables, views,
    functions and types in it; otherwise the columns of a table `name` on the search path;
  - elsewhere → columns of the statement's tables, tables / views and functions on the
    search path, and keywords.
  - The typed prefix filters the list (case-insensitive, starts with).
- **List:** a popup at the cursor (below, above when there is no room), entries with
  their kind (`column`, `table`, `view`, `function`, `schema`, `type`, `keyword`, …),
  ordered columns → tables / views → functions → schemas → types → keywords, then by
  name; duplicates (overloaded functions) once. `Up` / `Down` / `PgUp` / `PgDn` move;
  `Enter` or `Tab` insert (while the list is open `Tab` does not indent); `Esc` closes
  at once (no `Esc` + digit wait while the list is open); a mouse click closes it;
  typing goes on into the editor and filters the list; `Backspace` refilters; any other
  key closes the list and does its normal job.
- **Inserted text:** replaces the typed prefix. **Keywords in UPPER CASE**; names quoted
  only when needed (`quote_ident`, `"Order Items"`).
- **Data:** names are read through the **query tab's own connection** (D-011): objects
  once per tab, when first needed, columns per table on demand (bind parameters);
  cached in the tab. Until they arrive the list shows *loading…* and updates when they
  do. The cache is dropped after the tab runs DDL (a `CREATE` / `ALTER` / `DROP`
  command tag) and on *Refresh* in the tree. System schemas (`pg_toast`, temp
  schemas) are left out; `pg_catalog` objects are offered like others.
  - **Not while a result is running or paused** (D-019): another request on the tab's
    connection would end that result, so no names are read then. The list offers what
    is already cached (and keywords); opened by key with names missing, the status
    line says that new names are read after the result ends.
- **Colours:** theme roles of the menu (popup) and the editor (D-014).

### D-053 — Keys that terminals may keep for themselves
- **Status:** Accepted (refines D-016, D-032, D-038, D-041)
- **Problem:** some default keys do not reach pgtc in some terminals (default settings;
  versions differ): `Ctrl+Tab` (most terminals); `Ctrl+Shift+letter` arrives as
  `Ctrl+letter` in legacy key encoding (so `Ctrl+Shift+Z` would undo); `Ctrl+Shift+Home`
  / `End` (Windows Terminal scrolls); `Shift+PgUp` / `PgDn` (GNOME, xterm, Konsole
  scroll); `Ctrl+PgUp` / `PgDn` (GNOME Terminal, xfce switch tabs); `Alt+Shift+arrows`
  (Windows Terminal panes); `Shift+F3` (may be read as a cursor-position report);
  `Ctrl+Backspace` (often the same code as `Backspace`); `Ctrl+Space` (macOS input
  source, Windows input methods); `Ctrl+A` (GNU screen); `F1` / `F10` (GNOME
  Terminal); all `Alt` keys in macOS Terminal / iTerm2 unless *Use Option as Meta key*
  is on.
- **Enhanced keyboard mode:** at start pgtc asks the terminal for unambiguous key
  reports (kitty keyboard protocol, crossterm `PushKeyboardEnhancementFlags` with
  *disambiguate escape codes*) when the terminal says it supports them (kitty, WezTerm,
  foot, Ghostty, recent Alacritty, iTerm2 when enabled); then `Ctrl+Shift+Z`,
  `Ctrl+Backspace`, `Ctrl+Tab`, `Shift+F3` arrive as pressed. It is switched off again on
  exit and on panic. Other terminals and Windows are unchanged.
- **Second keys** (configurable): select to start / end of text also `Alt+Shift+Home` /
  `Alt+Shift+End`; previous / next result set also `Alt+PgUp` / `Alt+PgDn`; find
  previous also `Alt+F3`. Existing alternatives: `F6` (switch panel), `Alt+Shift+Z` (redo, D-065),
  `Alt+/` (autocomplete), mouse drag (results size), `Esc` + digit (F-keys). *Select a
  page* and *delete word left* get no second key.
- **Query menu:** also *Next result set* / *Previous result set* (enabled with more than
  one result set).
- **Help → Keyboard shortcuts:** a section *If a key does not work* (terminals keep some
  keys; second keys and menus; macOS *Option as Meta*; GNU screen and `Ctrl+A`;
  `keymap.toml`).

### D-054 — psql-style commands (`F4`)
- **Status:** Accepted (refines D-016, D-019, D-046)
- **Command line:** `F4` (`Esc 4`; *Tools → psql command…*; `psql_command` in
  `[editor]` / `[results]`) opens a one-line dialog in a **connected query tab**.
  Commands are psql's backslash commands **without the backslash** — `F4` already
  opened the command line (`dt public.*` = psql's `\dt public.*`). pgtc never shows
  the backslash (list, `?`, result labels, messages); one typed out of psql habit is
  ignored.
  Under the input a **list of every command** (command, argument, description;
  pgtc's own commands after a separator), as tall as the screen allows, scrolled with
  `Up` / `Down` / `PgUp` / `PgDn` (also while typing in the input) and the mouse
  wheel. Choosing a row (keys or click) puts its command into the input (with a space
  when it takes an argument); typing a command moves the list to it — the list is never
  filtered. `Enter` / *Run* runs the input (an empty input: the selected command); a
  generate command without its table keeps the cursor in the input; `Esc` closes.
  No command history. In SQL scripts a `\` line is **not** a command (psql-style script
  lines are a possible later addition).
- **Autocomplete in the input** (D-052): only on `Ctrl+Space` / `Alt+/` (`complete`),
  never by itself (not after letters, `.` or in patterns); `Tab` still moves the focus.
  It completes the **argument** (the text after the command and a space). Each command
  has its own **list of object kinds** to offer (empty = no autocomplete):
  - `d` / `d+`, `dp` — tables, views, materialized views, foreign tables, sequences;
  - `dt` / `dv` / `dm` / `ds` — tables / views / materialized views / sequences;
    combined letters add up (`dtv` → tables and views; `E` foreign tables, `i` nothing);
  - `gts`, `gti`, `gtu`, `gtd`, `gtc`, `gto`, `gtsi`, `gtv`, `gfr`, `gfs`, `gft`,
    `gfe`, `gfj` — tables, views, foreign tables (`gtv` completes the last name typed);
  - `gtm`, `gtrb`, `gtra`, `gtsb`, `gtsa`, `gpi`, `gpu`, `gpd`, `gpo`, `gtg`, `gtj`,
    `gtr`, `gtau` — tables;
  - `gp`, `gf` — schemas;
  - `di`, `df`, `dT`, `dD` — schemas only (as the first part of a pattern);
  - all others (`l`, `dn`, `du`, `dx`, `db`, ...) — nothing (*No suggestions*).
  Every command whose argument can be schema-qualified offers the **schemas first**,
  before its objects; a schema is inserted with its dot (`sales.`) and the list opens
  again with the objects of that schema.
  Names come from the query tab's name cache (*loading…* until it is read; nothing is
  read while a result runs or is paused). Names on the search path are offered as
  `orders`, others as `sales.orders`; the typed argument filters them (case-insensitive,
  starts with, also `sales.o`) and the chosen entry replaces it, quoted only when
  needed (`sales."Order Items"`). The list is drawn under the input, over the command
  list, with the entry's kind; `Up` / `Down` / `PgUp` / `PgDn` move, `Enter` inserts
  (does not run), `Esc` closes only the list, typing goes on into the input and
  filters it, `Backspace` refilters, any other key closes it.
- **Commands (psql meanings, pgtc's own simpler queries):**
  - Lists — `l` databases, `dn` schemas, `dt` tables, `dv` views, `dm`
    materialized views, `di` indexes, `ds` sequences (letters combine: `dtv`),
    `df` functions, `dT` types, `dD` domains, `du` / `dg` roles, `dx`
    extensions, `db` tablespaces, `dp` access privileges; `d` without a name lists
    tables, views, materialized views, sequences and foreign tables.
  - Pattern (psql rules): `*` any text, `?` one character, `schema.name`, unquoted
    parts compared in lower case, `"..."` exact; passed as **bind parameters**. As in
    psql the rest of a pattern is a regular expression: outside double quotes `|`,
    `()`, `[]`, `+`, `{}` and `^` keep their meaning (`dt (orders|items)`,
    `dt t[0-9]*`), `$` and `.` are literal (`.` separates schema and name); inside
    double quotes everything is text. A pattern that is no regular expression gets
    the server's error. Without
    a pattern system schemas are left out; `S` (`dtS`) includes them; `+` adds columns
    (size, description, ...). As in psql, without a schema part (and without a
    pattern) relations, functions, types, domains and privileges are limited to what
    is visible on the `search_path` (`pg_*_is_visible()`).
  - `d name` / `d+ name` — describe one table, view, materialized view, sequence or
    foreign table: result sets *Relation*, *Columns*, *Indexes*, *Constraints*,
    *Triggers*, *Definition* (views); empty sections are left out; not found → a
    message. A pattern (`*`, `?`) is refused with a hint to use `dt` & co.
  - `conninfo` — connection of the tab, in Messages. `?` — the commands, as a result
    set. Errors of these queries carry no editor position (no line jump).
  - **Not included** (psql's): `\c`, `\i`, `\o`, `\h`, `\x`, `\copy`, `\password`, `\set`,
    `\g…`, `\watch`, `\if` (no switching connections, no files, no SQL help).
- **Output:** a run of the tab like `F5` (results, Messages, time, status), one result
  set per list or section, labelled with the command or section
  (`1: dt public.* · 12 rows`). Read through the tab's own connection.
- **pgtc's generate commands** (listed separately by `?`):
  `gts`, `gti`, `gtu`, `gtd` *table* — SELECT / INSERT / UPDATE / DELETE for a
  table (view, foreign table), **inserted at the cursor** of the editor, never run.
  - Reading the table uses the tab's connection: while a result is paused (D-019) or
    an export runs, the command is refused with the same message as developer
    templates (D-046) — finish or close the result first. `F4` is not available
    while an export runs.
  - *Table:* `orders`, `sales.orders`, `"Order Items"`; without a schema the table on
    the search path (normally `public`). The statement always names it schema-qualified.
  - *Placeholders:* `[column]` (the plain column name) for every value — not valid
    SQL, so the statement cannot run until every value is filled in; each value line
    has a comment with the type and `NOT NULL`.
  - *SELECT:* every column, no `WHERE`.
  - *INSERT:* leaves out only the columns the database fills by itself: generated
    columns, identity columns and columns whose default takes a value from a sequence
    (`nextval(...)`, e.g. `serial`). Columns with any other default are listed; their
    comment also shows the default (`-- integer, NOT NULL, default 0`), so the user
    sees which lines can be deleted.
  - *UPDATE / DELETE:* `WHERE` on the **primary key** columns (`AND` for several);
    without one, on a unique constraint whose columns are all `NOT NULL` (comment says
    so); without either, `WHERE [condition]  -- no primary key: write a condition`.
    UPDATE sets every other column except generated and identity `ALWAYS` ones.
  - `gtc` *table* — a PL/pgSQL cursor scan: `DECLARE` a bound cursor `cur` over
    `SELECT` of every column (as `gts`) and `rec record`, then `BEGIN OPEN cur; LOOP
    FETCH cur INTO rec; EXIT WHEN NOT FOUND; … END LOOP; CLOSE cur; END;` — no `DO`
    wrapper, so it runs in a PL/pgSQL-mode tab (D-020) and fits into a function body.
    Inside the loop one comment line per field (`-- rec.id  integer, NOT NULL`) and the
    comment `--PROCESS THE ROW HERE` (no placeholder: the block runs as generated).
  - `gto` *table* — upsert: `INSERT … VALUES (…) ON CONFLICT (key) DO UPDATE SET col =
    EXCLUDED.col, …`. Columns as *INSERT*, but the key columns are always listed (also
    when a sequence fills them; otherwise the row never conflicts); generated columns
    left out; `OVERRIDING SYSTEM VALUE` before `VALUES` when a key column is identity
    `ALWAYS`. Key as *UPDATE* (primary key, else the unique constraint; the comment on
    the `ON CONFLICT` line says which). `SET` every other listed column; only key
    columns → `DO NOTHING`; no key → `ON CONFLICT DO NOTHING  -- no primary key: write
    a conflict target to update`.
  - `gtsi` *table* — PL/pgSQL single-row read (SELECT INTO): `DECLARE` one variable
    per column typed `schema.table.column%TYPE`, then `BEGIN SELECT <every column> INTO STRICT
    <variables> FROM … WHERE <key> = [column]; --PROCESS THE ROW HERE END;` (frame as
    `gtc`, `WHERE` as *UPDATE*, placeholders as above). Variable names: `v_` + the
    column name in lower case with every character other than a letter, digit or `_`
    turned into `_` (`"Due Date"` → `v_due_date`); a repeated name gets `_2`, `_3`, ….
  - `gtm` *table* — `MERGE INTO <table> AS t USING (VALUES ([column]::type, …)) AS s
    (columns) ON t.key = s.key WHEN MATCHED THEN UPDATE SET col = s.col, … WHEN NOT
    MATCHED THEN INSERT (columns) VALUES (s.columns);`. Columns as `gto`; every value
    is cast to its column type (a filled-in `VALUES` row is otherwise `text` /
    `unknown`), its line has the *INSERT* comment. Key as *UPDATE*; no key → `ON
    [condition]  -- no primary key: write a condition`; only key columns → `WHEN
    MATCHED THEN DO NOTHING`; identity `ALWAYS` key → `OVERRIDING SYSTEM VALUE` in the
    insert. No `WHEN NOT MATCHED BY SOURCE` (it would delete every row not in
    `USING`). Needs PostgreSQL 15 (feature `Merge`, D-011): refused before that with
    *MERGE needs PostgreSQL 15 or later*. Tables only (not views or foreign tables).
  - `gtrb` / `gtra` / `gtsb` / `gtsa` *table* — a trigger function and its trigger:
    **r**ow / **s**tatement, **b**efore / **a**fter. `CREATE OR REPLACE FUNCTION
    <schema>.[function_name]() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN … END; $$;`
    with `IF TG_OP = 'INSERT'` / `'UPDATE'` / `'DELETE'` branches, then `CREATE TRIGGER
    <table>_rb_trg` (`_ra_trg`, `_sb_trg`, `_sa_trg`, so several kinds on one table do
    not clash) `BEFORE` / `AFTER INSERT OR UPDATE OR DELETE ON <table> FOR EACH ROW` /
    `STATEMENT EXECUTE FUNCTION <schema>.[function_name]();`.
    - *Row* (`gtrb`, `gtra`): one comment line per field (`-- NEW. / OLD.id  integer,
      NOT NULL`); branches `--PROCESS NEW HERE` / `--PROCESS OLD AND NEW HERE` /
      `--PROCESS OLD HERE`. `gtrb`: `RETURN NEW` / `NEW` / `OLD` in the branches and
      `RETURN NULL;  -- NULL skips the row` at the end. `gtra`: no `RETURN` in the
      branches, `RETURN NULL;  -- ignored for AFTER triggers` at the end.
    - *Statement* (`gtsb`, `gtsa`): no field comments (no `NEW` / `OLD`); also the
      `TRUNCATE` event and an `ELSIF TG_OP = 'TRUNCATE'` branch; branches `--PROCESS
      INSERT HERE` / … / `--PROCESS TRUNCATE HERE`, `RETURN NULL;  -- ignored for
      statement triggers` at the end. No transition tables (`REFERENCING`).
    The function is in the table's schema; its name is a placeholder on purpose: the
    script does not run until the developer names the function. Run in SQL mode.
    Tables only (views need `INSTEAD OF` triggers).
  - `gtv` *table* [*table* …] — a view over one or more tables (views, foreign
    tables): `CREATE VIEW <schema>.[view_name] AS SELECT <columns> FROM <first> JOIN …;`
    in the first table's schema; the view name is a placeholder (does not run until
    named, as the trigger commands). Names separated by spaces (`gtv orders customers "Order Items"`).
    - *Aliases:* every table gets `T1`, `T2`, `T3`, … in the order typed (`FROM
      public.orders AS T1`), unquoted, so joins and conditions are easy to write.
    - *Columns:* every column of every table, one per line, `T1.column`; a column name
      already used by an earlier table gets `AS table_column` (quoted when needed); the
      first one keeps its name. The prefix is the table name; the same table twice
      numbers it (`employees_2_id`).
    - *Joins:* in the order typed; each table is joined on a foreign key to any table
      before it, in either direction; several column pairs with `AND`. Several
      foreign keys to choose from → the first by constraint name, the others listed
      in the comment (`-- orders_billing_fkey; also: orders_shipping_fkey`). `LEFT
      JOIN` when the earlier table holds the foreign key and one of its columns allows
      `NULL` (its rows without a parent stay), else `JOIN`. No foreign key → `JOIN …
      ON 1=1  -- no foreign key: write the join condition`. Views and foreign tables
      have none.
    - A name not found → *Did not find a table named "…"*, nothing inserted.
  - **Foreign keys** (`gtg`, `gtj`, `gtr`): after the columns (`generate.sql`) a second
    read through the tab's connection, `foreign_keys.sql`: the table's foreign keys in
    both directions (constraints a partition inherits left out) and the columns of the
    tables on their other side. Tables only (as `gtm`).
  - `gtg` *table* [*rows*] — test data: `INSERT INTO <table> (…) SELECT … FROM
    generate_series(1, rows) AS g`; *rows* 100 when not given, a whole number above 0.
    - *Columns:* every column except generated and identity ones and those with a
      default (the database fills them: `serial`, `now()`, …) — a foreign key column
      is listed even with a default.
    - *Foreign key columns:* a random row of the referenced table, one `LEFT JOIN
      LATERAL (SELECT <columns> FROM <parent> WHERE g IS NOT NULL ORDER BY random()
      LIMIT 1) AS p1 ON true` per foreign key (`p1`, `p2`, … in the order of their first
      column; a column in several keys: the first by constraint name). `WHERE g IS NOT
      NULL` makes it a new row for each row (a comment line says so); an empty parent
      gives `NULL` (a `NOT NULL` column then fails, not silently no rows).
    - *Other columns:* a value of `g` that fits the type: numbers `(random() *
      1000)::type` (`numeric(p,s)` below its limit with `trunc`), text `'column ' ||
      g` (`left(…, n)` for a length), `random() < 0.5`, dates / timestamps / times up
      to a year back, `interval`, `uuid` (`md5(…)::uuid`, every version), `json` /
      `jsonb`, `bytea`, `inet` / `cidr`, arrays `'{}'`. Primary / unique key columns get
      values not yet in the table: numbers `(SELECT coalesce(max(col), 0) FROM t) + g`,
      text with a random suffix. Other types (enums, domains, …): `[column]` for `NOT
      NULL` (does not run until filled in), else `NULL`, comment *write a value*.
  - `gtj` *table* — `SELECT` every column of the table and of each table its foreign
    keys point to, one join per foreign key by constraint name (a table referenced
    twice is joined twice), as `gtv` builds it (aliases `T1`, …, `AS table_column`,
    `LEFT JOIN` for a nullable key, the constraint in the comment). Without foreign
    keys only the table. No `WHERE`.
  - `gtr` *table* — the rows that reference one row: per foreign key that points to
    the table (by constraint name) `-- <constraint>`, `SELECT <every column> FROM
    <child> WHERE <child column> = [key column]` (`AND` for several pairs; the comment
    gives the table's column and type), separated by an empty line. None → *No
    foreign key references …*, nothing inserted.
  - `gtau` *table* — audit: `CREATE TABLE <table>_audit (audit_id bigint GENERATED
    ALWAYS AS IDENTITY PRIMARY KEY, changed_at timestamptz DEFAULT now(), changed_by
    text DEFAULT current_user, operation text, old_row jsonb, new_row jsonb)`, a
    trigger function `<schema>.[function_name]()` that inserts `TG_OP` and `to_jsonb(OLD
    / NEW)` (`OLD` for UPDATE / DELETE, `NEW` for INSERT / UPDATE) and `CREATE TRIGGER
    <table>_audit_trg AFTER INSERT OR UPDATE OR DELETE … FOR EACH ROW`. All in the
    table's schema; the function name a placeholder (as the trigger commands). Reads
    only the columns.
  - `gp` [*schema*] — an empty PL/pgSQL procedure: `CREATE OR REPLACE PROCEDURE
    <schema>.[procedure_name]() LANGUAGE plpgsql AS $$ BEGIN --PROCESS HERE END; $$;`.
    Without a schema `public`; a qualified name is refused. Nothing is read from the
    database (inserted at once); autocomplete offers schemas.
  - `gpi` / `gpu` / `gpd` / `gpo` *table* — a PL/pgSQL procedure for one row of the
    table: **i**nsert / **u**pdate / **d**elete / upsert (**o**n conflict).
    `CREATE OR REPLACE PROCEDURE <schema>.[procedure_name](<parameters>) LANGUAGE
    plpgsql AS $$ BEGIN … END; $$;` in the table's schema; the name is a placeholder
    (as the trigger commands). Tables only (as `gtm`). CREATE PROCEDURE is in every
    supported server (PostgreSQL 11, D-011), so no feature check.
    - *Parameters:* one per column the statement uses, `p_` + the column name cleaned
      as `gtsi`'s `v_` names; a name that is also a column of the table gets `_2`, …
      (no clash inside the statement). Typed with the plain column type (not
      `%TYPE`: PostgreSQL converts it with a NOTICE). The comment shows `NOT NULL` and,
      for `gpi` / `gpo`, the default; a key parameter's comment says which key. The
      parameter comments are aligned on their own, not with the body.
    - `gpi`: the columns of *INSERT*; key columns the database fills (sequence,
      identity) come back as `INOUT p_key type DEFAULT NULL` (last) through `RETURNING
      … INTO`. No columns → `DEFAULT VALUES`.
    - `gpu`: key parameters, then every other column *UPDATE* sets; `UPDATE … SET col
      = p_col WHERE key = p_key`. Only key columns → refused (*nothing to update*).
    - `gpd`: key parameters; `DELETE … WHERE key = p_key`.
    - `gpu` / `gpd` end with `IF NOT FOUND THEN RAISE EXCEPTION '<schema>.<table>: no
      row with id = %', p_id; END IF;`. No key → no key parameters, `WHERE [condition]
      -- no primary key: write a condition` and the message *no row found*.
    - `gpo`: the columns and `ON CONFLICT` of `gto` with `p_` values.
  - `gf` [*schema*] — an empty PL/pgSQL function, as `gp`: `CREATE OR REPLACE
    FUNCTION <schema>.[function_name]() RETURNS [return_type] LANGUAGE plpgsql AS $$
    BEGIN --PROCESS HERE RETURN [value]; END; $$;`.
  - `gfr` / `gfs` / `gft` / `gfe` / `gfj` *table* — a read-only PL/pgSQL function
    over a table, view or foreign table: `CREATE OR REPLACE FUNCTION
    <schema>.[function_name](…) RETURNS … LANGUAGE plpgsql STABLE AS $$ … $$;` in its
    schema, the name a placeholder (as `gp…`). Every column, in table order.
    - `gfr` (**r**ow): key parameters (as `gpd`), `RETURNS <table>`, `DECLARE v_row
      <table>;` (`v_row_2`, … when a column has that name), `SELECT … INTO v_row …
      WHERE key = p_key; IF NOT FOUND THEN RETURN NULL; END IF; RETURN v_row;`.
    - `gfs` (**s**etof): no parameters, `RETURNS SETOF <table>`, `RETURN QUERY SELECT …
      WHERE [condition]`.
    - `gft` (**t**able): as `gfs`, but `RETURNS TABLE (column type, …)`. Its output
      columns are PL/pgSQL variables, so the query names the table `T1` and every
      column `T1.column`; the `[condition]` comment says to do the same.
    - `gfe` (**e**xists): key parameters, `RETURNS boolean`, `RETURN EXISTS (SELECT 1 …
      WHERE key = p_key);`.
    - `gfj` (**j**son): key parameters, `RETURNS jsonb`, `RETURN (SELECT to_jsonb(T1)
      FROM <table> AS T1 WHERE T1.key = p_key);` — `NULL` when no row.
    - Without a key (views, foreign tables, tables without one): no parameters and
      `WHERE [condition]  -- no primary key: write a condition`.

### D-055 — Find object in the tree (`Ctrl+F`)
- **Status:** Accepted (refines D-009, D-036)
- **Key:** `Ctrl+F` in `[tree]` (`find_object`; *View → Find object…*). In `[editor]`
  `Ctrl+F` stays *Find / replace* in the text (also in the read-only object view).
  The tree loads lazily, so the search asks the database; quick search (`Alt+S`,
  D-036) still moves among the visible rows.
- **Scope — everything below the selected row:**
  - server row → databases, roles and tablespaces (server connection) **and
    everything in every database of the server**; the *Databases* group → the
    databases and everything in them; *Roles* / *Tablespaces* → only their kind; a
    role or tablespace has nothing below it;
  - **all databases:** each database is searched through its tree connection, all at
    the same time; results appear as each database answers (*1 of 20 databases*).
    Databases that are not connected are opened already when the dialog opens. The
    search never has more than 8 connections of its own: with more databases, one
    is closed when it has answered, to make room for the next. They are closed
    again when the dialog closes, except the one
    the tree opens into (OK), which stays connected like an expanded database
    (D-011). Databases already connected keep their connection. A database that
    cannot be opened (password needed, login failed, no permission, connections not
    allowed) is skipped without a login dialog and listed in the count line (*not
    searched: db3 (password needed)*). Templates follow *Show system objects*, as in
    the tree;
  - database → everything in that database (its tree connection; a database that
    is not connected yet is connected and the search waits);
  - a group below it (*Tables* of a schema, *Indexes* of a table, …) → only that kind
    there; an object → its sub-objects (schema → its objects, table → columns,
    indexes, constraints, triggers, rules, policies, partitions); an object without
    child groups (a column, …) has nothing below it — the status line says so.
- **Dialog:** input *Name*, combo **Match** — *Contains* (default), *Starts with*,
  *Ends with* — checkbox **Show columns** (default **off**: columns are searched only
  when checked), the selected row as *Below: …*, a count line, and the list of
  matches with a header and the columns **Database**, **Schema**, **Name**, **Type**
  — *Database* and *Schema* are empty for objects that are not in a database
  (databases, roles, tablespaces) or not in a schema (schemas, extensions, languages,
  …); *Name* is the object's own name, sub-objects with their table
  (`orders.customer_id`), functions with their arguments. The list follows the
  input after a 200 ms pause; `Up` / `Down` / `PgUp` / `PgDn` move in it while
  typing.
  - Case-insensitive, as chosen in *Match* (`%text%`, `text%`, `%text`); the text is a
    **bind parameter** (`ILIKE`, `%` `_` `\` escaped); changing *Match* or *Show
    columns* searches again. Order: by type in tree order (schemas, tables, partitions, views,
    materialized views, foreign tables, sequences, functions, procedures, trigger
    functions, aggregates, types, domains, collations, indexes, constraints, triggers,
    rules, policies, database-level objects; columns last; on a server row the
    databases, roles and tablespaces first), then by database, schema and name. At
    most 200 rows in all (*200+ objects — type more to narrow the search*).
  - Object kinds: those above plus extensions, event triggers, publications,
    languages, foreign data wrappers; not casts, operators, FTS objects, subscriptions.
  - System objects follow *Show system objects* (`Alt+.`, D-036), as the tree's
    queries do; with it off, the Catalogs (`pg_catalog`, `information_schema`) are not
    searched.
- **OK / Enter:** the dialog closes and the tree opens **down to exactly that
  object**: every level on the way is expanded and loaded when needed (database
  connection, groups), one after the other; then the cursor is on the object, scrolled
  into view, the tree has the focus (the default tab shows its definition). An object
  that is gone, or a level that cannot be loaded, ends it with a status-line message;
  the cursor stays on the deepest level reached.
- **SQL:** versioned catalog queries `sql/find/` (`database.sql`, `server.sql`, D-010):
  text columns type, schema, name, the **tree path**
  (`schemas:2200/tables:16384/columns:3` — one `folder:oid` step per level, columns
  by attnum, partitions below their parent table) and the type order (to merge the
  answers of several databases); the scope is a path prefix (bind parameter).

### D-056 — Select top 100 rows (`Ctrl+B`)
- **Status:** Accepted (refines D-009, D-019, D-049)
- **Key:** `Ctrl+B` in `[tree]` (`select_top_rows`); *View → Select top 100 rows*;
  context menu of the rows it applies to.
- **Rows:** a table, view, materialized view, foreign table or partition, **or any row
  below it** — its groups (*Columns*, *Indexes*, *Constraints*, *Triggers*, *Rules*,
  *Policies*, *Partitions*) and their objects. The nearest such relation at or above
  the row is used (a column → its table, a partition → the partition itself). Other
  rows: refused with a status-line hint; the menu item is disabled and left out of the
  context menu (D-049).
- **Query:** `SELECT * FROM schema.name LIMIT 100;` — names quoted with the `pgc-core`
  quoting. A partition in another schema than its parent table uses its own schema.
- **Tab:** a **new query tab bound to the same server and database** with its own
  connection (D-011), the query as unsaved text (closing asks to save, D-019), focus on
  the tab. The query is **executed as soon as the tab's connection is open** (as `F5`,
  with the tab's auto commit / auto rollback); a failed connection is reported in the
  tab as usual and nothing runs. Refused when the server is not connected.

### D-057 — Server dashboard tab
- **Status:** Accepted (like pgAdmin's dashboard; refines D-009, D-014, D-016, D-043)
- **Opening:** *Tools → Server dashboard* and the context menu of server rows,
  database rows and every row inside a database; `Alt+D` (also `Ctrl+D`, D-068) in the
  tree (`dashboard`). Needs a
  connected server. A server row (or a server-level group / object) shows the **whole
  server**; a database or anything inside it shows **that database** (every query is
  filtered by the database name, a bind parameter). Opening it again for the same
  server and database switches to the open tab.
- **A tab, not a dialog:** a dashboard tab (`Dashboard: server` /
  `Dashboard: server · database`) stays open next to the query tabs and keeps
  refreshing; it closes like a query tab (`Ctrl+W`, `×`) and with its server
  (disconnect / delete, D-043).
- **Connection:** its own connection (D-011) to the maintenance database (whole server)
  or to the database, with the server's password. The dashboard's own backend is left
  out of every count and list. A lost connection is shown in the tab; `F5` connects
  again.
- **Refresh:** every **2 s** by default; the next refresh is sent only after the answer
  of the previous one (no pile-up). *Pause / resume* stops and restarts it, *Refresh
  interval* cycles 0.5 → 1 → 2 → 5 → 10 → 30 s, `F5` refreshes at once. Rates are
  computed by pgtc from two samples (server clock), as pgAdmin does.
- **Ideas from pg_activity** (Dalibo) **and pgCenter** (Alexey Lesovsky): the summary
  strip, duration modes and colours, the Blocking and Progress lists, tagging, the xmin
  age and transaction ID columns. Only ideas — the SQL and code are pgtc's own (or
  adapted from pgAdmin), so neither needs a notice.
- **Cheap queries only:** every dashboard query reads the statistics views and functions
  kept in memory (`pg_stat_*`, `pg_locks`, `pg_replication_slots`); none scans a table,
  lists a directory (except `pg_ls_tmpdir`, see below) or takes a lock that could block
  other sessions. A list is read only while it is shown.
- **A failed read of the statistics** (graphs and strip) is shown where the graphs
  are — in the strip's rows when the window has no room for graphs — and leaves the
  list below as it is; the list's own error is shown in the list.
- **Summary strip:** always shown, four text lines between the graphs and the lists:
  - *Global:* server role (primary / standby), uptime, size of the databases and its
    growth per second, cache hit ratio and rollback ratio (both between the last two
    samples), temporary files (count, size);
  - *Sessions:* client backends out of `max_connections`, active, idle, idle in
    transaction, idle in transaction (aborted), waiting for a lock, the oldest open
    transaction, the longest running query (both without WAL senders), the oldest xmin
    (age in transactions) and the PID holding it — the session that holds back vacuum;
  - *Workers:* autovacuum, parallel and logical replication workers out of their
    maximum; deadlocks, recovery conflicts and checksum failures (PostgreSQL 12+) since
    the previous refresh, a value above 0 in `dashboard.very_slow`;
  - *Replication:* WAL senders out of `max_wal_senders`, WAL receivers, replication
    slots out of `max_replication_slots`, the largest standby lag (bytes, primary only;
    needs `pg_read_all_stats`, else `-`), the most WAL kept by one replication slot.
  The session values follow the database filter; workers, problems, replication and
  temporary files are always the whole server. The database size is read at most every **30 s** and on
  `F5` (`pg_database_size` is expensive; databases without `CONNECT` are skipped).
  Temporary files need PostgreSQL 12 and the right to run `pg_ls_tmpdir` (superuser or
  `pg_monitor`), else `-`. On a short window the graphs are dropped first, then the
  strip keeps its lines as long as the list has room.
- **Graphs (top):** five boxes — *Sessions* (total / active / idle, client backends),
  *Transactions per second* (total / commits / rollbacks), *Tuples in* (inserts /
  updates / deletes per s), *Tuples out* (fetched / returned per s), *Block I/O* (reads
  / hits per s). Each box: title, a sparkline of its total over the last samples (newest
  right), current values as numbers. Five boxes in a row on wide windows, else 3 + 2.
- **Lists (bottom):** sub-tabs *Sessions · Blocking · Progress · Locks · Prepared
  transactions · Configuration* in the result grid (D-041). Sessions: PID, database,
  user, application, client, state, wait event, blocked by, duration, xmin age
  (`age(backend_xmin)`, transactions), transaction ID (`backend_xid`: empty = the
  transaction has written nothing, so terminating it is cheap), leader PID
  (PostgreSQL 13+), query ID (PostgreSQL 14+), backend start, transaction start, query
  start, backend type, query. *Hide idle sessions* toggles sessions in state `idle`.
  The cursor stays on the same row (first column) across refreshes. `Enter` shows the
  whole row in a scrolling window; the session's query is in the statement pane below
  the list (D-059).
- **Duration** (Sessions): *Duration mode* cycles **query → transaction → backend**
  (time since `query_start` of non-idle sessions / `xact_start` / `backend_start`); the
  column title names the mode. Sessions are ordered by the duration, longest first
  (no duration last, then by PID); parallel workers follow their leader. In the query and
  transaction modes a duration from **1 s** is in the theme role `dashboard.slow`, from
  **10 s** in `dashboard.very_slow`.
- **Row colours** (Sessions): state *idle in transaction* (and *aborted*) in
  `dashboard.idle_in_transaction`; sessions that block others in `dashboard.blocking`,
  blocked sessions in `dashboard.blocked` (the whole row; the row colour wins over the
  cell colours); tagged sessions in `dashboard.tagged` (wins over everything).
- **Blocking list:** one row per blocker and blocked session (`pg_blocking_pids`):
  blocker PID, database, user, state, transaction time, blocked PID, blocked user, lock
  type, mode and relation of the lock the blocked session waits for, waiting for,
  blocker's query, blocked query; longest wait first. The statement pane shows the
  blocker's query; cancel / terminate act on the blocker.
- **Progress list:** running maintenance commands from `pg_stat_progress_*`: VACUUM
  (also autovacuum), and by server version CLUSTER / VACUUM FULL and CREATE INDEX /
  REINDEX (12+), ANALYZE and base backups (13+), COPY (14+). Columns: PID, database,
  user, command, relation, phase, done % and done (`12,000 / 50,000 blocks`; COPY and base
  backups in bytes; empty % when the total is unknown), running for, query; longest
  running first. The statement pane shows the query; cancel / terminate act on the row.
- **Cancel / terminate** (Sessions, Blocking and Progress lists): *Cancel query*
  (`pg_cancel_backend`) and *Terminate session* (`pg_terminate_backend`) of the row under
  the cursor, each after a Yes / No question naming the PID, user and database; the PID
  is a bind parameter. The result (or the server's error, e.g. missing permission) is
  reported in the status line / an error dialog.
- **Tagging** (Sessions, as mc's file tagging): `Insert` tags / untags the session under
  the cursor and moves down; `Esc` clears the tags. With tagged sessions, cancel /
  terminate act on all of them after one question naming how many; tags of ended
  sessions are dropped at the next refresh.
- **SQL:** `sql/dashboard/` (versioned, D-010), adapted from pgAdmin's dashboard
  queries (copyright notice kept); all columns as text.
- **Keys** (`[dashboard]` context, D-016): `F5` refresh now, `Ctrl+P` pause / resume,
  `Ctrl+T` refresh interval, `Alt+T` duration mode, `Alt+I` hide idle sessions,
  `Ctrl+PgDn` / `Ctrl+PgUp` (`Alt+PgDn` / `Alt+PgUp`) next / previous list,
  `Alt+Shift+C` cancel query, `F8` terminate session, `Insert` tag session, `Esc` clear
  tags, `Enter` show row, `Ctrl+C` copy, arrows / `PgUp` / `PgDn` / `Home` / `End` in
  the list. Commands also in the tab's context menu (`F2`).
- **Colours:** theme roles `dashboard.graph` (sparklines), `dashboard.blocked`,
  `dashboard.blocking`, `dashboard.slow`, `dashboard.very_slow`,
  `dashboard.idle_in_transaction`, `dashboard.tagged`.
- **Later:** pgAdmin's system statistics (`system_stats` extension), replication, logs.

### D-058 — SQL profiler tab (statements from the server log)
- **Status:** Accepted (like SQL Server Profiler; refines D-009, D-014, D-016, D-043)
- **Why the log:** PostgreSQL has no trace interface; the only place where it records
  *every* statement is the server log. pgtc reads the log **through its connection**
  (server functions `pg_current_logfile`, `pg_stat_file`, `pg_read_binary_file`) — no
  file access, works over SSH. No sampling of `pg_stat_activity` (it misses short
  statements).
- **Opening:** *Tools → SQL profiler* and the context menu of server and database rows
  and `Alt+P` (also `Ctrl+P`, D-068) in the tree (`sql_profiler`; elsewhere `Ctrl+P`
  keeps its meaning —
  PL/pgSQL mode, pause); needs a connected server. One profiler tab per
  server (`Profiler: server`), with **its own connection** to the maintenance database;
  opened from a database row, its database filter is filled in. Opening it again
  switches to the open tab. Closes like a query tab and with its server (D-043).
- **Start** (`F5`): pgtc reads `logging_collector`, `log_destination`,
  `log_min_duration_statement`, the current log files and the user's rights.
  - `logging_collector` off: only a message — turning it on needs a server restart;
    pgtc does not change it.
  - A machine-readable log is needed: **jsonlog** (PostgreSQL 15+) or **csvlog**; one
    already in `log_destination` is used (jsonlog first).
  - The needed changes are listed in a **Yes / No question**: `log_min_duration_statement
    = 0` (every statement, with its duration) and, if missing, `jsonlog` (15+) / `csvlog`
    added to `log_destination`; applied with `ALTER SYSTEM` + `pg_reload_conf()`, no
    restart. The question also says that the settings stay changed if pgtc ends without
    Stop (crash, killed). Nothing to change: no question. Missing rights (superuser, or
    `pg_read_server_files` and `ALTER SYSTEM` rights): an error naming them.
  - Only statements logged **after Start** are shown (reading starts at the end of the
    current log file).
- **Stop** (`F5` again), closing the tab, disconnecting the server, quitting pgtc: the
  changed settings are **put back** — a value that came from `postgresql.auto.conf` is
  set again with `ALTER SYSTEM SET`, any other with `ALTER SYSTEM RESET` — and the
  configuration reloaded. A value that is this session's only (`ALTER ROLE` /
  `ALTER DATABASE … SET`) is not the server's: it is never written back as the
  server's value (Stop resets), and Start sets `log_min_duration_statement` for the
  server even when this session has `0` already. Quitting waits for that (status line *Restoring logging
  settings…*); a lost connection cannot restore and is reported.
- **Reading:** once a second, the new part of the current log file (at most 1 MB per
  read, as hex); a partial last line waits for the next read; a new log file (rotation)
  is followed after the rest of the old one is read. The profiler's own statements are
  left out (its backend PID).
- **Entries:** *statement* / *execute* log lines (`duration: … ms  statement: …`) and
  **errors** (`ERROR` / `FATAL` with their statement); the separate *parse* / *bind*
  lines of the extended protocol are left out. Columns: time, duration (ms), PID, user,
  database, statement, detail (parameters of prepared statements / error message),
  kind, application, client — the statement early, so it is visible in a narrow pane;
  errors in the error colour. Statement text and kinds are recognised in English
  server messages (`lc_messages`); in other languages every duration line is shown with
  its message as it is.
- **Grid:** the result grid (D-041); newest at the bottom, the cursor follows new rows
  while it is on the last row; at most 100,000 entries (the oldest are dropped).
  `Enter` shows the whole entry in a scrolling window; the statement is in the
  statement pane below the list (D-059).
- **Filters** (`Ctrl+F` dialog, shown above the grid): user, database, PID,
  application, text in the statement (contains, case-insensitive); empty = all. Applied
  by pgtc to the read entries, so changing them also filters what is already shown.
- **Other keys** (`[profiler]` context, D-016): `F5` start / stop, `Ctrl+P` pause / resume
  the display (reading continues after the pause from where it stopped), `Ctrl+L` clear,
  `Ctrl+Q` execution plan of the entry's statement (D-075), `F2` context menu, `Ctrl+C` / `Ctrl+A` copy, arrows / `PgUp` / `PgDn` / `Home` / `End`.
- **Tab status:** `server · user@database`, then *Stopped* / *Running – jsonlog* /
  *Paused*, entries shown / read.
- **SQL:** `sql/profiler/` (versioned, D-010), parts adapted from pgAdmin's dashboard log
  queries (copyright notice kept). `ALTER SYSTEM` cannot take bind parameters: its values
  are the server's own setting values, quoted with the `pgc-core` quoting.
- **Later:** export of the entries (D-042), statements inside functions (`auto_explain`
  / `pgaudit`), managed services' log APIs.
- **Settings left changed:** when Start changes logging settings, pgtc records it in
  `<data>/profiler_restore.toml`: server host and port, the time, and for each setting
  what was set and how to put it back. The entry is removed when the settings are
  restored. No passwords are stored.
  - When a server with an entry connects in the tree, pgtc reads the current values.
    If they are no longer what the profiler set, the entry is dropped silently.
  - If they are still changed, pgtc asks: *pgtc ended without putting back these
    logging settings on <server> (changed <date>): … Put them back now?* — **Yes** runs
    the restore and a configuration reload on that connection; **Not now** asks again
    at the next connect; **Forget** removes the entry.
  - A failed restore (no rights, connection lost) keeps the entry, so the question
    comes again. This also covers a restore that failed on Stop or on quit, and a
    profiler tab closed while its connection was busy.
  - The entry is matched by host and port; one for a server that is no longer saved
    stays in the file (the dialog names the file).

### D-059 — Statement pane in the dashboard and profiler tabs
- **Status:** Accepted (refines D-019, D-049, D-057, D-058)
- **Pane:** below the list, a **read-only SQL editor** (the `pgc-editor` control of the
  object view, D-038) with highlighting, line numbers, selection, `Ctrl+C`, find and
  scrolling. It shows the statement of the row under the list cursor and changes with
  it. Dashboard: only for the Sessions list (the query of the session) and the Blocking
  list (the blocker's query) and the Progress list; profiler: every entry.
- **Parameters and errors** as SQL comments at the top, so they are copied with the
  statement: `-- parameters: $1 = '5', …` (prepared statements), `-- ERROR: message`
  (errors); multi-line texts get `-- ` on every line.
- **Focus:** list ↔ pane with `Alt+Up` / `Alt+Down` (D-060), `F6` / `Ctrl+Tab` tree ↔
  right frame (D-032); opening the tab or
  clicking its label focuses the list. The list keeps its `[dashboard]` /
  `[profiler]` keys, the pane has the `[editor]` keys (`Ctrl+F` there is Find).
- **Split** as the query tab's editor / results (D-019): drag the separator row with
  the mouse, `Alt+Shift+Up` / `Alt+Shift+Down` make the pane smaller / larger, `Ctrl+R`
  shows / hides it; about a third of the tab at first.
- **`Ctrl+E` — Edit in new query tab** (list and pane, D-049): the pane's text (with its
  comments) in a new query tab bound to the tab's server and **the row's database**, as
  unsaved text. A row without a database (background processes) is refused with a
  status-line hint.

### D-060 — Direct keys for the frames
- **Status:** Accepted (refines D-016, D-032, D-041, D-059)
- **Keys** (`[global]`, so they work from every frame; second keys only where the
  terminal reports them — Windows console, kitty keyboard protocol; D-053):

  | Key | Second key | Action |
  |---|---|---|
  | `Alt+1` | `Ctrl+1` | Focus the object tree (`focus_tree`) |
  | `Alt+2` | `Ctrl+2` | Focus the right frame (`focus_right`) — the part last focused in that tab, at first the upper part |
  | `Alt+Left` / `Alt+Right` | — | The tabs nearest to the focus, to the left / right (below) |
  | `Alt+Down` | `Ctrl+Shift+Down` | Lower part of the right frame (`focus_lower`): query editor → results / messages; dashboard / profiler list → statement pane |
  | `Alt+Up` | `Ctrl+Shift+Up` | Upper part of the right frame (`focus_upper`) |

- **Lower part:** `Alt+Down` shows a hidden results pane / statement pane first; it keeps
  the lower view that is shown (Results or Messages; `Alt+M` switches). Tabs without a
  lower part (default and object tabs, dashboard lists other than Sessions) stay on the
  upper part. In the tree, `Alt+Up` / `Alt+Down` move to the right frame's part.
- **`Alt+Left` / `Alt+Right` switch the tabs nearest to the focus:**
  - results / messages of a query tab: the result sets and Messages, in the order
    result set 1 → 2 → … → Messages → 1 (and backwards; `prev_result_tab` /
    `next_result_tab` in `[results]`); without a result set the (empty) Results view
    and Messages; `Ctrl+PgUp` / `PgDn` still switch result sets;
  - the dashboard list: its lists Sessions · Locks · Prepared · Configuration
    (`prev_list` / `next_list` in `[dashboard]`);
  - everywhere else in the right frame (editor, object view, statement pane, profiler
    list): the main tabs. From the results or the dashboard list the main tabs are
    reached with `Alt+Up` (or the pane) first;
  - the object tree has no tabs, so they **do nothing** there (switching the main tabs
    from the tree would change the right frame while the focus stays in the tree);
    Window → Next / Previous tab still work. The global `next_tab` / `prev_tab` keys
    are not used in the tree; only a `[tree]` binding of its own would be.
- `Ctrl+Shift+Left` / `Right` stay word selection in the editor. `F6` / `Ctrl+Tab`
  switch **only** between the object tree and the right frame (to the part last used
  there, as `Alt+2`); they never go through the parts of the right frame, which differ
  by tab type. `Alt+digit` is one key event, so it does not clash with
  `Esc` + digit for F-keys (D-032).

### D-061 — Patched crossterm for ESC-prefixed Alt keys
- **Status:** Accepted (refines D-016, D-040)
- PuTTY (and other terminals in their default setting) send Alt+<key> as `ESC`
  followed by the key's own sequence, e.g. Alt+Up = `ESC ESC [ A`. crossterm 0.29's
  Unix parser turns `ESC ESC` into a lone Esc and the rest into typed characters, so
  Alt+arrows (D-060) did not work over PuTTY.
- A copy of crossterm 0.29.0 (MIT) lives in `vendor/crossterm` and is used through
  `[patch.crates-io]` (as D-040); the change is marked `pgtc patch`: `ESC` followed by
  an escape sequence (`ESC [`, `ESC O`) is that key with **Alt** added (Alt+arrows,
  Alt+Home / End / PgUp / PgDn, Alt+F-keys, combined with Ctrl / Shift where sent).
  `ESC ESC` alone is still one Esc. Windows input is not affected.
- README notes the PuTTY alternative: Terminal → Keyboard → arrow keys with modifiers
  in xterm style (PuTTY 0.77+) also makes Alt+arrows work without the patch.
- If upstream handles this, the patch is dropped.

### D-062 — Database statistics tab
- **Status:** Accepted (refines D-009, D-016, D-043, D-049; framed like D-057)
- **Opening:** *Database statistics* in the context menu of **database rows only**
  (D-049) and `Alt+I` in the tree on a database row (`db_stats`). Needs a connected
  server. Opening it again for the same database switches to the open tab.
  (`Ctrl+I` was not taken: most terminals send it as `Tab`; `Alt+S` is quick search.)
- **A tab like the dashboard:** `Stats: server · database`; it closes like a query tab
  (`Ctrl+W`, `×`) and with its server (D-043).
- **Connection:** its own connection to that database (as D-057), so the size can
  always be read; a lost connection is shown in the tab, `F5` connects again.
- **Refresh only on `F5`** — no timer. The tab status shows when the values were read
  (server clock).
- **Top: summary boxes** (title, current value): *Size*, *Connections* (backends /
  connection limit), *Cache hit ratio*, *Transactions* (committed / rolled back),
  *XID age* (`age(datfrozenxid)`).
- **Bottom: Group / Statistic / Value** list in the result grid (D-041), one row per
  statistic, groups in this order: *Database* (size, backends, connection limit, XID
  and multixact ID age, stats reset), *Transactions* (+ deadlocks), *Block I/O* (reads,
  hits, cache hit ratio, read / write time), *Tuples*, *Temporary files*, *Sessions*
  (14+), *Checksums* (12+), *Parallel workers* (18+), *Recovery conflicts*
  (`pg_stat_database_conflicts`, logical slot 16+). Version differences through the
  feature table (D-011). Counts with thousands separators, sizes readable plus bytes,
  times in ms / s / min / h.
- **SQL:** `sql/db_stats/` (versioned, D-010), partly adapted from pgAdmin's
  `databases/sql/default/stats.sql` (copyright notice kept); reads the connected
  database (`current_database()`), no SQL text from the user; all columns as text.
- **Keys** (`[db_stats]` context, D-016): `F5` refresh, `F2` context menu, `Ctrl+C`
  copy, `Ctrl+A` select all, arrows / `PgUp` / `PgDn` / `Home` / `End` in the list.

### D-026 — Scope of the first alpha
- **Status:** Accepted
- **All features described in this document go into the first alpha.**
  Items explicitly marked "later" / "possible later" (e.g. modifying objects from the
  object view, tree-sitter, PL/pgSQL mode returning result sets) and deferred decisions
  (D-024) are not part of it.
- Implementation order and implementation guidelines are kept in **`CLAUDE.md`**, not in
  this document.

### D-063 — No icons, no key-hint bar; `F1` shows the keys that work now
- **Status:** Accepted (withdraws D-005; changes D-009, D-014, D-016)
- **Rationale:** in use, two features had no real value. Icons (D-005) only decorated.
  The key-hint bar took a screen row and still could not list all keys.
- **Icons removed:** no icon glyphs anywhere, no icons setting, no Nerd Font (D-005).
- **Key-hint bar removed:** the screen is menu bar, the two windows, and **one bottom
  row: the window status line** (messages such as *Saved …*, *Disconnected*, the `Esc`
  digit prompt, D-043). It is drawn in the colour the bar had — theme role
  **`status.window`** (replaces `fkeybar.number` / `fkeybar.label`; `status.normal`
  stays the tab status row). The windows get the freed row. There is nothing to click
  in the bottom row any more.
- **`F1` — keys available now:** a Help window (scrolling text, Close) titled *Keys
  available now*, listing **only the keys that do something in the current state**:
  - first the keys of the **focused frame** under its name — *Object tree*, *Query
    editor*, *Object view*, *Statement pane*, *Results*, *Messages*, *Server
    dashboard*, *SQL profiler*, *Database statistics*; with a dialog open: *Dialogs
    and lists*;
  - then **Everywhere**: the global keys that reach their command here (a key the
    frame uses for something else is not repeated; in a dialog only `F1`);
  - then **Other keys**: `Esc` + digit, and `F9` + letter (in a dialog: `Alt` +
    letter);
  - a last line pointing to Help → Keyboard shortcuts.
  - A key is left out when its command cannot run now: commands with a menu item
    follow the menu's enabled state (e.g. *Execute* only in an idle query tab, *Cancel*
    only while a query runs, *Refresh* only on a connected server, *Close tab* not on
    the default tab); editing keys (cut, paste, undo, indent, …) only in an editable
    editor; tree keys only when the tree has rows; `F8` only on a server row; `Enter`
    in Messages only on an error with a line to jump to. A frame with no working key
    has no section.
  - Keys and descriptions come from the active keymap, as in the full list. `F1` does
    not open a second window over a Help window.
- **Help → Keyboard shortcuts** is unchanged: every bound key, grouped by context,
  opened at the top (D-014).

### D-064 — Save, Save as, and the file name above the editor
- **Status:** Accepted (refines D-014, D-041, D-043, D-049)
- **Save SQL file** (`save_file`, `Ctrl+S` in `[editor]` and `[results]`; File menu):
  a query tab that has a file (opened from it or saved to it) is written to that file
  at once — no dialog, no overwrite question; the window status line says *Saved …*.
  A tab without a file does Save as. In the tree `Ctrl+S` stays quick search.
- **Save SQL file as…** (`save_file_as`, File menu, no default key): always the file
  dialog (D-041), opened in the folder of the tab's file with its name filled in (a
  tab without a file: the dialogs' folder and `query.sql`); asks before overwriting
  an existing file. Afterwards the tab belongs to the new file.
- **Line ends:** the editor's text has LF line ends only. A file is read with CR LF
  and lone CR turned into LF (as pasted text is); a file that had CR LF is written
  with CR LF again, Save as included; a new text is written with LF. No other
  character breaks a line in the editor (form feed, U+2028, …).
- **File name:** a query tab with a file shows its full path in a **file bar**: one
  full-width row right above the editor, coloured like an inactive tab
  (`tabs.inactive`); never in the tab label. A path that does not fit is shortened
  from the left (`…\work\report.sql`). While the text has unsaved changes the bar
  shows ` *` after the path (`F:\work\report.sql *`). A tab without a file has no bar
  (the editor gets the row).
- **Tab status row** (D-043): one full-width bar in the status colour, no gap between
  its left and right parts.


### D-065 — Key lists in groups; `Ctrl+Y` deletes the line
- **Status:** Accepted (refines D-015, D-016, D-053, D-063)
- **Groups:** every command belongs to one group, set with it in the `commands!` table
  (`keymap.rs`), so a new command cannot land in a random place. Order: *General*,
  *Actions*, *File*, *Moving*, *Selecting*, *Editing*, *Clipboard and undo*, *Find*,
  *Results*, *Windows and tabs*. Inside a group the commands keep the table's order.
- **`F1` and Help → Keyboard shortcuts:** each frame's keys are listed group by group;
  a section with more than 8 keys and more than one group shows the group names as
  subheadings (indented under the frame's name), smaller sections are only ordered.
- **Delete line** (`delete_line`, `Ctrl+Y` in `[editor]`): deletes the cursor's line,
  with a selection every line the selection touches; one undo step; the clipboard is
  not touched (as mc); nothing in read-only views.
- **Redo:** `Ctrl+Shift+Z` and **`Alt+Shift+Z`** (works in terminals that send
  `Ctrl+Shift+Z` as `Ctrl+Z`); `Ctrl+Y` is no longer redo.


### D-066 — Results bar: Messages, then the result sets
- **Status:** Accepted (changes D-019, D-041, D-060)
- **Tabs:** the results bar of a query tab has **`Messages (n)` first, always at the
  same place**, followed by **one tab per result set** (`1: …`, `2: …`); there is no
  separate *Results* tab and the result-set tabs never disappear when Messages is
  selected. Without a result set
  (new tab, connecting, a run without rows) only *Messages* is there and shown —
  *Connecting…*, *Connected to …* as today.
- **After a run:** the first result set is shown as soon as it arrives; a run without
  any result set ends on Messages. On an error the Messages tab is shown (D-019); the
  result sets of the statements before stay as tabs.
- **Keys:** `Alt+Left` / `Alt+Right` in the results (D-060) go through the tabs in
  this order (Messages first); `Ctrl+PgUp` / `Ctrl+PgDn` (D-053) through the result
  sets; `Alt+M` switches between the shown result set and Messages; a click selects a
  tab.


### D-067 — Double click in dialog lists
- **Status:** Accepted (refines D-016, D-032, D-041)
- A **double click on a row of a dialog list** selects it and acts as `Enter` (the
  dialog's default button): in the open / save file dialogs a folder opens, a file is
  chosen; in other dialogs with a list the same as `Enter` there.
- Terminals report single clicks only: two left clicks **on the same cell within
  500 ms** are a double click; a third click starts a new pair.


### D-068 — Alt keys for the tabs opened from the tree
- **Status:** Accepted (refines D-057, D-058, D-062)
- The tree opens its tabs with `Alt` + letter, like database statistics (`Alt+I`) and
  quick search (`Alt+S`): **server dashboard `Alt+D`**, **SQL profiler `Alt+P`**.
- `Ctrl+D` / `Ctrl+P` stay as second keys (macOS Terminal / iTerm2 without *Use
  Option as Meta key*; habit). `Ctrl+P` keeps its meaning outside the tree (PL/pgSQL
  mode, pause). No `Ctrl+I` for statistics: most terminals send it as `Tab`.
- `F1` and Help → Keyboard shortcuts show the keys from the keymap.

### D-069 — Window position on Windows
- **Status:** Accepted (refines D-003, D-007, D-028)
- **Only on Windows, only for pgtc's own console window:** pgtc started from Explorer,
  a shortcut or Win+R gets a new console window. pgtc is then the only process on the
  console (`GetConsoleProcessList`). Started from cmd, PowerShell or over SSH, other
  processes share the console and pgtc **never moves a terminal the user opened**.
- **Classic console (conhost) only:** in Windows Terminal (`WT_SESSION` set, e.g.
  Windows 11 with WT as default terminal) a program cannot place the window — nothing
  is done. Linux and macOS: nothing.
- **Saved:** the window placement (`GetWindowPlacement`): the normal (restored)
  rectangle and whether the window is **maximized**. Saved on exit and when the window
  is closed with its close button (console close handler, `CTRL_CLOSE_EVENT`).
  Minimized is saved as the normal placement.
- **Restored** at startup before the TUI starts (`SetWindowPlacement`, maximized again
  if it was). A rectangle on no current monitor is skipped (Windows' default place).
- **Always on** — no setting.
- **File:** `window.toml` in the data dir (D-028) — state, not a setting, so not in
  `settings.toml`. Missing or unreadable file: Windows' default place.
- **Crate:** `windows-sys` (MIT / Apache-2.0), Windows-only dependency of the `pgtc`
  binary.

### D-070 — File dialogs: paths, places, drives
- **Status:** Accepted (refines D-039, D-041, D-042, D-048, D-067)
- Applies to every file dialog (Open / Save SQL file, Export result, Export / Load
  database definition); the mc look stays.
- **Name or path:** the input (label *Name or path*) takes a file name or a path:
  absolute (`D:\work`, `\server\share\x`, `/etc`), relative (`sub/dir`, `../other`),
  `~` and `~/…` for the home folder on all platforms; on Windows a drive letter alone
  (`D:`) means the root of the drive (`D:\`). `..` and `.` are resolved in the shown
  path. A folder becomes the dialog's folder; a file is opened / saved; a path in a
  folder that does not exist is an error and the dialog stays open.
- **Places (as mc / Far's drive menu):** a *Places* button (`Alt+P`) shows the places
  in the dialog's listing instead of a folder (*Folder:* line *Places*); `Enter` /
  double click opens one, `..` goes back to the folder. Order: home folder (`~`), the
  folder of the current tab's file (if any), then by platform:
  - **Windows:** every drive with its volume label (`C:\  System`); drives from
    `GetLogicalDrives`, labels only for local drives (network drives: *Network*,
    CD/DVD: *CD/DVD*), so a disconnected drive does not stop the dialog.
  - **Linux:** `/`, then the folders in `/media/<user>`, `/run/media/<user>` and
    `/mnt`.
  - **macOS:** `/`, then the volumes in `/Volumes`.
- **`..` at the top of a drive** (Windows, also UNC shares) shows the places; `/` on
  Linux / macOS has no `..`.
- **Native separators:** the *Folder:* line and folder entries in the listing use `\`
  on Windows, `/` elsewhere.
- **Start folder:** the user's documents folder — Windows: the *Documents* known
  folder (`SHGetKnownFolderPath`, follows a moved or OneDrive Documents); Linux:
  `XDG_DOCUMENTS_DIR` from `~/.config/user-dirs.dirs`; macOS: `~/Documents`. A
  missing folder falls back to the home folder, then to the current directory. Not
  the current directory of the shell pgtc was started from.
- The folder is remembered only while pgtc runs (not saved).
- Closing a file dialog without a choice (`Esc` or the *Cancel* button) leaves the
  places: the next file dialog shows the folder again.
- The place lists are computed in `pgc-core` (D-039); `windows-sys` becomes a
  Windows-only dependency of `pgc-core` too (D-069).

### D-071 — Closing a tab's connection
- **Status:** Accepted (refines D-011, D-019, D-041, D-043)
- When a tab with its own connection closes (query, dashboard, profiler, statistics),
  pgtc ends the session properly instead of dropping the socket, so the server log has
  no "unexpected EOF on client connection" line.
- **Idle, in a transaction, or with a paused result:** the connection is closed with
  PostgreSQL's Terminate message. An open transaction is rolled back by the server, as
  before.
- **A statement is running:** pgtc sends a cancel request first, then closes.
- The tab disappears at once; the UI never waits (D-006). If the session has not ended
  after 3 seconds, the connection is dropped.
- *Close connection* after a cancel request without reaction (D-041) still drops the
  connection at once.
- **Quitting:** every open connection is ended the same way; pgtc waits up to 1 second
  for them (the terminal is restored first), then exits.

### D-072 — File work in the background
- **Status:** Accepted (refines D-006, D-041, D-048, D-064)
- Reading and writing files never blocks the UI (as D-006 for the database). The work
  runs in a background task and its result arrives as a message, like database events.
- **Open SQL file:** the status line shows *Opening …*; the query tab appears when the
  file is read. An unreadable or non-UTF-8 file gives the same error dialog as before.
- **Save / Save as:** the text is taken at the moment of saving and written in the
  background (*Saving …*). The tab may be edited meanwhile; it loses its "modified"
  mark only if the text did not change since. A second save of the same tab waits for
  the first.
- **Closing a tab or quitting after "Save changes? Yes":** continues when the save has
  succeeded; a failed save stops it.
- **Export / load database definition:** reading and parsing the `.pgdef`, writing it,
  and building the sync script run in the background (*Comparing …*).
- Not moved: `settings.toml`, `.pgpass`, `keymap.toml`, the templates folder and the
  profiler's restore file (small, local files).
- **File dialogs (D-070):** a dialog opens at once with the row *Reading…*; the
  listing of the folder, or the places (drives, volumes), fills in when it is read. A
  chosen or typed path is checked in the background too (is it a folder, does its
  folder exist, is there a file already): the dialog stays until the answer is there,
  then it shows the folder, the error, or goes on with the file. An answer for a
  dialog that was closed meanwhile is ignored.

### D-073 — AI assistant (`F8`): SQL from a prompt into the editor
- **Status:** Accepted (refines D-006, D-014, D-016, D-035, D-046)
- **Purpose:** the user describes what is needed (a SELECT, a procedure, …); an AI
  model writes the SQL from the database structure and the editor text. The answer
  **always goes into the SQL editor and is never run** — the user reviews and
  executes it (as generate commands and templates, D-046, D-054).
- **Providers — two protocols, presets only fill in defaults:**
  - *OpenAI-compatible* (`POST {base_url}/chat/completions`,
    `Authorization: Bearer`): OpenAI, xAI Grok, Mistral, DeepSeek, Groq, OpenRouter,
    Google Gemini (its OpenAI-compatible endpoint), and local servers (Ollama,
    LM Studio, vLLM, llama.cpp).
  - *Anthropic* (`POST {base_url}/v1/messages`, `x-api-key`, `anthropic-version`).
  - Presets: Claude, OpenAI, Grok, Gemini, Ollama (local) — they set the protocol,
    base URL and a suggested model; every field stays editable, so a new provider
    that speaks one of the protocols needs no code change. Azure OpenAI is *later*.
  - HTTP through `reqwest` with rustls + `serde` (no provider SDKs, D-017). The
    request runs in a tokio task; the UI never waits for it (D-006). Proxies from
    the environment and the system settings are used; the key's header is marked
    sensitive.
  - Anthropic: the system prompt (instructions and structure) is sent with
    `cache_control`, so repeated questions with the same scope use the prompt cache.
- **Setup:** *Settings → AI…* — its own dialog (the Settings dialog must fit 24
  rows, D-051): Enabled, preset, protocol, base URL, model, effort, API key.
  Stored in `settings.toml` under `[ai]` — **never the key itself**; the preset is
  not stored (the dialog shows the one the saved protocol and base URL belong to).
  - **API key:** typed into the dialog (masked) and kept in its own key file
    `ai_key` in pgtc's config folder (path from `pgc-core`, written with
    `atomic_write`, owner-only permissions where the OS supports them, like
    `.pgpass`) — not in `settings.toml`, which users copy and show. No environment
    variables. A saved key shows as `********`: left as it is, it stays; the first
    change (typing or pasting anywhere in it, Backspace, Delete) takes the stars
    away, what is typed is the new key; emptied, the file is removed. The saved key
    belongs to the saved base URL: with another URL in the dialog (a preset, or
    typed) the stars are taken away — the key is not sent to that provider, and OK
    saves "no key" unless one is typed — and they are back when the URL is the
    saved one again. No key (empty): nothing is sent
    (local servers); a service that needs one answers with its own error. The key
    is never written to the log.
  - AI counts as *set up* when it is enabled and base URL and model are filled.
  - **Model and effort** are set here as the defaults and can be changed for one
    request in the `F8` dialog, which opens with the values of the settings.
    - *Model:* a combo with the provider's models, **read from the provider** by
      the settings dialog (`GET {base_url}/v1/models` for Anthropic,
      `GET {base_url}/models` for OpenAI-compatible; with the dialog's URL and
      key): when the dialog opens, and when the preset, protocol, URL or key have
      changed (after the URL / key field is left). No built-in list. Shown by the
      name for people where the provider gives one (Anthropic's `display_name`),
      newest first where it gives a date, else by id. Until a list is read: a hint;
      a line below says how many were read or why not. Last entry **Other…**: a
      name typed by hand (services without a list). OK saves the list with the
      chosen model (`[[ai.models]]`: `id`, `name`).
    - The `F8` dialog's model combo offers **only the saved list** (and the
      settings' model, when it was typed by hand) — it reads nothing from the
      network.
    - *Effort:* Default (nothing is sent: the model's own default), Low, Medium,
      High, Extra high, Max. Anthropic: `output_config.effort`; OpenAI-compatible:
      `reasoning_effort` (Extra high and Max are sent as `high`). A model that does
      not take the setting answers with its own error.
    - Anthropic answers are limited to 16,000 tokens (thinking counts in it).
- **Opening:** `F8` (`ask_ai` in the keymap, `Esc 8`) in a query tab's editor and
  results (contexts `[editor]`, `[results]`), and *Tools → Ask AI…*. In the tree
  `F8` stays Delete connection, on the dashboard Terminate session (D-035, D-057).
  It works only when AI is set up **and** the query tab is connected to a database;
  otherwise the status line says why (*AI is not set up (Settings → AI…)*,
  *Connect the query tab first*, *AI is not allowed for this connection*); also
  refused while the tab runs a query, has a paused result or an export (reading the
  structure would end them, as for the generate commands, D-054). Its
  "works now" rule goes into `app/key_help.rs` (D-063).
- **Per-connection opt-out:** the connection dialog gets **AI not allowed**
  (default off), e.g. for production servers (D-035). Such a tab cannot use `F8`.
- **What is sent** — structure and the editor text, **never table data**:
  - the server version (so the SQL fits the server);
  - the database structure in compact text, not full DDL: tables, views and foreign
    tables with columns, types, NOT NULL, defaults, identity and generated columns
    (as `GENERATED …`), primary / unique / foreign keys and checks; the comments
    (`COMMENT ON`) of relations, columns and routines, each as one line of at most
    200 characters;
    function and procedure signatures; enum types; system schemas left out. Read
    through the query tab's connection with catalog SQL (`sql/ai/`);
  - the current editor text, if not empty; a selection is marked, so the model knows
    which part is meant. Text above 50,000 characters: only the part around the
    cursor is sent, and the dialog says so;
  - the user's prompt, with a fixed system prompt (PostgreSQL SQL only, answer with
    SQL only, explanations as `--` comments).
- **Dialog:** a multi-line prompt box (wraps at word ends; `Enter` is a new line,
  `Tab` leaves it, `Ctrl+Enter` / `Alt+S` send); scope *Whole database* (default) / *Schema …*
  (combo); model and effort (combos, from the settings, for this request only); a line *sends about N tokens to <host>* (the size of the whole request
  — instructions, structure, editor text, prompt — four characters a token; follows
  the scope and the prompt); Send / Cancel. A structure that could not be read:
  Send shows the error. Above 100,000 tokens the note line warns (*Large request …
  Try one schema as scope*); the request is still sent. `↑` / `↓` in the prompt box
  move by the rows as shown. A prompt that was not sent (`Esc`, Cancel) is in the box
  again in the next dialog. The prompts of the session are
  remembered (`↑` / `↓` in an empty box, like the `F4` history, D-054).
- **Autocomplete in the prompt box** (D-052's list, from the structure read for the
  dialog — no extra queries): opened by `Ctrl+Space` / `Alt+/` and after a typed
  `.`, never by itself while typing words. Without a qualifier: schemas and every
  table, view, materialized / foreign table, function, procedure and enum type, found
  by its own name and inserted **schema-qualified**; after `schema.`: the objects of
  that schema (name only); after `schema.table.` or `table.` (a name only one schema
  has): the columns. Quoted only when needed. The list does not follow the scope.
  `↑` / `↓` choose, typing filters, `Enter` / `Tab` take the entry, `Esc` closes only
  the list; *loading…* until the structure is there. In a list that opened after a
  `.` and was not used yet (no arrow key, no letter), `Enter` is a new line — the
  sentence may have ended with a name; `Tab` takes the entry.
- **While waiting:** the status line shows *Asking AI …*; `Esc` cancels the request
  (when no dialog, menu, template form or quick search is open — those take it).
  An error (HTTP status, provider message, no answer) is shown in an error dialog;
  the editor is not changed.
- **Progress in the tab's Messages** (the status line stays as it is; Messages is
  not switched to): the answer is received as a stream (`"stream": true`, server-
  sent events), and the tab's Messages get a line for each step — the request
  (model, effort, size, host), *thinking…*, the model's **thinking summaries** as
  they arrive (Anthropic: `thinking: {type: "adaptive", display: "summarized"}`;
  a model that does not take it is asked again without; OpenAI-compatible:
  `reasoning_content` where a service sends it), *writing the answer…*, the tokens
  sent (and how many came from the prompt cache) and received, and the end with the
  time — or the error, or that it was cancelled. The SQL still goes into the editor
  only when it is complete.
- **Where the answer goes:** to the place the request was sent from — the selection
  and cursor of then, whatever is selected when it arrives (the editor stays usable
  while a request runs). When the text was edited meanwhile, the selection that was
  sent is looked for: at its old place, else at the one place its text is found. If
  it cannot be found (its text was changed), or no selection was sent and the text
  was edited, the answer goes in at the cursor, replaces nothing, and the status
  line says so.
- **The answer:** code fences (```` ``` ````) are removed; the SQL replaces the
  selection, or is inserted at the cursor when there is none (on a line of its own),
  with the prompt above it as `--` comment lines; text outside code fences becomes
  `--` comments. An answer that stopped at the model's length limit
  (`stop_reason: max_tokens` / `finish_reason: length`) ends with a comment line
  saying so. One undo step brings back the old text. Nothing is run.
- **Later:** follow-up questions in one conversation, the model
  reading catalog details itself through tool use (read-only), Azure OpenAI.

### D-074 — Developer template editor
- **Status:** Accepted (refines D-013, D-014, D-016, D-046; withdraws D-013's "no UI
  for creating or editing templates")
- **Purpose:** create and change developer templates inside pgtc, with as many helpers
  as possible, so the author does not have to know TOML and needs little Jinja.
- **The file format does not change** (D-013): the editor reads and writes the same
  `.pgtemplate` files; hand-written templates stay valid and can be edited.
- **Entry point:** *Tools → Developer templates…* — only from the menu (no default
  key), separate from the `F7` form (D-046), and it needs no connection. It opens the
  **template manager**, a dialog with the folder tree of the templates folder and a
  search box (as the `F7` picker), and the buttons *Edit* (default), *New* (template),
  *Section* (new section), *Copy*, *Rename*, *Delete* (with confirmation), *Close* —
  short labels, so the row fits an 80-column terminal.
  - *Section* creates a folder (`A/B`: inside another). Empty sections are shown only
    in the manager; the `F7` picker hides them. Only an empty section can be deleted.
  - *New* and *Edit* open a **template tab** and close the manager. A template that is
    already open is not opened twice — its tab is shown.
  - A template with files in several version folders has a row per file (`[12_plus]`
    after the name). *Copy* and *Rename* ask for a file name and act on all its files;
    *Delete* removes the file of the selected row. Open tabs follow a renamed file.
  - The changes are made in the background (`FileJob`, D-072).
- **Template tab:** a tab of its own kind; the label is the template name. Layout:
  - **File bar** above (as D-064): the full path, ` *` while there are unsaved changes.
    A template without a file shows the section and the version folder it was made
    for: *New template — section: Tables · version folder: default · not saved yet*.
  - **Left (header list):** name, description, and the list of parameters with *Add*,
    *Edit*, *Delete*, *Up*, *Down* (buttons for the mouse; keys `Insert`, `Enter`,
    `Delete` — asks first —, `Ctrl+Up` / `Ctrl+Down` or `Shift+Up` / `Shift+Down`;
    `F2` context menu). `Enter` on name or description: a dialog with both.
  - **Right:** the body editor (Jinja) above, the **preview** below — resizable split
    and show / hide as editor and results of a query tab (D-019).
  - **Status row:** cursor position, the Jinja error, or the result of the checks.
  - **Captions** (*Parameters*, *Preview*) are bars of their own row, never titles on
    a line; the *Preview* bar is the split's drag handle and is highlighted while the
    preview has the focus.
  - Narrow screens: the left pane is above the body.
- **Parameters through a dialog:** *Add* / *Edit* open a dialog with name, label, type
  (combo), required, default and help, plus the fields of the chosen type — `options`
  (list), `source` (combo of all sources, D-050), `query`, `fill`, and the `fields` of
  a `list`. pgtc writes the header itself, keys in a stable order.
- **Raw header (`Ctrl+T`, `template_raw_header`):** replaces the left pane by a text
  editor with the header as TOML. Switching back parses it; with a TOML error the raw
  editor stays and the status row shows the error. A file whose header cannot be read
  opens with the raw header.
- **A hand-written header is kept:** the header text of the file (or the text typed as
  raw header) is written back unchanged until something is changed in the header
  list; only then pgtc writes the header in its own fixed form.
- **Helpers in the body editor** — helper menu on `F7`:
  - *Insert parameter:* the declared parameters; inserts `{{ name }}`, `{{ name|ident }}`
    for `identifier` and qualified choices, and for a `list` the whole `{% for %}`
    loop with its fields and the `loop.last` comma.
  - *Insert construct:* `if`, `if / else`, `for`, `{% if has("…") %}` with the features
    of the feature table (D-011) to pick from, `server_version`, `database`. A
    selection is wrapped by the construct. These two are pgtc's variables of every
    template: a parameter may not have one of their names (a template that declares
    one is an error, not a silently replaced value).
  - *Insert filter:* `ident`, `qtLiteral`, `indent`, `default`, `upper`, … each with a
    one-line description. The filter goes behind the value of the `{{ }}` the cursor
    is in; a selected name becomes `{{ name|filter }}`; elsewhere a new `{{ |filter }}`.
  - The three *Insert* items open a list to choose from, with a note about the
    selected entry. The helper menu also has *Raw header*, *Test…* and *Save as…*.
  - *Make parameter from selection:* the selected text becomes `{{ name }}`; the
    parameter dialog opens with the selection as the default.
  - *Add variant for version…* (also in the manager): copies the template into another
    version folder and opens the copy.
- **Checks while typing:** Jinja syntax errors (line; `Enter` in the preview, and a
  refused save or test, put the body's cursor on it), a variable used in the body that
  is not declared, a declared parameter that is never used. The last two are hints
  and do not prevent saving.
- **Preview:** the body rendered live with every parameter's default; a required
  parameter without a default gets its own name as the value (a number `1`, a
  database object `schema.name`); a list gets one row. Errors are shown in the
  preview as in the `F7` form. The preview is a read-only text (select, copy).
- **Server version of the preview and the checks** (`has("…")`, `server_version`): the
  version of the server selected in the object tree when it is connected; otherwise
  the lower bound of the template's version folder (`12_plus` → 12); for `default/`
  with nothing connected the newest version of the feature table. The status row says
  which version the preview assumes.
- **Test (`F5`):** opens the real template form (D-046) for the text as it is in the
  tab, saved or not. *OK* only closes it — nothing is inserted anywhere. Live choice
  lists (`source`, `query`) are read through the connection of the database selected
  in the **object tree**; there is no connection picker in the tab. Nothing connected
  selected: the combos are empty and say so.
- **Version folders:** a new template goes to `default/`; another version folder
  (`12_plus/`, …, D-013) can be chosen when saving, or added later with *Add variant
  for version…*.
- **Saving** (`Ctrl+S`, `save_file`; a `FileJob`, D-072):
  - First save of a new template, and *Save as…*: a *Save template* dialog with the
    section (combo of the existing folders, or a typed new one), the version folder
    and the file name (suggested from the template name).
  - **A template that does not parse is not saved** (TOML header or Jinja body): the
    error is shown and the file is left as it was. The same holds for a body that
    cannot be rendered with the preview's sample values (an unknown filter, an unknown
    feature name); *Test* refuses it too.
  - A template that came with pgtc: *Installing templates overwrites this file* —
    *Save as copy* / *Save anyway* / *Cancel* (D-013).
  - After a save the template library is read again, so `F7` offers the new text.
- **Closing** a template tab with unsaved changes asks as a query tab does, also on
  quit.
- **Keys:** a keymap context `[template]`: `F5`, `F7`, `Ctrl+T` (every part of the
  tab) and the keys of the header list. The body, the raw header and the preview are
  texts with the `[editor]` keys.
  - **Parts:** `Alt+Down` / `Alt+Up` (`focus_lower` / `focus_upper`) go to the next /
    previous part (header → body → preview) from everywhere; `Tab` / `Shift+Tab` do
    the same from the header list and the preview. In the body and the raw header
    `Tab` indents, as in every editor (D-016) — *changed from the first plan, which
    had `Tab` everywhere*.
  - `Ctrl+R` hides / shows the preview, `Alt+Shift+Up` / `Down` resize it.
  - `F1` in a text of the tab also lists the tab's own keys.
- **Autocomplete in the body** (the list and keys of D-052; no connection, no
  database names):
  - **Outside the marks:** the parameters, written as their whole mark (what *Insert
    parameter* writes: `{{ name|ident }}`, the block of a checkbox, the loop of a
    list), then the SQL keywords.
  - **Inside `{{ }}` / `{% %}`:** the parameters (name only), the row variables of
    the open `for` loops and `loop`, `{% set %}` variables, `server_version`,
    `database`, `has("`, and the words `not and or in is true false none`.
  - **After `row.`** (variable of `{% for row in list %}`): the fields of that list;
    after `loop.`: `last`, `first`, `index`, `index0`, `length`; after a choice from
    database objects: `schema`, `name` (`args` / `table` where the source has them).
  - **After `|`:** the filters with a short note; **right after `{%`:** `if`, `elif`,
    `else`, `endif`, `for`, `endfor`, `set`; **in `has("`:** the feature names with
    their PostgreSQL version.
  - Opens by `Ctrl+Space` / `Alt+/`, and by typing: in a mark with the first letter,
    after `.`, `|` and `has("`; outside the marks after the 3rd letter. Nothing in
    `{# #}` comments and in other texts in quotes. Not in the raw header.
- **Later:** Jinja highlighting on top of the SQL highlighting (touches the lexer of
  `pgc-editor`); autocomplete in the raw header.

### D-075 — Execution plan of a profiler entry
- **Status:** Accepted (refines D-058, D-011)
- **What:** in the profiler list, `Ctrl+Q` (`profiler_plan`; context menu *Execution
  plan…*) shows the execution plan of the statement of the entry under the cursor.
  Profiler only: not in the dashboard, not in query tabs.
- **Plain `EXPLAIN`, never `ANALYZE`:** the statement is planned, not executed — a
  logged `INSERT` / `UPDATE` / `DELETE` or function call is not repeated. Fixed
  options (the default output: costs, TEXT format); no options dialog. Who wants
  `ANALYZE` uses `Ctrl+E` and writes it in the query tab.
- **Session:** a short-lived connection to **the entry's database** (the profiler's
  own is in the maintenance database), with the saved connection's role; opened for
  the one plan and closed after it (D-011). The `EXPLAIN` runs in a `READ ONLY`
  transaction that is rolled back, and is sent through the extended protocol, where
  the server refuses a text with more than one statement. An entry without a
  database is refused with a status-line hint.
- **Not the original session's plan:** the role, `search_path` and planner settings
  of the logged session are not in the log. The plan is the one this session gets
  now; a statement that relied on a `search_path` fails with the server's error. The
  window's first line names database and role.
- **Prepared statements (`$1`, …):**
  - with the parameter values in the log (the entry's detail), they are passed as
    **bind parameters** in text form — the plan for those values;
  - without them (an error entry, `log_parameter_max_length = 0`), or when a value
    may be cut (it ends with `...` and `log_parameter_max_length` is not `-1`):
    `EXPLAIN (GENERIC_PLAN)` on PostgreSQL 16+ (feature `ExplainGenericPlan`), a
    message on older servers. The window says that the plan is the generic one.
- **Result:** a scrolling window, as *Show entry*: database and role, then the plan
  as `EXPLAIN` wrote it (long lines wrapped). **Copy** puts the unwrapped text on the
  clipboard. What cannot be planned — utility statements, several statements in one
  text, a missing relation — shows the server's error in the same window; pgtc does
  not filter the entries beforehand.
- **While it is read:** the status line says so; the UI is not blocked. Another
  `Ctrl+Q`, closing the tab or disconnecting the server gives the session up.
- **Later:** `ANALYZE`, options, `FORMAT JSON`, the dashboard's Sessions list, an
  Explain command for query tabs — each a decision of its own.

### D-076 — Edit one row of a result set
- **Status:** Accepted (refines D-019, D-040, D-041)
- **What:** `Enter` on a row of a result set (`edit_row`, `[results]`; grid context
  menu *Edit row…*) opens a dialog that edits that one row; *OK* updates it in the
  database and reads it back into the grid. In Messages `Enter` (the same command)
  still jumps to the line (D-019); the Messages menu's *Jump to line* uses it too.
- **Editable only when** the result set comes from **one table only**: every column
  carries the same table OID (the RowDescription's table OID and column number, exposed
  by the vendored tokio-postgres — D-040 patch extended). A column with table OID 0 (an
  expression) or from another table makes the result read-only. Also not while the
  tab's result is running or paused, an export runs, or the tab is not connected.
- **Table and primary key:** read on the first `Enter` in a result set through the
  tab's session (`sql/row_edit/*/table.sql`, the table OID as a bind parameter;
  versioned — generated columns from PostgreSQL 12) and kept with the result set.
  Only plain and partitioned tables. The table must have a **primary key** and all its
  columns must be in the result; otherwise the status line says why and *Edit row…* is
  disabled for that result from then on. A failed read (a lock, an aborted transaction)
  is not kept: the next `Enter` reads again.
- **Dialog:** mc-style, scrolling with the focus when the columns do not fit the
  screen (marks `▲` / `▼` on the frame; mouse wheel); one row per column — name and
  type, the value as text, a **NULL** checkbox at the end of the row (an empty string
  is not NULL; checking NULL empties the field, typing into it clears the box).
  Generated columns, identity `GENERATED ALWAYS` columns and a second copy of a column
  in the result are shown, not edited. A value with line breaks or tabs shows them as
  `\n`, `\r`, `\t` in its field (`\\` for a backslash, only in such a field); `F4`
  (`edit_value`, `[dialog]`) opens the focused field's value in a multi-line editor box
  (*OK* puts it back). *OK* / *Cancel*.
- **OK:**
  - `UPDATE <schema>.<table> SET <changed columns only> WHERE <pk> = …` — values and
    key as **bind parameters** in text form, cast to the column's type without its
    modifier (`$1::text::character varying`), so the column checks the modifier as on
    any assignment (a too long value is the server's error, not cut off); no check of
    the old values (the new data is simply written). Nothing changed → nothing is sent.
  - Then `SELECT <the result's columns>::text FROM <table> WHERE <pk> = …` (the new key
    when the key was changed), and the grid row is replaced with what came back —
    triggers may have changed the row. A key that no longer finds the row (a trigger
    changed it) closes the dialog with a status-line note.
  - The dialog stays while the update is on its way (status *Updating the row…*; *OK*
    again sends nothing). An error keeps it open with the server's message over it and
    the typed values; 0 rows updated → *no row was updated*.
- **Session:** the query tab's own connection — the update follows the tab's auto
  commit / auto rollback and its open transaction (D-019); pgtc's own `BEGIN` /
  `ROLLBACK` are noted in Messages, the transaction status in the tab label.

---

## 3. Change log

| Date | Change |
|------|--------|
| 2026-11-08 | Document created; D-001..D-003 accepted. |
| 2026-11-08 | D-004 accepted: ratatui + crossterm. |
| 2026-11-08 | D-005 accepted: Nerd Fonts, two icon modes, `--install-font`. |
| 2026-11-08 | D-005 updated: icons off by default, toggle in Settings, bundle Symbols Nerd Font Mono + JetBrainsMono NF, "Install fonts" action in Settings. |
| 2026-11-08 | D-006 accepted: tokio-postgres on tokio runtime. |
| 2026-11-08 | D-007 accepted: core supporting crates; D-006 TLS set to rustls. |
| 2026-11-08 | D-008 accepted: password storage via .pgpass only; keyring removed from D-007. |
| 2026-11-08 | D-008 updated: "Save password" checkbox in login dialog writes to .pgpass. |
| 2026-11-08 | D-009 accepted: main window layout (menu, tree pane, object view). |
| 2026-11-08 | D-009 updated: tabs in right pane (default tab, "Show in new tab", "New query"). |
| 2026-11-08 | D-010 accepted: versioned SQL templates (minijinja), reuse pgAdmin SQL. |
| 2026-11-08 | D-010: minimum supported PostgreSQL version set to 11 (same as pgAdmin). |
| 2026-11-08 | D-010 updated: definitions via pg_get_* functions, pgAdmin reuse limited to read queries. D-011 accepted: connection design. |
| 2026-11-08 | D-012 accepted: database structure export, clone wizard, compare & sync wizard. |
| 2026-11-08 | D-012 updated: JSON format, shared structure model. |
| 2026-11-08 | D-012 updated: model save/load as portable file. |
| 2026-11-08 | D-012 updated: file extension `.pgdef`. |
| 2026-11-08 | D-013 accepted: developer templates with version fallback. |
| 2026-11-08 | D-013 updated: no template editor; templates directory scanned at runtime, hand-made templates supported. |
| 2026-11-08 | D-013 updated: template file extension `.pgtemplate`. |
| 2026-11-08 | D-013 updated: template directories, precedence, embedded fallback, `--install-templates`. |
| 2026-11-08 | D-014 accepted: menu bar and colour schemes. |
| 2026-11-08 | D-015 accepted: own SQL editor widget on ropey with own SQL lexer. |
| 2026-11-08 | D-013 updated: template file format (TOML header + Jinja body), parameter types. |
| 2026-11-08 | D-016 accepted: Midnight Commander style. D-009 F-key bar, D-014 F9 menu + Classic default scheme, D-015 extra mc copy/paste keys. |
| 2026-11-08 | D-016 updated: mc layout with tabs in the right panel. |
| 2026-11-08 | D-017 accepted: pgtc licensed under the PostgreSQL Licence. |
| 2026-11-08 | D-018 accepted: Cargo workspace with 7 crates incl. pgc-core. |
| 2026-11-08 | D-019 accepted: query tab execution (selection/whole script), cancel Alt+Shift+C, batched streaming of results. |
| 2026-11-08 | D-019 updated: query tab layout (SSMS model), result sets as numbered sub-tabs (first always shown), Messages tab. |
| 2026-11-08 | D-016 updated: context-dependent keys, keymap sections; D-019 Ctrl+R toggles results pane. |
| 2026-11-08 | D-019 updated: transactions handled as in pgAdmin. |
| 2026-11-08 | D-020 accepted: query editor modes SQL (default) and PL/pgSQL (DO block). |
| 2026-11-08 | D-021 accepted: result export to CSV, XML, JSON. |
| 2026-11-08 | D-021 updated: CSV separator + BOM options, XML control characters, escaping rule. |
| 2026-11-08 | D-022 accepted: source-only distribution. D-023 accepted: clipboard (arboard + OSC 52). D-007: winreg. |
| 2026-11-08 | D-024 testing deferred; D-025 source local until first alpha, GitHub later. |
| 2026-11-08 | D-026 accepted: all features in first alpha; implementation order in CLAUDE.md. |
| 2026-11-08 | D-027 accepted: toolchain pinned to 1.98.1, edition 2024. D-028 accepted: flat user directories. D-029 accepted: daily rolling log, keep 7, `pgtc_LOG`. D-025: local git repository. |
| 2026-11-08 | D-030 accepted: short name `pgtc` for executable, crate, folders, `PGTC_LOG`, log file; long name "Postgres terminal commander". D-025 path is `F:\razno\rust\pgtc`. |
| 2026-11-08 | D-031 accepted: psql-compatible connection arguments (parsed in Phase 0, used from Phase 2). D-017: copyright holder Darko Prenosil. |
| 2026-11-08 | D-032 accepted: Tab owned by dialogs/editor, tab keys Alt+Right/Alt+Left/Ctrl+W, mc-style Esc + digit with 1 s timeout, basic mouse clicks from Phase 1. |
| 2026-11-08 | D-031 updated: PG* environment variables, connection URIs, startup connection saved automatically. D-033 accepted: libpq SSL modes with rustls/ring, OS trust store. D-034 accepted: refuse < 11, verified up to 18. D-035 accepted: edit/delete connections via context menu, password in connection + login dialogs, connect timeout 10 s setting. |
| 2026-11-08 | D-036 accepted: object tree types (core + common), system objects hidden by default (saved toggle), mc-style quick search, Ctrl+R refreshes the selected subtree, group counts. D-035: login dialog shows server, database and user name. |
| 2026-11-08 | D-036 updated: View → Show system objects shows its state as `[x]` / `[ ]`. |
| 2026-11-08 | D-037 accepted: object view like pgAdmin's SQL tab (with table dependents), info text for servers and groups, [editor] keymap context, 200 ms delay before loading. |
| 2026-11-08 | D-014 updated: colour scheme chosen with a combo box (drop-down) in the Settings dialog. |
| 2026-11-08 | D-035 updated: SSL mode in the connection dialog is a combo box too. |
| 2026-11-08 | D-038 accepted: editor leaves with F6 / Ctrl+Tab, real tabs with block indent / unindent, line numbers, mc-style find / replace with F3 / Shift+F3, read-only editor for the object view, editor colour roles, lexer checkpoints every 512 lines. |
| 2026-11-08 | D-039 accepted: `directories` replaced by own path code in `pgc-core` (it pulled in MPL-2.0 `option-ext`); D-007, D-013, D-017, D-028 updated. |
| 2026-11-15 | D-070 accepted: file dialogs take paths in *Name or path* (absolute, relative, `~`, drive letter alone), a *Places* button (`Alt+P`) lists home, the tab file's folder and the drives (Windows) / `/` and mounted volumes (Linux, macOS) in the listing, `..` at the top of a drive shows the places, native separators; place lists in `pgc-core` with `windows-sys`. D-041 updated. |
| 2026-11-08 | D-014 updated: built-in colour schemes Tokyo Night and Dracula (24-bit colours). |
| 2026-11-08 | D-040 accepted: vendored, patched tokio-postgres (command tag, transaction status, column type OIDs). D-041 accepted: Query menu, query tab binding, F6 focus cycle, query keys, result grid look, mc-style file dialog, cancel wait setting (default 5 s). |
| 2026-11-08 | D-014 updated: readability rules for colour schemes (contrast, visible highlights, underlined hotkeys), enforced by a test; all built-in schemes fixed; text cursor also drawn in reverse video. |
| 2026-11-08 | D-019 updated: split between editor and results resizable with the mouse; closing a query tab with unsaved text asks to save it. |
| 2026-11-08 | D-019 updated: quitting asks to save each query tab with unsaved text. |
| 2026-11-08 | D-042 accepted: result export details (menu / context menu, dialog, typed JSON, XML layout, cancel deletes the partial file, grid shows "n of total rows"); D-021 updated. |
| 2026-11-08 | D-043 accepted: per-tab status bar (window status line only for messages); disconnecting a server closes its query and object tabs after save / transaction questions; setting `query.ask_save` (default on). D-019 updated. |
| 2026-11-08 | D-043 updated: `×` close mark on tabs. |
| 2026-11-09 | D-044 accepted: grid column lines, `Ctrl+N` new query, Show system objects in Settings (View menu item and `Alt+.` removed). D-043 updated: tab status bar on the bottom row of the tab. |
| 2026-11-09 | D-045 accepted: tree pane width changed by dragging its border with the mouse, remembered in the settings. |
| 2026-11-09 | D-046 accepted: developer templates only from a connected query tab; folder-tree picker with search; choice lists through the tab's connection; defaults from the tree selection of the same database; live read-only preview; result inserted at the cursor. D-013 updated. |
| 2026-11-09 | D-047 accepted: `--setup` runs every installation step (fonts, templates, later more), menu Settings → Run setup; bundled font files (Nerd Fonts v3.5.1, JetBrains Mono in the Mono variant, four styles); `windows-sys` instead of `winreg` (D-007 updated). |
| 2026-11-09 | D-047 and D-005 updated: fonts are no longer bundled or installed (`--install-font`, Settings → Install fonts, `windows-sys` removed); icons checkbox "Show icons (needs a Nerd Font)" with a sample row of icons; `--setup` currently installs templates only. |
| 2026-11-09 | D-048 accepted: export / load need a database selected in the tree; export everything, no selection dialogs; load compares the file with the live database and generates only the needed statements (no drops of objects only in the database, no CREATE DATABASE); no owners, privileges or header in the file; dependency-ordered script; Tools → Create database from definition and Compare & sync removed. D-012 updated. |
| 2026-11-09 | D-048 updated: objects that cannot be altered are replaced; a table is re-created only when its partitioning changed, after copying it with its data into `_TableCopy_<name>`; the data is loaded back and the copies are listed as commented-out `DROP TABLE` lines at the end of the script. |
| 2026-11-09 | D-048 and D-037 updated: Export / Load database definition also in the context menu of a database in the tree. |
| 2026-11-09 | D-049 accepted: New query / Open SQL file only on a database or below it (no maintenance-database fallback), Save SQL file only for query tabs, Open in query tab (`F4`) removed, context menus by row kind (no Show in new tab / New query on servers). D-009, D-016, D-035, D-037, D-041 updated. |
| 2026-11-09 | D-049 updated: Show in new tab removed from all context menus (`F3` only). D-009 updated. |
| 2026-11-09 | D-050 accepted: built-in DROP templates (IF EXISTS, RESTRICT / CASCADE, Drop role with optional REASSIGN / DROP OWNED); new choice sources `materialized_views`, `procedures`, `user_types`, `domains`, `indexes`, `triggers`; `views` lists plain views only, `functions` carries the argument types; tree defaults for all sources. D-013, D-046 updated. |
| 2026-11-09 | D-050: built-in CREATE templates renamed to "Create …" to match "Drop …". |
| 2026-11-09 | D-013 updated: installing templates also creates the empty user templates directory. |
| 2026-11-09 | D-014: one combo box behaviour for dialogs and the template form (`Enter` opens the list, framed list, mouse and wheel, typing filters long lists). |
| 2026-11-09 | D-032 updated: `Tab` only in the editor and dialogs; `Ctrl+Tab` / `F6` switch panels everywhere (tree → editor → results). D-016 updated. |
| 2026-11-09 | D-014: frame style like mc — double-line window frames, single-line separators inside windows. D-019: results bar is a separator line in the frame. D-043: tab status written into the bottom frame line. |
| 2026-11-09 | D-014 frame style revised to the owner's mockup: tab strip inside the tab window; tab strip, results labels and tab status are rows of their own between single separator lines; no frame title for query tabs. D-019, D-043 updated. |
| 2026-11-09 | D-014: the window status line uses the window colour (`core.normal`) instead of the status colour. |
| 2026-11-10 | D-036: Catalogs group (pg_catalog, information_schema) under each database, always shown, with schema groups; database groups in alphabetical order. |
| 2026-11-10 | D-043: the tab status keeps *Execution finished in …* / *Execution failed after …* after a run instead of going empty. |
| 2026-11-10 | D-013 / D-046: Tools menu item renamed to *Generate SQL from developer template…*. |
| 2026-11-10 | D-043: object tabs show `server · user@database · read only` in the tab status; D-014: no tab has a title in the top frame line. |
| 2026-11-10 | D-043: the window status line also shows how a run ended instead of going empty. |
| 2026-11-10 | D-009 / D-016: the F-key bar becomes a key-hint bar — the most important keys of the focused frame (any key), keys from the active keymap, unavailable commands hidden. |
| 2026-11-10 | D-014 / D-016 / D-017: Help menu — Keyboard shortcuts window from the active keymap (`F1` opens the focused frame's section), Third-party licences window (pgAdmin + Rust crates via `cargo-about`), About pgtc without links. |
| 2026-11-10 | D-017: BSL-1.0 and Unicode-3.0 added to the accepted dependency licences. |
| 2026-11-10 | Design review: key-hint bar wording everywhere (D-009, D-014, D-016, D-018), Query menu in D-014, `F8` row of D-016 matches D-035, Help-window hints in D-016, D-017 dependency list points to `rust-crates.txt`. |
| 2026-11-10 | D-051 accepted: Settings dialog contents, ASCII frames, NOTIFY in Messages, COPY to/from the client later, CI deferred (D-003, D-010, D-011, D-017, D-022 updated). |
| 2026-11-10 | D-052 accepted: autocomplete in the SQL editor (own completion, no language server; `Ctrl+Space` / `Alt+/` and automatic after `.` and 3 letters; keywords in upper case; names from the query tab's connection). |
| 2026-11-10 | D-053 accepted: keys terminals may keep — enhanced keyboard mode (kitty protocol) where supported, second keys (`Alt+Shift+Home/End`, `Alt+PgUp/PgDn`, `Alt+F3`), next / previous result set in the Query menu, Help note. D-014, D-041 updated. |
| 2026-11-10 | D-054 accepted: psql-style commands on `F4` (lists, `\d`, `\conninfo`, `\?`; own simpler queries) and pgtc's generate commands `\gts` / `\gti` / `\gtu` / `\gtd` with `[column]` placeholders and primary-key `WHERE`. |
| 2026-11-10 | Object tree expand markers changed from `>` / `v` to `►` / `▼` (D-009). |
| 2026-11-10 | D-043 updated: *Delete connection* closes the server's tabs like *Disconnect* (same questions first). D-048 updated: partitions of a re-created table are created again and get their rows back through the parent, also when their own partitioning changed. |
| 2026-11-10 | D-052, D-054 updated: nothing is looked up on a query tab's connection while its result is running or paused — autocomplete offers cached names only, `\gts` / `\gti` / `\gtu` / `\gtd` are refused (as developer templates are); `F4` is off while an export runs. |
| 2026-11-11 | D-054 updated: the generated INSERT leaves out only generated, identity and sequence-filled (`nextval`) columns; columns with another default are listed, with the default in their comment. |
| 2026-11-12 | D-054 updated: `F4` commands are typed and shown without psql's backslash (`dt`, `d name`, `?`, `gts`, …) — the list, `?`, result labels and messages never show it; a typed backslash is ignored. |
| 2026-11-12 | D-046 updated: the developer template window is drawn like the other dialogs (margin, single frame, shadow) with lines joined to the frame between form and preview and above the help / button rows; the `sql` box has its own frame. D-051: junctions of inner lines with single frames (`├ ┤ ┬ ┴`) follow ASCII frames. |
| 2026-11-12 | D-016 updated: `Ctrl+Enter` (`dialog_ok`) presses the default button of a dialog from any field, also in the template form; only where the terminal reports it (Windows, kitty keyboard protocol), no second key by default. |
| 2026-11-12 | D-013 simplified: the user's templates folder is the only one pgtc reads — no system-wide folder, no merging by name, the embedded templates are only the source for installing (none installed → the picker points to Settings → Install templates). Installing into an existing folder asks first; Yes overwrites the templates that come with pgtc, No writes nothing; pgtc never deletes template files. Files left in the old system folder (e.g. `%ProgramData%\pgtc\developer_templates`) are ignored. D-022, D-028, D-046, D-047 updated. |
| 2026-11-12 | D-020 updated: `Ctrl+P` (`toggle_plpgsql`, editor and results) switches PL/pgSQL mode of the active query tab. |
| 2026-11-12 | D-014, D-054 updated: *psql command…* (`F4`) moved from the Query menu to Tools, under *Generate SQL from developer template…* (`F7`). |
| 2026-11-12 | D-013, D-046 updated: `fill = true` on `sql` parameters — the editor box takes the free rows of the form (several share them; at least 5 rows); used by the built-in function, procedure, trigger and view templates. D-052 updated: autocomplete also in the template form's `sql` boxes, with the query tab's connection and names; `Esc` closes only the list. |
| 2026-11-12 | D-015 updated: function and `DO` bodies (a dollar quote after `AS` / `DO`) are lexed as SQL — highlighted, the first closing tag of an open body ends it, nested bodies and other-tag dollar strings inside; other dollar quotes stay strings; more PL/pgSQL keywords. D-052 updated: autocomplete works inside such bodies (statements between `;` and the body tags). |
| 2026-11-12 | D-049 updated: *Edit in new query tab* (`Ctrl+E` in the editor and tree, View menu, context menu) puts the definition of the read-only view into a new query tab bound to the same server and database, as unsaved text; refused while loading, without a definition or database, or when the server is not connected. D-014 updated (View menu). |
| 2026-11-12 | D-019 updated: a run that ends without any result set switches to the Messages tab (an empty `SELECT` is a result set and stays on Results). |
| 2026-11-12 | D-055 accepted: Find object (`Ctrl+F` in the tree) — searches everything below the selected row through the tree connection (server rows: databases, roles, tablespaces), *Match* combo (Contains — default, Starts with, Ends with), "Show columns" checkbox (default off), matches with name and type, OK opens the tree level by level down to exactly that object. D-014, D-016 updated. |
| 2026-11-12 | D-055 updated: a server row (and the Databases group) also searches everything in every database of the server — databases not connected are opened (8 at a time) and closed with the dialog, failures listed without a login dialog; the list has the columns Database, Schema, Name, Type. |
| 2026-11-12 | D-056 accepted: Select top 100 rows (`Ctrl+B` in the tree, View menu, context menu) on a table, view, materialized view, foreign table or partition or any row below it — `SELECT * … LIMIT 100` in a new query tab on the same server and database, executed once the tab is connected. D-014, D-016, D-049 updated. |
| 2026-11-12 | D-037 updated: a connected server row also lists all configuration settings below the version (value, source, file and line, restart needed); read once per connection, `Ctrl+R` on the server row reads them again. |
| 2026-11-12 | D-057 accepted: server dashboard as a tab with its own connection — graphs (sessions, TPS, tuples in / out, block I/O), Sessions / Locks / Prepared transactions / Configuration lists, cancel query and terminate session after a question, 2 s refresh with pause and interval, `[dashboard]` keys. D-014 updated (Tools menu). |
| 2026-11-12 | D-058 accepted: SQL profiler tab — every statement from the server log (jsonlog / csvlog) read through the connection; Start asks before changing `log_min_duration_statement` / `log_destination` with `ALTER SYSTEM`, Stop / close / quit put them back; filters by user, database, PID, application, text; no sampling. D-014 updated (Tools menu). |
| 2026-11-12 | D-057, D-058 updated: `Ctrl+D` (server dashboard) and `Ctrl+P` (SQL profiler) in the tree. |
| 2026-11-12 | D-059 accepted: statement pane (read-only SQL editor) below the dashboard's Sessions list and the profiler's entries, parameters / errors as `--` comments, `F6` list → pane → tree, split keys as the query tab (`Ctrl+R`, `Alt+Shift+Up/Down`, mouse), `Ctrl+E` opens the statement in a new query tab on the row's database. D-057, D-058 updated. |
| 2026-11-13 | D-060 accepted: `Alt+1` / `Alt+2` focus the tree / right frame (`Ctrl+1` / `Ctrl+2` second keys), `Alt+Down` / `Alt+Up` the lower / upper part of the right frame (`Ctrl+Shift+Down` / `Up` second keys; showing a hidden results or statement pane); `Alt+Left` / `Right` stay for tabs. |
| 2026-11-13 | D-060 updated: `Alt+Left` / `Right` switch the tabs nearest to the focus — result sets and Messages in the results, the lists in the dashboard list, the main tabs elsewhere. |
| 2026-11-13 | D-060 updated: `F6` / `Ctrl+Tab` only switch object tree ↔ right frame (the part last used), no more cycling through the right frame's parts. D-032, D-041, D-059 updated. |
| 2026-11-13 | D-016 updated: key-hint bar labels `F6` by where it goes (*Right* / *Tree*); lists of the dashboard, profiler and statement pane; dashboard shows `Alt+Right` for Next list. README key table updated (D-060 keys, `Ctrl+D` / `Ctrl+P`). |
| 2026-11-13 | D-060 updated: `Alt+Left` / `Right` do nothing in the object tree (no tab switching behind the focus); README key table updated. |
| 2026-11-13 | D-014 updated: tree window with a title strip (*Connections* centered over the whole width) and a separator like the tab window; active tabs and the tree title coloured only while their part has the focus, new role `tabs.active_unfocused`. |
| 2026-11-13 | D-061 accepted: vendored, patched crossterm 0.29.0 — `ESC` + escape sequence is the key with Alt (PuTTY's Alt+arrows); README PuTTY note. |
| 2026-11-13 | D-062 accepted: database statistics tab — database rows only, `Alt+I` in the tree / context menu, own connection, summary boxes + Group / Statistic / Value list from `pg_stat_database` (version-dependent groups), refresh only on `F5`. |
| 2026-11-14 | D-019 updated: closing a paused result cancels its statement only when nothing can be lost (no open transaction, first statement of the run) and waits for the cancel request before the next request; otherwise the remaining rows are read and dropped, status *Closing the result…*. D-040 updated: the patched cancel request waits until the server closes the cancel connection (as libpq). D-042 updated. |
| 2026-11-14 | D-063 accepted: icons removed (D-005 withdrawn, `ui.icons` gone); key-hint bar removed — the bottom row is the window status line in the bar's colour (role `status.window` replaces `fkeybar.*`); `F1` opens *Keys available now* with only the keys that work in the current state, Help → Keyboard shortcuts still lists all keys. D-007, D-009, D-014, D-016, D-018, D-043, D-046, D-047, D-051 updated. |
| 2026-11-14 | D-064 accepted: Save SQL file (`Ctrl+S` in editor and results) writes to the tab's file without a dialog, else does Save as; new *Save SQL file as…* always asks for the file; the full path of the tab's file is shown in a full-width bar above the editor in the inactive-tab colour (shortened from the left, no bar without a file), not in the tab label; the tab status row (D-043) is one full-width bar too. D-014, D-041, D-049 updated. |
| 2026-11-14 | D-065 accepted: commands in groups (General, Actions, File, Moving, Selecting, Editing, Clipboard and undo, Find, Results, Windows and tabs) — `F1` and Help → Keyboard shortcuts list the keys group by group, with subheadings in larger sections; `Ctrl+Y` deletes the line (or the selected lines), redo is `Ctrl+Shift+Z` / `Alt+Shift+Z`. D-015, D-053 updated. |
| 2026-11-14 | D-066 accepted: results bar with *Messages* first at a fixed place, then one tab per result set (no *Results* tab, result tabs stay visible on Messages); only *Messages* without a result set; a run shows its first result set, a run without one ends on Messages, an error shows Messages. D-019, D-041 updated. |
| 2026-11-15 | D-070 updated: file dialogs start in the user's documents folder (Windows *Documents* known folder, Linux `XDG_DOCUMENTS_DIR`, macOS `~/Documents`; else home, else the current directory) instead of the current directory. |
| 2026-11-14 | D-064 updated: the file bar shows ` *` after the path while the tab's text has unsaved changes. |
| 2026-11-14 | D-067 accepted: a double click on a dialog list row acts as `Enter` (file dialogs: open the folder / choose the file); two clicks on the same cell within 500 ms. |
| 2026-11-14 | D-068 accepted: server dashboard `Alt+D` and SQL profiler `Alt+P` in the tree (like `Alt+I`, `Alt+S`), `Ctrl+D` / `Ctrl+P` as second keys. D-057, D-058 updated. |
| 2026-11-15 | D-069 accepted: on Windows pgtc's own console window (started outside a terminal, classic console only) remembers its position, size and maximized state in `window.toml` (data dir), saved on exit and on the close button, restored at startup; always on; `windows-sys` for the `pgtc` binary. D-028 updated. |
| 2026-11-15 | D-057 updated (ideas from pg_activity, no code or SQL taken): summary strip (uptime, database size and growth, cache hit / rollback ratio, temporary files; session states; workers, WAL, slots), duration mode query / transaction / backend (`Alt+T`), sessions ordered by duration with parallel workers under their leader, xmin / leader PID / query ID columns, duration colours from 1 s / 10 s, Blocking list, tagging with `Insert` (`Esc` clears) for cancel / terminate of several sessions, 0.5 s refresh step; roles `dashboard.blocking`, `.slow`, `.very_slow`, `.idle_in_transaction`, `.tagged`. D-059 updated (statement pane for the Blocking list). |
| 2026-11-15 | D-054 updated: autocomplete in the `F4` input — only on `Ctrl+Space` / `Alt+/` (never by itself), for the argument; each command has its own list of object kinds (`d` / `dp`: tables, views, materialized views, foreign tables, sequences; `dt` / `dv` / `dm` / `ds` their kinds, combined letters add up; `gts`–`gtd`: tables, views, foreign tables; the others none); names from the tab's cache (D-052), schema-qualified when not on the search path. D-052 updated. |
| 2026-11-15 | D-057 updated (ideas from pgCenter, no code or SQL taken): cheap queries only; summary strip of four lines — server role, oldest transaction, longest query, oldest xmin and its PID, deadlocks / conflicts / checksum failures per refresh (above 0 in `dashboard.very_slow`), a Replication line with standby lag and the WAL kept by slots; Sessions columns xmin age and transaction ID; Progress list (`pg_stat_progress_*`). D-059 updated (statement pane for the Progress list). |
| 2026-11-15 | D-054 updated: generate command `gtc` *table* — PL/pgSQL `DECLARE` of a bound cursor `cur` over every column and `rec record`, then an `OPEN` / `FETCH` / `EXIT WHEN NOT FOUND` / `CLOSE` loop with one comment per field and the comment `--PROCESS THE ROW HERE`; no `DO` wrapper (D-020); autocomplete as `gts`. |
| 2026-11-15 | D-054 updated: generate commands `gto` *table* (upsert: `INSERT … ON CONFLICT (key) DO UPDATE SET col = EXCLUDED.col`, key columns always listed, `OVERRIDING SYSTEM VALUE` for an identity `ALWAYS` key, `DO NOTHING` without other columns or without a key) and `gtsi` *table* (PL/pgSQL `DECLARE` of `v_column` variables with `%TYPE`, `SELECT … INTO STRICT … WHERE <key> = [column]`, `--PROCESS THE ROW HERE`); autocomplete as `gts`. |
| 2026-11-15 | D-054 updated: generate commands `gtm` *table* (`MERGE … USING (VALUES ([column]::type, …))`, `WHEN MATCHED` update / `WHEN NOT MATCHED` insert, no `BY SOURCE` delete; PostgreSQL 15+, feature `Merge`) and `gtt` *table* (`BEFORE INSERT OR UPDATE OR DELETE` row trigger with `TG_OP` branches and the fields as comments; function in the table's schema with the name `[function_name]` as a placeholder so the script does not run until named; trigger `<table>_trg`); both tables only; new feature `Merge` in the D-011 feature table. |
| 2026-11-15 | D-054 updated: generate command `gtv` *table* [*table* …] — `CREATE VIEW <schema>.[view_name]` over one or more tables, aliases `T1`, `T2`, …, every column (`AS table_column` for a name an earlier table already has), joins in the order typed on a foreign key to an earlier table (first by name, others in a comment; `LEFT JOIN` when the earlier table holds a nullable foreign key), `ON 1=1` with a comment without one; the variables + `SELECT INTO` command is `gtsi`. |
| 2026-11-15 | D-019 updated: positions of messages — errors and notices map to editor line and column from `position`, from `CONTEXT … inline_code_block line N` of the running `DO` (also in SQL mode), with the column from PostgreSQL's internal position and query; psql-style `LINE n:` line with `^` caret in the message (copied too); `Enter` / double click jump and select the token; positions only clamped after edits; `Ctrl+A` + copy copies all messages; Messages context menu *Jump to line*, *Copy message*, *Copy all messages*. D-020 updated. |
| 2026-11-15 | D-071 accepted: closing a tab ends its connection with Terminate (a running statement is cancelled first); dropped after 3 seconds without an end; on quit all connections are ended and pgtc waits up to 1 second. D-012 updated: `.pgdef` starts with `"format": 1`; a file without it is format 1, a higher number is refused, unknown fields are ignored. |
| 2026-11-15 | D-070 updated: `Esc` and the *Cancel* button of a file dialog both leave the places, so the next file dialog shows the folder (the button did not). |
| 2026-11-15 | D-072 accepted: opening and saving SQL files, reading / writing `.pgdef` and building the sync script run in the background; a save takes the text at that moment, the tab stays editable and keeps its "modified" mark if it changed meanwhile; file dialog listings are not moved yet. D-058 updated: changed logging settings are recorded in `profiler_restore.toml`; when that server connects and the settings are still changed, pgtc asks to put them back (Yes / Not now / Forget). |
| 2026-11-15 | D-072 updated: the file dialogs no longer read the file system themselves — the folder listing, the places and the check of a chosen path run in the background; the dialog opens with *Reading…* and stays while a path is checked. |
| 2026-11-15 | D-038 / D-064 refined: undoing (or redoing) back to the saved text removes the "modified" mark; replace in regex mode takes each match in its line, so patterns that look around the match (`\b`, `\B`, `^`, `$`) replace what the search found. D-019 refined: a paused result notices a lost connection within a second, not only at the next request. |
| 2026-11-15 | D-046 refined: a template's own `query` must be one `SELECT` / `WITH` / `VALUES` / `TABLE` statement and runs so that nothing it does stays (a read-only transaction, or a savepoint of the tab's open transaction that is rolled back). D-057 refined: cancel / terminate go only to the session that was shown (PID and backend start), not to one that got its PID since. D-058 refined: profiler entries are recognised by SQLSTATE, so errors also show on servers whose messages are not English. |
| 2026-11-15 | D-055 updated: a search of all databases has at most 8 connections of its own open at a time (it had one per database until the dialog closed); with more databases a connection is closed when it has answered. D-052 refined: names are not asked for in a failed transaction, and a failed lookup is not remembered as an empty list. |
| 2026-11-15 | D-054 updated: `gtt` split into `gtrb` / `gtra` / `gtsb` / `gtsa` (row / statement, before / after); trigger names `<table>_rb_trg`, `_ra_trg`, `_sb_trg`, `_sa_trg`; after row triggers end every branch with the final `RETURN NULL` (ignored); statement triggers have no field comments, add `TRUNCATE`, no transition tables. |
| 2026-11-17 | D-054 updated: generate commands `gp` [*schema*] (empty PL/pgSQL procedure, default schema `public`, nothing read, schemas autocompleted) and `gpi` / `gpu` / `gpd` / `gpo` *table* (PL/pgSQL procedures that insert / update / delete / upsert one row; `p_` parameters with plain column types, `INOUT` for keys the database fills, `RAISE EXCEPTION` when `gpu` / `gpd` find no row; name `[procedure_name]` in the table's schema; tables only). |
| 2026-11-17 | D-054 updated: generate commands `gf` [*schema*] (empty PL/pgSQL function, `[return_type]` / `[value]` placeholders, default schema `public`) and `gfr` / `gfs` / `gft` / `gfe` / `gfj` *table* (read-only `STABLE` PL/pgSQL functions: one row by key or `NULL`, `SETOF` the table, `RETURNS TABLE` with `T1.`-qualified columns, `EXISTS` by key, one row as `jsonb` by key; `WHERE [condition]` for the set functions and without a key; tables, views and foreign tables). |
| 2026-11-17 | D-054 updated: generate commands `gtg` *table* [*rows*] (test data via `generate_series`, 100 rows by default, a random parent row per foreign key through `LEFT JOIN LATERAL … ORDER BY random() LIMIT 1`, key columns past the current maximum), `gtj` *table* (SELECT joined to every table its foreign keys point to, one join per key), `gtr` *table* (one SELECT per foreign key that references the table, `[key]` placeholders) and `gtau` *table* (`<table>_audit` with `jsonb` old / new rows, trigger function `[function_name]`, trigger `<table>_audit_trg`); new catalog query `foreign_keys.sql` read after the columns; tables only. |
| 2026-11-17 | D-073 accepted: AI assistant — `F8` (query tab editor / results) and Tools → Ask AI… open a prompt dialog, only when AI is set up and the tab is connected; OpenAI-compatible and Anthropic protocols with presets (Claude, OpenAI, Grok, Gemini, Ollama); Settings → AI…, API key from an environment variable or a key file, never in `settings.toml` or the log; sends the server version, compact structure (whole database or one schema, no data) and the editor text (selection marked, 50,000-character limit); answer replaces the selection or goes in at the cursor with the prompt as a comment, never run; per-connection *AI not allowed*. D-014, D-016 updated. |
| 2026-11-18 | D-073 implemented; details: the prompt box wraps at word ends (`Enter` new line, `Tab` leaves, `Ctrl+Enter` / `Alt+S` send); the answer starts a line of its own when the cursor is inside a line; text outside code fences becomes `--` comments. HTTP via `reqwest` (rustls, ring). |
| 2026-11-18 | D-073 updated: no environment variables for the API key — it is typed into Settings → AI… and kept in the key file `ai_key` (stars for a saved key: kept, replaced by typing, removed when emptied); presets fill in protocol, base URL and model only. |
| 2026-11-18 | D-073 updated: autocomplete in the prompt box — `Ctrl+Space` / `Alt+/` and after `.`, names from the dialog's structure, objects schema-qualified, columns after `table.`; not limited by the scope. |
| 2026-11-18 | D-035, D-014 updated: File → Edit connection… / Delete connection…; OK in Edit connection on a connected server applies a name / *AI not allowed* change at once, any other change disconnects (the usual questions; the server's tabs close) and connects again, the tree opening down to the selected object. |
| 2026-11-18 | D-073 reviewed and corrected: `Esc` cancels a request only when nothing else takes it; `F8` refused with a paused result; a cut-off answer is marked with a comment; the saved key's stars go with the first change; identity and generated columns in the structure; a failed structure read is reported on Send; exact size estimate (with the prompt); the preset is not stored. |
| 2026-11-18 | D-073 improved: comments (`COMMENT ON`) in the structure; Anthropic prompt cache for instructions and structure; a warning above 100,000 tokens; an unsent prompt is kept for the next dialog; `Enter` in an unused list that opened after `.` is a new line; `↑` / `↓` by shown rows in the prompt box; system proxy settings used; the key header marked sensitive. |
| 2026-11-18 | D-073 updated: model and effort — defaults in Settings → AI… (effort combo; Models… reads the provider's model list), both changeable per request in the `F8` dialog; `output_config.effort` / `reasoning_effort`; Anthropic answer limit 16,000 tokens. |
| 2026-11-18 | D-073 updated: the model is chosen from a combo in Settings → AI…, filled from the provider's model list (read by the dialog, names for people, newest first, *Other…* for a typed name) and saved; the `F8` dialog offers only the saved list. The Models… button is gone. |
| 2026-11-18 | D-073 updated: progress of an AI request in the tab's Messages — the answer is streamed; lines for the request, thinking (with the model's thinking summaries), writing, token counts and the end; the status line unchanged; the SQL goes into the editor when complete. |
| 2026-11-18 | D-074 accepted: developer template editor — *Tools → Developer templates…* (menu only) opens the template manager (new template / section, edit, copy, rename, delete); a template tab with parameter list and dialogs, raw TOML header, Jinja body editor with helper menu (`F7`), live preview, checks, test in the real form (`F5`, connection of the tree selection); version folders; a template that does not parse is not saved; saving a built-in template warns; empty sections hidden in `F7`. D-013 (no-UI rule withdrawn), D-014, D-016 updated. |
| 2026-11-18 | D-074 updated: server version of the template tab's preview — the connected server selected in the tree, else the lower bound of the version folder, else the newest version of the feature table; shown in the status row. |
| 2026-11-19 | D-074 implemented and detailed: manager buttons (*Edit*, *New*, *Section*, *Copy*, *Rename*, *Delete*, *Close*), a row per version file; header list keys (`Insert`, `Enter`, `Delete`, `Ctrl+Up` / `Down`, `F2`), raw header on `Ctrl+T`; `Alt+Down` / `Alt+Up` between the parts, `Tab` only from the list and the preview (it indents in the body); a hand-written header is kept until the list changes; insert lists with notes, filter placement; `Enter` in the preview jumps to the error; preview sample values. |
| 2026-11-19 | D-074 updated: autocomplete in the template body — parameters (as whole marks in the SQL, by name inside marks), fields of a list's rows, parts of database objects, filters, statements, feature names; no connection and no database names; not in the raw header. |
| 2026-11-19 | D-074 updated: the file bar of a template that is not saved yet names its section and version folder. |
| 2026-11-19 | D-054 updated: lists without a schema part show only objects visible on the `search_path`, as psql does. D-050 / D-074 updated: `ident` writes a built-in type name of the `types` source as it is; a template whose body cannot be rendered with the sample values is not saved or tested. |
| 2026-11-19 | In-app texts in PostgreSQL terms: a tab or tree connection that is lost or closed is called a *session* in messages; *Transaction aborted – ROLLBACK needed*; *schema* instead of *structure* in the AI and definition messages; *Backends* in the database statistics; the cancel / terminate key descriptions name `pg_cancel_backend` / `pg_terminate_backend`. "Connection" stays the name of a saved server. |
| 2026-11-19 | D-054 updated: the `F4` autocomplete offers schemas first wherever the argument can be schema-qualified (inserted as `sales.`, the list goes on with that schema's objects); `di`, `df`, `dT`, `dD` offer schemas only. |
| 2026-11-20 | D-022 updated: release binaries — a tag `v<version>` builds Windows x64, Linux x64 / ARM64 (static musl) and macOS ARM64 / x64 on GitHub Actions and publishes them, unsigned, with checksums as a GitHub Release; CI builds and tests on the three systems. D-025 updated: the source is on GitHub. |
| 2026-11-22 | D-074 updated: the template tab's *Parameters* and *Preview* captions are bars of their own row instead of titles on the separator lines. |
| 2026-11-22 | D-033 updated: `require` with a root certificate file checks the chain against it, as `verify-ca` (libpq). D-073 updated: the saved AI key belongs to the saved base URL — another URL in the settings dialog takes the stars away, the saved URL brings them back. D-064 updated: the editor's text has LF line ends only; a file read with CR LF is saved with CR LF. D-048 updated: an ordinary column is not replaced by a generated one (or the reverse) — a note instead; `CREATE EXTENSION … CASCADE`; `check_function_bodies` is reset at the end of the script. |
| 2026-11-22 | D-048 updated: a view that differs is always dropped and created again, with the chain of views that depend on it or on a dropped function (also views only in the database); tables stay out of the chain. A column's type is changed with `USING`, its default dropped before and set after. New enum labels come first in the script, with a note. |
| 2026-11-22 | D-052 / D-019 updated: inside an open transaction the automatically opened autocomplete list reads nothing from the server; pgtc's own queries on a query tab's session run in a savepoint there. D-073 updated: the AI answer goes to the place the request was sent from. D-074 updated: `server_version` and `database` are no parameter names. D-033 updated: `sslmode=allow` is read as `prefer`. D-012 updated: a JSON file with nothing of a definition file is refused. D-057 updated: a failed read of the statistics is shown where the graphs are. |
| 2026-11-22 | D-048 updated: functions are matched by name and argument types, and dropped and created when a parameter's name or mode differs or a default is gone; table parts that use a dropped function are dropped before it and created again after it; `INHERITS` and the options of identity sequences are in the model (new optional fields, the format number stays 1); a new identity on a table with rows continues after them. D-058 updated: a setting that is this session's only is never written back as the server's. |
| 2026-11-22 | D-048 / D-012 updated: the definition file carries owners, privileges, default privileges and the roles the database needs; the load creates missing roles first and sets owners and missing privileges last; it never revokes and never writes a password or `SUPERUSER`. Replaces "a load never sets owners or privileges". |
| 2026-11-22 | D-019 updated: a run keeps its newest 10,000 messages (the first line says how many earlier ones were dropped; errors and the total time are never dropped). D-035 updated: a connection another pgtc saved to `settings.toml` meanwhile is taken over when this one saves, not written away. D-054 updated: in a pattern, regular expression syntax other than `*`, `?`, `.` and `$` keeps its meaning outside double quotes, as in psql. |
| 2026-11-22 | D-011 updated: collapsing a database in the object tree closes its connection and drops what was loaded below it; expanding it again connects again. |
| 2026-11-22 | D-011 updated: collapsing a server row closes the connections of all its databases the same way; the server connection stays. |
| 2026-11-26 | D-075 added: `Ctrl+Q` in the profiler shows the execution plan of the entry's statement — plain `EXPLAIN`, never `ANALYZE`, fixed options, on a short-lived session in the entry's database; logged parameter values as bind parameters, else the generic plan (PostgreSQL 16+). Profiler only. D-058 updated: the key. |
| 2026-12-02 | D-076 accepted: `Enter` on a result row (`edit_row`, context menu *Edit row…*) edits that row in a scrolling dialog — only when every column comes from one table that has a primary key in the result; `UPDATE` of the changed columns by primary key with bind parameters, then the row is read back by key and replaced in the grid; on the query tab's own connection and transaction; multi-line editor box for a field (`F4`). D-040 updated: table OID and column number of result columns. |
| 2026-12-02 | D-076 implemented and detailed: the table and its primary key are read on the first `Enter` in a result set and kept with it (no key: status line, item off for that result); NULL checkbox at the end of each field's row; dialogs can scroll their fields; `\n` / `\r` / `\t` / `\\` only in fields of values with line breaks or tabs; values cast to the type without its modifier; the dialog stays until the answer; `Enter` in Messages still jumps to the line (`edit_row` there). |

# zerohour — Notes

A plain-language recap of each build phase: what exists, how to run it, and what's worth
remembering.

---

## Phase 1: Core + TUI, local only (done 2026-10-08)

### What was built

**`core/`: the logic, no terminal code** (so the Android app can reuse it later)

| File | What it does |
|---|---|
| `model.rs` | The data types: `Item` (a task or an event), `Priority`, `RepeatRule`, `Completion`. Every item has a UUID, `updated_at`, and a `deleted` flag, so it's ready for sync. |
| `repeat.rs` | Date math: next occurrence of a repeat, days-until countdowns, overdue checks, and parsing typed dates (`12/25`, `+3d`, `fri`...). Has the most tests. |
| `db.rs` | SQLite storage: schema, the migrations table, add/edit/soft-delete, and completing a task (marks it done, logs it, and creates the next instance in one transaction). |
| `stats.rs` | Totals, streaks, completions for each of the last 12 weeks, on-time rate, and the priority breakdown. All of it is computed from the completion log. |
| `theme.rs` | The 7 themes as named color slots. To add a theme, add one entry to `THEMES`. |
| `icons.rs` | Every icon in one table, with Nerd Font, Unicode, and ASCII versions. |

**`tui/`: the terminal app** (the `zerohour` command)

| File | What it does |
|---|---|
| `main.rs` | Reads the flags, opens the database, sets up the terminal, runs the main loop, and always restores the terminal, even after a crash (panic hook). |
| `app.rs` | All app state, plus what each key does. Database errors show as a red status line and never crash the app. |
| `input.rs` | Key bindings for the main and stats screens. |
| `demo.rs` | The sample data for `--demo`. |
| `ui/list.rs` | The main screen, with Tasks on top and Events below. Has a narrow mode for widths under 60 columns. |
| `ui/add.rs` | The add/edit dialog: first Task or Event, then the fields. |
| `ui/stats.rs` | Summary cards, a weekly bar chart, and the priority breakdown. |
| `ui/settings.rs` | The theme picker (live preview), the first-run icon check, and the delete confirmation. |
| `ui/help.rs` | The `?` overlay. |

**Tests:** 59 in total (`cargo test`). They cover leap years, Feb 29, month-end anchoring, year
rollover, every-N intervals, overdue items, events today and yesterday, streaks, time zones,
the database round trips, and a non-database file.

### Commands

```sh
cargo run -p zerohour -- --demo          # try it with sample data (nothing saved)
cargo run -p zerohour                    # real use; data in ~/.local/share/zerohour/zerohour.db
cargo run -p zerohour -- --db test.db    # use a specific database file
cargo test                               # run all tests
cargo clippy --all-targets               # lint
cargo fmt --all                          # format
cargo install --path tui                 # install `zerohour` into ~/.cargo/bin
```

### Keys

`a` add · `space`/`x` complete · `e`/`Enter` edit · `d` delete · `j`/`k` or arrows to move ·
`g`/`G` jump to top/bottom · `p` show passed events · `Tab`/`s` stats · `t` theme · `i` icon mode ·
`?` help · `q` quit

### Decisions made while building (worth knowing)

- **Next date for a repeating task**: the first occurrence that falls after BOTH the old due
  date and today. So a daily task you finish today is next due tomorrow, and a weekly task
  done 3 days early skips to the following week instead of landing on the same date again.
  The plan said `next_occurrence(rule, old_date, today)`, which would return the same date
  for early completions, so this is a small, deliberate refinement. It's in `next_task_date`.
- **"Keep after pass"** only applies to one-off events. Repeating events always roll forward,
  so the form hides that checkbox for them. One-off events that have passed are hidden unless
  the box was ticked; press `p` to see them anyway (so you can still edit or delete them).
- **Streaks** count back from today, or from yesterday if you haven't finished anything today
  yet. The day isn't over, so the streak isn't broken.
- **Stats use your local time zone** to decide which day a completion belongs to. Timestamps are
  stored in UTC.
- **Esc doesn't quit** the app. It closes popups; `q` quits.
- **The Nord theme** uses frost cyan for tasks. A test caught that its blue and purple were too
  similar to tell apart.
- **crossterm** comes in through `ratatui::crossterm` rather than as its own dependency. That
  guarantees it's the same version ratatui uses.

### Save to your personal notes

- **Title:** Run zerohour with sample data
  **Command:** `cargo run -p zerohour -- --demo`
  **When:** to check the layout or themes without touching your real data.

- **Title:** Install zerohour as a command
  **Command:** `cargo install --path tui` (from the project folder)
  **When:** after changes, to update the `zerohour` command in `~/.cargo/bin`.

- **Title:** Where zerohour keeps its data
  **Command:** `~/.local/share/zerohour/zerohour.db` (open with `sqlite3` to inspect)
  **When:** for backups, debugging, or starting fresh (delete the file).

- **Title:** Terminal stuck in a weird mode after a crash
  **Command:** `reset`
  **When:** if any TUI app ever leaves your shell not echoing keys. zerohour has a panic hook to
  prevent this, but it's a good general fix.

- **Title:** Nerd Font icons show as boxes
  **Command:** install a Nerd Font "Mono" variant (e.g. `JetBrainsMono Nerd Font Mono`) and set
  it as the terminal font; or press `i` in zerohour to switch to Unicode/ASCII icons.
  **When:** icons look broken, or columns don't line up.

---

## Phase 2: Optional CouchDB sync (done 2026-10-08)

Sync is **off by default** and only exists in builds made with `--features sync`. A normal
build (`cargo install --path tui`) contains no network code at all and behaves exactly as in
phase 1.

### What was built

**`core/src/sync/`: the sync logic** (no terminal code, so Android can reuse it)

| File | What it does |
|---|---|
| `mod.rs` | The settings (`SyncSettings`: URL, database, username, on/off) and their checks, the error messages (`SyncError`), and the entry points: `test_connection`, `sync_database`, `check_connection`. |
| `transport.rs` | The HTTP layer. A small `Transport` trait, plus the real version using `ureq`. Adds the login and sorts failures into offline, TLS problem, or other. |
| `couch.rs` | The only three CouchDB calls: `GET /{db}`, `_changes`, `_bulk_docs`. Turns 401/403/404 into clear messages. It never creates or deletes databases. |
| `doc.rs` | How an item or completion looks on the server: one JSON document each, `item:<uuid>` / `completion:<uuid>`, in the same formats as SQLite. |
| `merge.rs` | The conflict rules (see below). Pure functions, heavily tested. |
| `store.rs` | The bookkeeping in SQLite: each document's `_rev`, what still needs pushing, and the `_changes` checkpoint. |
| `engine.rs` | One full sync: check, pull, push, and pull+push again if another device wrote in between. |
| `secret.rs` | Where the password lives: OS keyring or a `0600` file, behind a `SecretStore` trait (Android will plug in its Keystore). |
| `fake.rs` | A fake CouchDB in memory, for the tests only. |

**`core/src/db.rs`:** migration 2 adds the `sync_docs` table. It's additive: existing data
is unchanged, and it's created in every build so one database file works in both kinds of
build.

**`tui/`:** `sync.rs` (the background worker and the header status), `ui/sync_settings.rs`
(the settings popup), and new keys in `input.rs` / `app.rs`.

**Tests:** 119 with sync compiled in (`cargo test --features sync`), 66 without. None needs a
real server: the sync tests run two simulated devices against the fake CouchDB, and recorded
response shapes (`core/src/sync/fixtures/`) check that real CouchDB answers parse.

### How a sync works (plain language)

1. **Check** that the database exists and the login works.
2. **Pull**: ask the server "what changed since checkpoint X?" (`_changes?since=X`), merge each
   document into SQLite, and save the new checkpoint in the *same* transaction, so a crash can
   never skip changes.
3. **Push**: send every item whose `updated_at` differs from the version last synced, plus
   every completion the server doesn't have (`_bulk_docs`). Each update carries the `_rev` we
   last saw. If someone else wrote first, CouchDB answers "conflict", and we pull and push again.

### Decisions made while building (worth knowing)

- **Conflict rules:** the newest `updated_at` wins the whole item. Deletes are sticky (an edit
  elsewhere can't bring a deleted item back). Completion is sticky (an edit elsewhere can't
  reopen a completed task). When the timestamps are equal, every device picks the same winner.
- **Clock skew protection:** an edit is always stamped at least 1 ms after the version it
  replaces (`model::next_updated_at`), so an edit you make after seeing a version always wins
  over it, even if your clock is behind. The status line and settings warn when your clock is
  more than a minute off from the server's.
- **Derived IDs:** completing a repeating task gives the next instance and the completion
  entry IDs computed from the old task's ID (UUID v5). If two offline devices complete the same
  task, they create the *same* rows, which merge into one.
- **Deleting a document in Fauxton** (CouchDB's web UI) soft-deletes the item on your devices,
  and the soft-deleted version goes back to the server. Completions are append-only, so a
  deleted completion is simply uploaded again.
- **Demo mode never syncs**, even with `--db`, so sample data can't reach your server.
- **ureq instead of reqwest:** a small blocking HTTP client with no hidden async runtime.
  TLS is rustls with Mozilla's root certificates, which works with Tailscale's Let's Encrypt
  certificates. A self-signed certificate would need the OS trust store (not added yet).
- **The `keyring` cargo feature** is separate from `sync`, so the Android app can use sync
  without it. The TUI's `sync` feature turns both on.
- **The documents on the server are not encrypted.** Use your own server, over https or a
  private network.
- **Second devices should start empty**: sync merges everything, so identical items typed on
  two devices before syncing will show up twice.

### Keys (sync builds)

`r` sync now · `c` sync settings (in the popup: `↑↓` move, `Space` on/off, `Enter` to choose
Save / Test connection / Reset sync state, `Esc` close)

### Commands

```sh
cargo install --path tui --features sync          # install zerohour WITH sync
cargo run -p zerohour --features sync             # run with sync
cargo test --features sync                        # all tests, including sync
cargo clippy --all-targets --features sync -- -D warnings
cargo tree -p zerohour -e normal | grep -E 'ureq|rustls|keyring'   # nothing = local-only build
```

### Save to your personal notes

- **Title:** Install zerohour with sync
  **Command:** `cargo install --path tui --features sync` (from the project folder)
  **When:** on every device that should sync. Without the flag you get the local-only app.

- **Title:** Create the zerohour CouchDB database and user
  **Command:** see "Server setup (once)" in README.md (three `curl` commands, or Fauxton)
  **When:** once, before switching sync on for the first time. zerohour never creates databases.

- **Title:** Adding a new device to sync
  **Command:** install with `--features sync`, press `c`, fill in the settings, **Test
  connection**, switch on, **Save**. Do this *before* adding any tasks on the new device.
  **When:** setting up a laptop, desktop, or (later) the phone.

- **Title:** Where the sync password is stored
  **Command:** OS keyring (service "zerohour"), or `~/.config/zerohour/sync-password` if there
  is no keyring. The settings screen (`c`) shows which.
  **When:** changing the password, or cleaning up a machine.

- **Title:** Sync looks stuck or confused
  **Command:** `c` → **Reset sync state** → `y`, then `r`
  **When:** after restoring a backup, or if the server's database was recreated. Your data isn't
  touched; the next sync compares everything again.

---

## Scheduling: layout, calendar, due times, weekday repeats (done 2026-10-09)

Branch `feature/schedule`, built on top of `feature/sync`.

### What was built

| Where | What it does |
|---|---|
| `CLAUDE.md` | The working rules for this project (branch rules, checks with and without sync, testing only on copies of the database...). |
| `tui/src/ui/list.rs` | Tasks and Events split the height 50/50 (each box gets at least 5 lines when there's room). `v` switches to "fit", the old layout. Saved as `layout`. |
| `core/src/calendar.rs` | Month-grid math: which date goes in which of the 6×7 cells, Sunday- or Monday-first, moving by days and months. Shared with Android later. |
| `tui/src/ui/calendar.rs` | The date picker popup (Ctrl+D / F2 on the date field), plus mouse clicks and the scroll wheel while it's open. |
| `core/src/clock.rs` | Times of day: parsing "2pm"/"14:30", 12/24-hour display (`time_format`), "in 3h" texts. |
| `core/src/db.rs` | Migration 3: `items.due_time` (local "HH:MM", NULL = no time). |
| `core/src/repeat.rs` | Time-aware overdue (`is_overdue` now takes the local date-time), `next_instance_date` (the date+time rule), weekday-set occurrences, `scheduled_on_or_after` (moving a start date onto a repeat day). |
| `core/src/model.rs` | `DaySet` (7 bits, Monday = bit 0) and `RepeatRule::Weekdays`, stored as `days:mon,tue,wed,thu`. |
| `core/src/sync/doc.rs` | Document `v: 2` for items with a due time or weekday repeat; everything else stays `v: 1`. |

**Tests:** 102 without sync, 159 with (`cargo test --features sync`).

### Decisions made while building (worth knowing)

- **Wall-clock times.** A due time is stored as plain local time ("14:00"), not UTC. On a day the
  clocks change, an "in 3h" can be off by an hour; nothing else is affected.
- **The date+time rule** for the next instance: the first occurrence strictly after both the old
  due date+time and now. Example: a daily 2 PM task due yesterday, done at 10 AM today, is next due
  today at 2 PM; done at 3 PM, tomorrow. Tasks without a time keep the old date-only rule exactly.
- **Weekday repeats never back-fill.** Missing Tuesday and Wednesday doesn't create two tasks; you
  get one overdue task, and completing it moves to the next scheduled day after now.
- **Completing early** (e.g. Sunday, for Monday's) counts as doing Monday's, so the next one is
  Tuesday.
- **All seven days** saves as plain "daily", which every build understands.
- **Older builds and weekday repeats.** An older zerohour can't read `days:...` from the database,
  so it refuses to open a file that contains one ("bad data"), rather than guessing. Over sync,
  older builds just skip those items (document `v: 2`).
- **Mouse capture** is only on while the calendar is open, so selecting text with the mouse works
  everywhere else in the app.
- **`complete_task` and `stats::compute`** now take the local date-time instead of just today's
  date, because overdue depends on the time.

### Keys

`v` layout (split / fit) · `T` 12/24-hour times · in the add dialog: `Ctrl+D` / `F2` calendar,
`Space` toggles a day · in the calendar: arrows/`hjkl`, `PgUp`/`PgDn`, `t` today, `w` week start,
`Enter` pick, `Esc` close, mouse click / scroll wheel

### Save to your personal notes

- **Title:** Back up the zerohour database before trying a new build
  **Command:** `mkdir -p ~/zerohour-backups && cp -p ~/.local/share/zerohour/zerohour.db ~/zerohour-backups/zerohour-$(date +%Y%m%d-%H%M%S).db`
  **When:** before running a version with a new database migration (like this one, schema 3).

- **Title:** Try a new build on a copy of your data
  **Command:** `cp ~/zerohour-backups/<backup>.db /tmp/z-test.db && ./target/debug/zerohour --db /tmp/z-test.db`
  **When:** to check a new version against your real items without touching the real file.

- **Title:** A task every Mon–Thu at 2 PM
  **Command:** `a` → Task → title → Due time `2pm` → Repeat `←→` to "Mon–Thu" → `Enter`
  **When:** recurring work-day tasks. Completing Thursday's makes Monday's.

### The desktop `zerohour remind` command (Phase 4, now built)

This was planned here; it is now built (see "Phase 4, step 1" at the end). Two things changed
from this plan:

- The de-duplication table is `reminders_sent (key, fire_at, sent_at)`, keyed on the planner's
  own `Reminder::key()` (which already names the item and the kind), not
  `(item_id, kind, fire_at, sent_at)`.
- **ntfy is dropped from the plan for the desktop**: the phone already notifies on its own (the
  Android app plans the same reminders), so ntfy would mostly send the same reminder twice, and it
  would need network code, a server, a topic and a token.

---

## Title banner (done 2026-10-09)

Branch `feature/banner`. A big "zerohour" above the Tasks box, modeled on tuxwire's banner (art
hard-coded as text lines, no figlet library), plus a tagline.

### What was built

| Where | What it does |
|---|---|
| `core/src/banner.rs` | The letters, in two fonts: a 3-row half-block design (`▀ ▄ █`, 31 columns) for Nerd/Unicode icon modes, and figlet's `smslant` (4 rows, 37 columns, plain ASCII) for ASCII mode. |
| `core/src/theme.rs` | `Rgb::lerp`: mixes two theme colors, for gradients. |
| `tui/src/ui/banner.rs` | When to show it (`fits`), the accent→banner_end gradient, and the tagline. |
| `tui/src/ui/list.rs` | Puts the banner above the Tasks box; the 50/50 split shares what's left. |

### Rules worth knowing

- **Shows only when** the terminal is at least 30 rows tall, not in narrow mode (60+ columns),
  and `b` hasn't switched it off. Then it costs 4 rows (5 in ASCII mode), tagline included.
- **Colors** are a left-to-right gradient from the theme's `accent` slot to its `banner_end` slot
  (until 2026-11-03 it ended in `event`; see "Orange banner, soft red Events" below), so every
  theme has its own, and nothing is hard-coded.
- **Tagline:** the soonest visible upcoming event: "X is today!", "1 day to X", "N days to X";
  today's date if there's none. Hidden events and passed ones (`p`) are skipped.
- The `zerohour` title in the top border stays.

### Keys

`b` banner on/off (saved as `banner` = on|off, default on)

### Save to your personal notes

- **Title:** Regenerate figlet text for a banner
  **Command:** `figlet -f smslant zerohour` (list fonts: `ls /usr/share/figlet/fonts`)
  **When:** making ASCII art for a project's title; paste the output into the source as a constant.

## Demo data for screenshots (done 2026-10-09)

`zerohour --demo` now shows a fuller, entirely fictional sample set (no real names, places,
employers or servers), built so the main screen and the stats screen both look populated.

### What was built

| File | What it does |
|---|---|
| `tui/src/demo.rs` | The sample data. `seed(db, now)` takes the local date and time as a parameter, so tests can seed the demo as of any moment. |
| `tui/src/main.rs` | Passes `local_now()` to `seed`; new tests check that `--demo` never returns a sync path. |

- **Tasks (8):** High, Medium and Low; one due later today at a set time ("in 2h"), one
  overdue (due yesterday), "Submit weekly report" repeating Mon–Thu at 2:00 PM, one with notes,
  one with no date.
- **Events (5):** Christmas (yearly), a product launch, a monthly book club, a concert and a
  trip. Every event is stored at its *next* occurrence, so none is ever in the past.
- **History:** completions from the Monday that starts the oldest bar on the stats chart up to
  yesterday (12 weeks), shaped by a per-week load × per-weekday shape (Sundays are off). Gives
  ~90 completions, a current streak of exactly 9 days (also the best), ~7% late, and a priority
  mix of about 40% Medium, 35% High, 25% Low.

### Rules worth knowing

- **Never in the past:** the due-today task falls back to 11:59 PM late in the evening; the
  weekly report moves to the next Mon–Thu once 2:00 PM has passed, so the overdue task stays
  the only one.
- **Nothing is completed "today"**, since a completion later than now would be in the future.
  The streak counts back from yesterday, which is how the stats screen treats an unfinished day.
- **Safety is unchanged:** `--demo` alone uses an in-memory database; with `--db` it seeds that
  file. Either way demo mode never syncs, and the keyring/password file are only looked at from
  the sync screen, which demo mode blocks.
- Tests seed at fixed moments (a Monday morning, a Thursday afternoon, a late Sunday, Dec 26,
  Jan 1) and check: no past events, exactly one overdue task, history spanning the 12 charted
  weeks, streak 9, and the priority mix. One more test builds the real `App` and checks the
  stats it would draw.

### Save to your personal notes

- **Title:** Take zerohour screenshots with sample data
  **Command:** `cargo run -p zerohour -- --demo` (then `Tab` for the stats screen)
  **When:** for README images or to check a theme; the data is fictional and always current.

---

## Phase 3, step 1: shared screen logic in core (done 2026-10-22)

Branch `feature/core-view`. Preparation for the Android app: everything that decides *what*
the screens show moved from `tui/` into `core/`, so the phone can't drift from the terminal.
Nothing changes on screen.

### What was built

| Where | What it does |
|---|---|
| `core/src/theme.rs` | `Slot`: the *name* of a theme color (`Danger`, `Muted`...), and `Theme::slot` to look it up. Shared code says "draw this in Danger"; each app picks the actual color. |
| `core/src/view.rs` | The main screen's content: which tasks and events are listed and in what order (`open_tasks`, `event_rows`), the "due in 3d" / "78 days" texts and their color slots (`due_label`, `countdown_label`), the banner tagline, and small texts (dates, repeat labels). |
| `core/src/form.rs` | The add/edit form: the values as typed (`FormInput`), which fields appear, the repeat choices with the weekday presets, validation (`validate` → `FormData`), and the date/time previews. |
| `core/src/calendar.rs` | `WeekStart::weekdays`: the day order for the day checkboxes. |
| `tui/` | Calls the above. The TUI's `Form` now holds a core `FormInput` plus what only the terminal needs (focus, cursor, error line, calendar popup). |

**Tests:** 150 without sync, 208 with. The column-alignment tests now check core's labels.

### How "identical output" was checked

Before the change, a temporary test (never committed) drew about 47,600 screens:
- **Screens:** main, stats and the add/edit form, with demo data plus extra edge cases.
- **Variations:** 3 dates, 3 icon modes, 12/24-hour times, 2 themes, 6 terminal sizes, with
  and without passed events, and different selected rows.
- **Recorded:** every cell's character, colors and bold/italic, plus each form's validation
  result.

After each commit the same screens were drawn again and compared: all identical, with and
without sync.

### Decisions for Phase 3 (Android)

- **Sync password on Android**: kept on the Kotlin side, encrypted with a key that lives in the
  Android Keystore, and passed into Rust for each sync (`sync_database(..., password, ...)`).
  The phone doesn't implement Rust's `SecretStore` trait. That trait (OS keyring or `0600`
  file) stays a desktop thing. Android builds core with `sync` but without `keyring`.
- **Phone sync is https only**: no plain `http://`, not even on a private network.
- **Demo data** will move into core and be used only by Android *debug* builds, in memory,
  never syncing.
- **Touch**: one tap opens edit; swipe right completes; swipe left asks before deleting; the
  checkbox only shows state.
- **Reminders**: the core reminder planner (migration 4) and Android alarms are the *last* step
  of Phase 3. The desktop `zerohour remind` command and ntfy stay in Phase 4.
- **No machine-specific paths** (JDK, SDK) in committed files: environment variables or a
  git-ignored file only. Signing keys and keystores stay out of git.

---

## Phase 3, step 1b: demo data in core (done 2026-10-22)

Branch `feature/core-demo`. The `--demo` sample data moved from `tui/src/demo.rs` to
`core/src/demo.rs`, so the Android debug builds can show exactly the same tasks, events and
stats history. Nothing changes on screen.

### What was built

| Where | What it does |
|---|---|
| `core/src/demo.rs` | The seeder, unchanged in content. `seed(db, now, tz)` now also takes the time zone (like `stats::compute`), so core never reads the machine's zone, and it returns core's `DbError` instead of `anyhow`. |
| `tui/src/main.rs` | Calls `zerohour_core::demo::seed(&db, local_now(), &Local)`. The test that needs the TUI's `App` (`app_shows_the_same_stats`) moved here. |
| `docs/BUILD_PLAN.md` | Phase 3 now says the Android app is its own repository, `zerohour-android`, pinning core by commit. |

**Tests:** 150 without sync, 208 with (the same totals: five demo tests moved from `tui` to
`core`). The core demo tests now run in UTC and a fixed UTC−6 zone instead of the machine's.

### How "same data, same screens" was checked

- A temporary test (never committed) seeded the old TUI seeder and the new core one side by side
  at 3,365 moments spread over two years, in three time zones (Denver, Berlin, Auckland, so
  daylight-saving changes are covered), and compared every item and completion field except the
  random IDs: all identical.
- The old (`f372000`) and new release binaries ran `--demo` in tmux at 120×45 and 50×40, and the
  main and stats screens were captured with colors: identical.

### Decisions made while building (worth knowing)

- **Time zone as a parameter.** The TUI passes `chrono::Local`, which is what it used before, so
  `--demo` behaves exactly as it did. Android will pass `Local` too.
- **The reminder planner (migration 4) is not part of this.** It comes with the reminders step
  at the end of Phase 3, with a backup of the real database first.

---

## Phase 3, step 11a: the reminder planner in core (done 2026-10-22)

Branch `feature/reminders`. Core now works out *which reminders are due when*; the Android app
turns that into alarms and notifications. Nothing changes in the terminal app yet (its
`zerohour remind` command is Phase 4).

### What was built

| File | What it does |
|---|---|
| `core/src/reminders.rs` | `ReminderSettings` (load and save, with defaults and checks) and the planner, `plan(items, now, until, settings, time_format)`, which returns the reminders after `now` and up to `until`, earliest first. |
| `core/src/db.rs` | Four new setting keys: `reminders.enabled`, `reminders.lead_minutes`, `reminders.day_time`, `reminders.overdue_digest`. |

### What gets a reminder

- **A task with a due time:** at that time ("Due 2:00 PM"), plus `lead_minutes` earlier if set
  ("Due in 15 min (2:00 PM)"). A lead time can cross midnight.
- **A repeating task with a due time:** also at each later scheduled time while it stays open. A
  missed Monday 2 PM "Fill Out Your Timesheet" (Mon–Thu) still reminds on Tuesday at 2 PM. Every
  reminder names the stored open instance, so completing it creates the next one as usual.
- **A task due on a day without a time:** once, at `day_time` (09:00) on that day ("Due today").
  Only its open instance; once the day is over it is just overdue.
- **The overdue digest** (off by default): once a day at `day_time`, the tasks overdue at that
  moment ("3 overdue tasks", up to five titles then "and N more"). Not about one task, so it has no
  "Done".
- **Never:** completed or deleted tasks, tasks without a date, and events (a "morning of" event
  notice could be a separate, off-by-default setting later).

### Rules worth knowing

- **Only the future.** Nothing at or before "now" is returned, so a device that was off when a
  reminder was due never gets it replayed.
- **Floating times.** Reminders are local wall-clock times with no time zone, like due times.
  The app turns them into real moments with the device's current zone. On Android that is
  `java.time`: a time inside the spring-forward gap fires just after it, a time in the fall-back
  overlap fires at the first of the two, and after a time-zone change "2 PM" is 2 PM in the new
  zone.
- **Settings are per device.** They live in the `settings` table, which is never synced.
  Reminders are off until switched on; lead time 0 (stored 0–1440, anything else counts as 0);
  day time 09:00; digest off. Values that aren't understood fall back to the defaults.
- **`Reminder::key()`** ("item|Kind|2026-10-26T14:00") names a reminder the same way every time
  it is planned, so an app can schedule it exactly once and cancel the ones no longer planned.
- **No migration 4 now.** The `reminders_sent` table was for de-duplicating a command that polls
  every minute; an app that schedules alarms doesn't need it. It stays with the Phase 4 desktop
  command. Checked: no build, branch or database has ever used number 4, and the real database is
  at schema 3.
- **No sync change.** Reminders are worked out from items; no new document fields, no `v` bump.

### Save to your personal notes

- **Title:** Run only the reminder tests
  **Command:** `cargo test -p zerohour-core reminders`
  **When:** after changing anything in `core/src/reminders.rs` or the repeat rules.

---

## Phase 4, step 1: desktop reminders, `zerohour remind` (done 2026-10-23)

Branch `feature/desktop-remind`. The desktop now pops up the same reminders as the phone (core's
planner), when you're at the desk. The desktop is never required: on days at work the phone
covers you, and the desktop skips what it missed instead of replaying it.

### What was built

| Where | What it does |
|---|---|
| `core/src/db.rs` | Migration 4: the `reminders_sent (key, fire_at, sent_at)` table, local and never synced, plus `reminder_was_sent`, `record_reminder_sent`, `prune_reminders_sent`. |
| `tui/src/remind.rs` | One run: the 15-minute window, "already shown?", recording only after a successful send, pruning after 7 days, and the `--dry-run` preview. Works through a `Notifier` trait, so tests use a fake. |
| `tui/src/notify.rs` | The real `Notifier`: runs `notify-send --app-name=zerohour -- <title> <body>`. |
| `tui/src/units.rs` | The systemd user service (oneshot) and timer (every minute, `AccuracySec=1s`, `Persistent=true`) that `--print-units` / `--print-unit` print. |
| `tui/src/main.rs` | The `remind` subcommand; `--db` now works before or after it; the lock file. |
| `tui/src/ui/reminders.rs` | The Reminders popup (`n`): on/off, early (lead) time, day time, overdue list, and a test notification. Saved as you change it. |
| `core/src/icons.rs` | A `Reminder` (bell) icon for the popup title. |

**Tests:** 126 in core and 84 in the TUI without sync; 176 and 92 with sync. The runs use fixed local
times and a fake notifier; one test upgrades a version-3 database and checks every row is
untouched and only the new table was added.

### How one run works (plain language)

1. Take the local time now, and the local time it was 15 real minutes ago.
2. Ask the planner for the reminders in between, using this computer's settings.
3. For each one: already in `reminders_sent`? Skip. Otherwise show it; only if that worked,
   write its key to `reminders_sent`.
4. Forget records more than 7 days old, and exit.

### Decisions made while building (worth knowing)

- **Grace window: 15 minutes, a constant.** A reminder is shown if a run happens within 15
  minutes of its time. Waking the computer after an hour or after days shows nothing old.
- **The window is safe on the nights the clocks change.** Its start is the earlier of "now minus
  15 minutes on the clock" and "the clock 15 real minutes ago". In spring, a 02:30 reminder (a
  time that never shows on the clock) is still shown at 03:00; in fall, the repeated 01:30 is
  shown once.
- **A failed send is not recorded.** No D-Bus session, no notification daemon, or no
  `notify-send`: the run prints one line and exits 0 (nobody is at this desktop, which is not an
  error), and the next run tries again while the reminder is under 15 minutes old. Only a database
  or flag problem exits 1.
- **One run at a time**: a lock file next to the database (`zerohour.db.remind-lock`, empty). A
  second run at the same moment (one by hand, one from the timer) skips instead of showing a
  reminder twice. The operating system frees the lock when the process ends, even after a crash.
- **Notifications are persistent** (no expire time is passed); the daemon decides what to do.
- **No "Done" button in v1.** `notify-send` must keep running until the button is clicked, which
  doesn't fit a command that sends and exits. Complete the task in the app (or on the phone).
- **Nothing syncs here.** `reminders_sent` and the `reminders.*` settings are per device. The
  sync documents didn't change (no `v` bump). The Android repo doesn't change unless it re-pins
  core; then its database just gets the empty table.
- **`--print-units` never opens the database**, and never writes a file: you save the units.
- **The test notification** in the popup runs `notify-send` while the app waits; it returns as
  soon as the daemon has taken the notification.

### Possible later additions

- **Skip popups when you're away** (screen locked, or idle for N minutes), off by default. The
  practical way is logind's `LockedHint` / `IdleHint` through `loginctl`; it only works if the
  lock screen sets them, which needs a test first (lock for a minute while a timer records them).
- **A "Done" button**, if wanted later: it needs a process that stays alive until the click (for
  example a transient unit per notification).

### Commands

```sh
zerohour remind --dry-run                         # what would be shown now, and the next 24 hours
zerohour remind                                   # show what is due now (the timer runs this)
zerohour remind --print-units                     # print both systemd unit files
zerohour remind --print-unit service > ~/.config/systemd/user/zerohour-remind.service
zerohour remind --print-unit timer   > ~/.config/systemd/user/zerohour-remind.timer
systemctl --user daemon-reload && systemctl --user enable --now zerohour-remind.timer
systemctl --user list-timers zerohour-remind.timer   # when it runs next
journalctl --user -u zerohour-remind -f              # what it showed, live
cargo test -p zerohour remind                     # just the remind tests
```

### Keys

`n` Reminders (in the popup: `↑↓` move, `Space` on/off, `←→` change, a digit or `Enter` on Day
time to type one, `Enter` on the test button, `Esc` close; every change is saved at once)

### Save to your personal notes

- **Title:** Turn on zerohour desktop reminders
  **Command:** `n` in zerohour → Reminders on → test notification; then
  `zerohour remind --print-unit service > ~/.config/systemd/user/zerohour-remind.service`,
  the same with `timer`, and `systemctl --user daemon-reload && systemctl --user enable --now zerohour-remind.timer`
  **When:** once per computer that should pop up reminders (after `cargo install --path tui`).

- **Title:** Why didn't a zerohour reminder pop up?
  **Command:** `zerohour remind --dry-run` and `journalctl --user -u zerohour-remind`
  **When:** a reminder seems missing. "already shown" = it was shown; nothing listed = check the
  task's time and that reminders are on (`n`).

- **Title:** systemd user services can't show notifications
  **Command:** `systemctl --user show-environment | grep DBUS`; if empty, add
  `exec-once = dbus-update-activation-environment --systemd DBUS_SESSION_BUS_ADDRESS WAYLAND_DISPLAY`
  to `hyprland.conf`
  **When:** a user service or timer should pop up notifications but `notify-send` from it fails.

- **Title:** Stop zerohour desktop reminders
  **Command:** `systemctl --user disable --now zerohour-remind.timer` (or switch them off with `n`)
  **When:** on a computer that shouldn't remind any more.

---

## Due today is not late (done 2026-10-30)

Branch `feature/due-today-not-late`. A task with a due time (say 2:00 PM) no longer turns overdue
when that time passes. Like a task without a time, it's on time for its whole due day and turns
overdue at midnight. Reminders at the due time are unchanged.

### What changed

| Where | What it does now |
|---|---|
| `core/src/repeat.rs` | `is_overdue`: one rule for every task, overdue once the due date is before today. The due time is ignored. |
| `core/src/view.rs` | `due_label`: after the time on its due day, "today 2:00 PM" / "today 14:00" (narrow: "today") in `Warn`, the normal due-today color, with no marker. From the next day, a timed task uses the untimed forms: "! 1d overdue" / "!1d" in `Danger`. Before the time, the countdown is as before ("in 1m" at 13:59:00, "in 0m" from 13:59:01, "today 2:00 PM" from 14:00:00). |
| Follows from `is_overdue` | The red title, the stats Overdue count, `was_overdue` on new completions (so the on-time rate), and the overdue digest (a task due at 8:00 today is in tomorrow's digest, not today's). |
| Unchanged | Sorting (priority, date, time, title), the reminder planner's due-time and early reminders, the next-instance rule for repeating tasks, the demo data, sync documents. |

**Tests:** 131 in core and 84 in the TUI without sync; 181 and 92 with sync. New ones use fixed times:
2 PM, 11:59 PM, 12:00 AM, and both 2026 daylight-saving nights (Mar 8, Nov 1).

### Decisions made while building (worth knowing)

- **Stored completions are left alone.** No migration and no backfill. `was_overdue` is decided once,
  at completion. Older builds marked a timed task done after its time (but on its due day) as late,
  so those entries still count as late in the on-time rate. Only completions from now on use the
  new rule. A backfill wouldn't sync anyway: completions are append-only.
- **Mixed builds disagree until all are updated.** A device still on an older build shows the task in
  red after its time and logs a late completion. Nothing in the sync format changed (no `v` bump).
- **Android** needs a re-pin of core and a rebuild, with no FFI or Kotlin changes (the FFI calls
  `due_label`, `task_title_slot`, `stats::compute`, the planner and `complete_task`, which carry the
  new rule). The current pin predates migration 4, so the re-pin also adds the empty
  `reminders_sent` table to the phone's database.

### Save to your personal notes

- **Title:** Check the "due today is not late" rule
  **Command:** `cargo test -p zerohour-core overdue` and `cargo test -p zerohour-core view::`
  **When:** after touching `repeat::is_overdue` or the due labels in `core/src/view.rs`.

---

## Nth-weekday repeats (done 2026-11-03)

Branch `feature/nth-weekday`. A repeat rule for "the Nth weekday of a month", for tasks and events:
Thanksgiving (4th Thursday of November), Memorial Day (last Monday of May), Labor Day (1st Monday of
September), Mother's Day (2nd Sunday of May), or "the 1st Friday of every month".

### What was built

| Where | What it does |
|---|---|
| `core/src/model.rs` | `Ordinal` (1st to 4th, or last) and `RepeatRule::NthWeekday { nth, weekday, month }` (`month: None` = every month). Stored as `nth:4:thu:nov` or `nth:1:fri:monthly` in the existing `repeat` column. Labels: "4th Thu of Nov", "every 1st Fri". |
| `core/src/repeat.rs` | `nth_weekday_in` (the date of the Nth weekday in one month) and the branch in `first_on_or_after`, so `next_occurrence`, `next_task_date`, `next_instance_date`, event countdowns and the reminder planner all handle the rule. `scheduled_on_or_after` moves a start date onto the rule. |
| `core/src/sync/doc.rs` | `DOC_VERSION` is 3. Items with an Nth-weekday repeat are written as `v: 3`; all others keep `v: 1` or `v: 2`. |
| `core/src/form.rs` | The "nth weekday" choice (after yearly; "pick days" stays last) with three rows: On the / Weekday / Month. Plus one way to handle every field: `FormInput::step_choice(field, forward)`, `Field::is_choice()`, `FormInput::field_value(field)`, and `FormInput::preview(field, today, time_format)`. |
| `tui/src/ui/add.rs` | Uses those for every choice field and preview, so the new rows need no terminal-only code. |

**Tests:** 152 in core and 88 in the TUI without sync; 204 and 96 with sync. All use fixed dates:
Thanksgiving 2026 to 2030, the last Monday of May (the 4th in 2026, the 5th in 2027 and 2028), no
5th Friday in Feb 2026, Feb 29 2028 as the last Tuesday of February, month and year-end rollover,
tasks done early, on time and late, both 2026 clock-change Sundays, every rule string round-tripping,
and the form flow through the keys.

### Decisions made while building (worth knowing)

- **No "5th".** The 1st to 4th exist in every month (even February has 4 of each weekday); a 5th
  only in some. "Last" is the 5th when there is one, else the 4th.
- **Every matching date is an occurrence**, like weekday sets: no anchor to drift from. Completing a
  task (early, on time or late) gives the first occurrence after both its old due date and now, so
  Thanksgiving done a week early is next due next year's Thanksgiving.
- **Start dates move forward** on save, like weekday repeats: Nov 19 2026 (the 3rd Thursday) saves as
  Nov 26; an empty date becomes the next occurrence. The date preview says so.
- **The rows fill in from a full date only.** Picking "nth weekday" with `2026-11-26` in the date field
  gives 4th / Thu / Nov (days 29 to 31 give "last"). A short form like `11/26` or `fri` depends on
  today's date, which `step_choice(field, forward)` doesn't get, so the rows keep their values (a
  blank form starts at "every 1st Mon").
- **Weekdays cycle Monday first** in the Weekday row (core has no week-start setting). It wraps, so
  only the starting point differs from the day checkboxes.
- **Previews keep each date in one piece**: the dates use non-breaking spaces, so a narrow screen
  wraps between dates ("→ Thu Nov 26 2026," / "Thu Nov 25 2027") instead of inside one.
- **Sync is `v: 3`, not `v: 2`.** A build that knows v2 would accept a v2 document, fail on the unknown
  `nth:` repeat and drop it as broken, without a word. As v3 it is skipped as newer, with "N synced
  item(s) need a newer zerohour; update this device." After updating, the item arrives when it's next
  edited, or right away after *Reset sync state*.
- **Older builds and the database.** No migration. An older zerohour opened on a database that holds
  an `nth:` rule refuses it ("bad data"), the same as for weekday rules. That only matters when going
  back to an older version.
- **`--demo` is unchanged.**

### Android

Re-pin core, then mirror the new fields in `zerohour-ffi/src/form.rs` (its matches on core's `Field`
are exhaustive) and add them to the choice branch in `FormScreen.kt`. With the new core methods, the
FFI's `step_choice` and `view()` can call core for every field instead of matching each one.

### Save to your personal notes

- **Title:** Add Thanksgiving (or any "Nth weekday" holiday) to zerohour
  **Command:** `a` → Event → title → Date `2026-11-26` → Repeat `→` to "nth weekday" (rows fill in
  as 4th / Thu / Nov) → `Enter`
  **When:** holidays that fall on a weekday rather than a fixed date. Memorial Day: last / Mon / May.

- **Title:** A task on the first Friday of every month
  **Command:** `a` → Task → title → Repeat "nth weekday" → On the `1st`, Weekday `Fri`, Month `every month` → `Enter`
  **When:** monthly routines tied to a weekday (leave the date empty: it fills in the next one).

- **Title:** Check the Nth-weekday rule
  **Command:** `cargo test -p zerohour-core nth` and `cargo test -p zerohour nth_weekday`
  **When:** after touching `repeat.rs`, the rule's strings in `model.rs`, or the form rows.

---

## Orange banner, soft red Events (done 2026-11-03)

Branch `feature/orange-palette`. The banner fades to orange, and the Events section is no longer
pink. No migration, no sync change: themes are code, not data.

### What changed

| Where | What it does |
|---|---|
| `core/src/theme.rs` | A new slot, `banner_end` (`Slot::BannerEnd`): the right end of the banner's gradient. Each theme's orange, except Gruvbox (its accent is already orange), which ends in its yellow `#fabd2f`. |
| `core/src/theme.rs` | New Events colors: a soft red in six themes (Everforest `#f5b5a8`, Dracula `#e08585`, Gruvbox `#e7867a`, Catppuccin `#f2cdcd`, Nord `#d8a0a0`, Solarized `#ef7a6a`); Tokyo Night keeps its lavender `#bb9af7`. |
| `core/src/theme.rs` tests | Event vs danger must score over 100 (like task vs event); the banner's two ends over 60. |
| `tui/src/ui/banner.rs` | The gradient goes from `accent` to `banner_end`. |

### Rules worth knowing

- **Why a separate slot:** the banner used to end in the Events color, so making Events red would
  have made the banner red. Now the two are independent.
- **"Clearly different"** in the theme tests is the sum of the red, green and blue differences.
  Over 100 for task vs event and event vs danger. The old Everforest (97) and Solarized (96) Events
  colors were too close to danger by that measure.
- **The banner-ends test uses 60**, not 100: it only guards against a flat banner, and Gruvbox's
  orange to yellow scores 87.
- The danger slot is unchanged, so overdue tasks and High priority look the same as before.

### Android

After re-pinning core, the FFI's banner (`zerohour-ffi/src/screen.rs`, which works out each
column's color) should fade to `banner_end` instead of `event`, with its gradient test updated;
the theme export can add `banner_end` if the app wants it. The new Events colors arrive with the
re-pin on their own.

### Save to your personal notes

- **Title:** Compare zerohour themes side by side
  **Command:** `./target/debug/zerohour --demo`, then `t` and move through the list
  **When:** checking a palette change; the demo has overdue, High-priority and event rows.

- **Title:** Run only the theme tests
  **Command:** `cargo test -p zerohour-core theme`
  **When:** after changing any color in `core/src/theme.rs`.

## Next due on top, blue low priority (done 2026-11-12)

Branch `feature/sort-and-blue`. No migration, no sync change: the order and the colors are code,
not data.

### What changed

| Where | What it does |
|---|---|
| `core/src/view.rs` `open_tasks` | New order: due date (no date last) → due time (timed first) → priority (High first) → `created_at` (oldest first). Overdue tasks are simply the earliest dates, so they need no rule of their own. |
| `core/src/view.rs` `priority_slot` | Low is `Slot::Info` instead of `Slot::Muted`. |
| `core/src/theme.rs` | A new slot, `info` (`Slot::Info`): each theme's blue. Everforest `#7fbbb3`, Dracula `#8be9fd` (cyan; Dracula has no blue), Gruvbox `#83a598`, Catppuccin `#89b4fa`, Nord `#81a1c1`, Solarized `#268bd2`, Tokyo Night `#7aa2f7`. |
| `core/src/theme.rs` tests | Info vs warn and info vs danger must each score over 100. |
| `tui/src/ui/stats.rs` | "By priority" asks `view::priority_slot` instead of naming its own slots. |

### Rules worth knowing

- **The title is no longer a tie-break.** Two tasks with the same date, time and priority are listed
  oldest first, so a new task goes below the old ones instead of jumping in alphabetically.
- The overdue digest (`reminders.rs`) uses `open_tasks`, so its body lists the longest overdue first.
- In Nord, Solarized and Tokyo Night the blue is the same color as the accent: they have one blue.

### Android

After re-pinning core: `ColorSlot` gains `Info` and `ThemePalette` gains `info` in the FFI, plus the
Kotlin colour lookup. The new order needs no Android code; the FFI test that expected the demo's
first task to be High needs updating.

### Save to your personal notes

- **Title:** Run only the task-order tests
  **Command:** `cargo test -p zerohour-core tasks_`
  **When:** after changing how the task list is sorted.

## Events that run for days, and repeating tasks with an end (done 2026-11-22)

Branch `feature/daily-reminder-range`, off master. It replaces the earlier "Remind N days" design
(branches `feature/event-daily-reminders` and `feature/task-daily-reminders`, left as they are). An
event can have an end date: it runs from its date through that day, with one reminder a day, and
Space stops that for the year. A repeating task can have an "until" date. Core and the TUI are done;
Android comes later.

### What was built

| Where | What it does |
|---|---|
| `core/src/db.rs` | Migration 5 kept exactly as the test build applied it (its `remind_days_before` column is unused, commented); migration 6 adds `end_date`. `stop_event_reminders(id, today, now)` marks the current range's first day; `resume_event_reminders`. A one-off series end in `complete_task`. |
| `core/src/model.rs` | `Item::end_date`, `Item::reminders_stopped_for`. |
| `core/src/sync/doc.rs` | `DOC_VERSION` 5: items with either field are `v: 5`. v4 is never written; a stray v4 document is read with its old fields ignored. |
| `core/src/repeat.rs` | `EventRange`, `event_range` (the current range; month-stepped rules move the end by months, others by days), `event_target` counts to the start, then to the end; `within_series`. |
| `core/src/view.rs` | `RunningDay`, running events sorted first, `event_label` / `running_label` ("19 days left", "last day!"), `tagline` ("day 5 of 24"), `reminder_mark`, and "↻ daily until Dec 24" in `task_title`. |
| `core/src/reminders.rs` | `ReminderKind::Daily` ("Day 5 of 24 · 19 days left", "Last day"), `reminded_range`, `reminders_stopped`, `still_applies(item, today)`, `Reminder::last_day` and `Reminder::actions` (`ReminderActions`: None, Done, Stop, StopForYear, StopKeepRemove); the series end in the task loop. |
| `core/src/form.rs` | `Field::EndDate` ("Ends on" / "Until"), `end_text`, `start_date`, `end_date`, the checks (`EndProblem`), `end_preview`, `FormInput::label` ("Starts"). |
| `core/src/icons.rs` | `DailyReminder`, `RemindersStopped` (one cell even in ASCII). |
| `tui/src/ui/calendar.rs` | `Calendar::with_earliest`, `allows`, crossed-out days, the "not before the start" note. |
| `tui/src/ui/add.rs` | The row, typing, "(none)", Ctrl+D/F2 on it, `calendar_field`. |
| `tui/src/ui/list.rs`, `banner.rs`, `app.rs`, `help.rs` | The running label and bell column, the banner, `Space` stop/resume with keep-or-remove. |

**Tests:** 289 without sync and 354 with (master had 244 and 304). They cover the Dec 1–24 range and
its roll-over, a range stored years ago, leap years (Feb 20–Mar 5, a Feb 29 start), a range across New
Year, weekly and monthly ranges, the stop and next year's range, one-off and one-day ranges, the
clock-change nights, the buttons, the 5→6 upgrade with a stray old value, v5 documents and older
readers, a stray v4 document, the two-device stop through the fake CouchDB, the series end for tasks,
every form check and preview, the picker's refusal, and the list, banner and Space.

### Rules worth knowing

- **Why migration 6, not a new migration 5:** a test build had already applied migration 5 to the real
  database, so it can't change. Its unused column is harmless and documented.
- **Why v5, not v4:** a test build may have pushed v4 documents of the old design; v5 can't be mistaken
  for them.
- **Ranges and the stop:** the stop names a range's first day, so it never needs clearing. Stopping
  before a range starts skips the coming one. Saving without an end (or as a task) clears it.
- **Repeating ranges can't overlap** (the form refuses a range that would still run when the event comes
  round again), and a one-off range is at most a year.
- **Relative end dates count from the start**: `12/24`, `+23`.
- **Sync:** plain newest-wins. The desktop timer never syncs.
- **A delete can't be undone** (Keep/Remove's "remove" is the normal delete).

### Android (next, after the TUI is tested)

Re-pin core to the merged commit (that runs migrations 5 and 6 on the phone, whatever it has). Then:
`ReminderKind::Daily`, `Reminder::last_day` and `Reminder::actions` in the FFI's `PlannedReminder`,
with the buttons taken from `actions` (Done; "Stop reminders"; "Stop for this year"; plus "Keep" /
"Remove"); `still_applies(item_id)` replacing `isOpenTask` in `ReminderAlarmReceiver.show` and
`ReminderNotifications.removeClosed` (otherwise every event reminder is dropped); `Field::EndDate`
in `zerohour-ffi/src/form.rs` (exhaustive matches), `FormScreen.kt` with the date picker limited to
the start, and `FormInput::label`; `RunningDay` / `event_label` / `tagline` / `reminder_mark` on the
event rows; Stop/Resume on the edit screen. The scheduler needs no change.

### Save to your personal notes

- **Title:** A zerohour event that runs for days, with a daily reminder
  **Command:** `e` on the event → *Ends on* `12/24` (or `F2` to pick) → `Enter`; `Space` on it stops them for the year
  **When:** something that lasts a while every year, like Advent of Cyber (Dec 1–24).

- **Title:** A repeating zerohour task that stops on a date
  **Command:** `e` on the task → *Until* `12/24` → `Enter`
  **When:** a daily (or weekly) task that only runs for a season.

- **Title:** Run only the range and reminder tests
  **Command:** `cargo test -p zerohour-core range` and `cargo test -p zerohour-core end_`
  **When:** after changing ranges, the planner or the end-date row.

## Undo for Done and delete (done 2026-11-22)

### What changed, in plain words

Completing a task or deleting an item can now be taken back with `u`, as long as the status line
still shows "· u undo" (until the next key) and the change hasn't synced yet. Undoing a Done reopens
the task, removes its completion (so the stats are exactly as before) and removes the next instance
a repeating task got. Core does the work (`Db::undo_complete`, `Db::undo_delete`), so the Android
app gets the same rules.

### Rules worth knowing

- **Why only before a sync:** a delete and a completion are sticky in `sync::merge`, and completion
  entries are add-only on the server. Once the server (or another device) has the change, taking it
  back here would be undone by the next sync. Before that, nothing outside this database knows about
  it, so undo can simply put things back: no new field, no migration, no sync-format change, and
  older builds are unaffected.
- **How core knows:** `sync_docs` (every database has it, with or without the sync feature) records
  which version of each item sync last pushed or pulled. If that's the current, deleted or completed
  version, or the completion entry or next instance is there at all, undo refuses: "Already synced".
- **Changed since:** if the next instance was edited, completed or deleted, undo refuses rather than
  throw that away.
- **Restoring later** (a "Recently deleted" list that works after a sync) needs a sync-rule change and
  is planned as its own release.

### Save to your personal notes

- **Title:** Undo a zerohour Done or delete
  **Command:** `u` right after (while the status line says "· u undo")
  **When:** you completed or deleted the wrong item. Works until the next key and only before a sync.

- **Title:** Run only the undo tests
  **Command:** `cargo test -p zerohour-core undo` and `cargo test -p zerohour u_`
  **When:** after changing completion, delete or undo.

## Notes views: off, inline, detail (done 2026-12-27)

### What changed, in plain words

`N` cycles between three ways of showing notes on the main screen, to compare them in daily use. The
choice is saved in this database as `notes_view`.

- **Off** (default): as before, one line above the key hints with the selected item's note.
- **Inline**: a muted, one-line preview in each task's row, between the title and the date. The line
  above the key hints is gone. Events have no preview.
- **Detail**: a panel above the key hints with the selected task's or event's whole note, its full date
  (with the year), due time and repeat.

| File | What it does |
|---|---|
| `core/src/view.rs` | `note_preview` (the first line of a note) and `when_text` (date, time and repeat in full), for both apps. |
| `core/src/demo.rs` | More sample notes: short, long, and items without one. |
| `tui/src/app.rs` | `NotesView` and the saved setting. |
| `tui/src/ui/list.rs` | The inline column, and where the panel goes. |
| `tui/src/ui/notes.rs` | New: the detail panel. |

### Rules worth knowing

- **Inline never cuts a title.** The title column is as wide as the longest title and the preview gets
  the rest, if that's at least 15 columns. So one very long title hides the preview for every task.
- **The panel is always 7 rows** (4 of them for the note), so the lists don't jump while you move. A
  longer note ends in "…"; `e` opens it. Long web addresses continue on the next line.
- **Short terminals:** the boxes always keep 5 rows each. Under 20 rows the panel is left out and the
  one-line note is back.

### Save to your personal notes

- **Title:** Show zerohour notes in the list or in a panel
  **Command:** `N` (off → inline → detail)
  **When:** you want to read notes without opening each item.

- **Title:** Run only the notes view tests
  **Command:** `cargo test -p zerohour note` and `cargo test -p zerohour-core when_text`
  **When:** after changing the main screen's layout or the notes views.

## Locations (done 2026-12-27)

### What changed, in plain words

Tasks and events have an optional *Location*: one line of text, like an office name, shown after the
title in the list, in the detail panel and in reminders. This is version 0.2.0.

| File | What it does |
|---|---|
| `core/src/db.rs` | Migration 7: the `location` column. |
| `core/src/sync/doc.rs` | Document `v: 6`, only for items with a location. |
| `core/src/sync/engine.rs` | `reset_after_format_change`: the one-time full comparison after an update. |
| `core/src/form.rs` | `Field::Location`, just above Notes, and its 200-character limit. |
| `core/src/view.rs` | `location_text`: the location as one tidy line, for both apps. |
| `core/src/reminders.rs` | `Reminder::location` and `full_body`; `body` never names the place. |
| `tui/src/ui/list.rs`, `notes.rs` | The location in the rows, the note line and the panel. |

### Rules worth knowing

- **The title comes first.** The location gets the space that's left, and is hidden under 8 columns
  (unless it fits whole). In the inline notes view at most 24 columns of it count when placing the
  previews.
- **Sync:** only items with a location are `v: 6`. Clearing it takes an item back to its old version.
- **Why the automatic reset:** an older build skips a document it can't read, and its checkpoint moves
  past it. After the update nothing would fetch it again. So the format last synced with is saved as
  `sync.doc_format`, and when it differs from the build's, the sync state is cleared once. It waits until
  the server answers, because undo needs that state while offline.
- **Update every device before using locations.** An older one keeps its old copy of an item that got a
  location: date changes don't reach it, and its old reminder still fires.

### Installing this version (migration 7)

The reminder timer runs the installed zerohour every minute, so the real database is updated within a
minute of installing. Close zerohour first, then:

```bash
systemctl --user stop zerohour-remind.timer
sqlite3 ~/.local/share/zerohour/zerohour.db ".backup $HOME/zerohour-backups/zerohour-$(date +%Y%m%d-%H%M%S).db"
cargo install --path tui --features sync   # leave out --features sync for a local-only build
systemctl --user start zerohour-remind.timer
```

### Android (next, after this is merged and pushed)

Re-pin core. `Field::Location` stops the build in `zerohour-ffi/src/form.rs` and then in
`FormScreen.kt`; `set_text` in `form.rs` needs its own arm too, which the compiler does not notice (it
ends in `_ => {}`). The schema test expects 7. Show `Reminder::location` in the notification, but not in
its public lock-screen version (`body` is safe there).

### Save to your personal notes

- **Title:** Give a zerohour task or event a location
  **Command:** `e` on the item → *Location* → `Enter`
  **When:** several appointments have the same title, or you want the address in the reminder.

- **Title:** Back up zerohour before installing a new version
  **Command:** the four commands under "Installing this version" above
  **When:** a new version changes the database (its changelog says "schema version").

- **Title:** Run only the location and sync reset tests
  **Command:** `cargo test location` and `cargo test --features sync -p zerohour-core reset`
  **When:** after changing the form, the list or the sync engine.

## Shared columns for tasks and events (done 2026-12-27)

### What changed, in plain words

On terminals of 100+ columns, the inline and detail notes views (`N`) show both lists in the same
columns: Title, Location, Time, Notes. An event's countdown sits right under the tasks' due texts, and
events show their notes too. From 140 columns there's a date column between Location and Time. The off
view, and everything under 100 columns, didn't change.

| File | What it does |
|---|---|
| `tui/src/ui/grid.rs` | New: measures all tasks and events, picks one set of column widths, and draws a row with them. `share` has the rules for when space is short. |
| `tui/src/ui/list.rs` | Turns items into grid rows (`task_grid_item`, `event_grid_item`) and decides when the grid is used. |

### Rules worth knowing

- **Who gives way:** notes keep 15 columns. The location shrinks first (30 down to 8), then the title.
- **The gap between columns** is 2 blanks, 3 from 140 columns and 4 from 180. It goes back to 2 before
  any column has to give way (`preferred_gap` and `fitting_gap` in `grid.rs`).
- **Titles** are shown whole as long as the notes keep 30 columns. Below that they're limited to 40.
- **The widths come from all items,** also the ones scrolled off, so scrolling moves nothing. Adding or
  finishing an item can: the time column is as wide as the longest time in either list.
- **Left out in the grid:** the priority word (the icon shows it) and the events' repeat column (the
  label follows the title). If no item has a location, that column is gone too.
- **" …" inside a note preview** means the note has more lines; a "…" at the edge means it was cut.

### Save to your personal notes

- **Title:** Line up zerohour tasks and events in columns
  **Command:** `N` until the status line says inline or detail, in a window of 100+ columns
  **When:** you want to scan locations, times and notes of everything at once.

- **Title:** Run only the column grid tests
  **Command:** `cargo test -p zerohour grid`
  **When:** after changing `grid.rs` or the main screen's layout.

## Icons and a setting for the Android lists (done 2026-12-27)

### What changed, in plain words

The Android app will show each item's note under its title, like it does with the location, and open a
box with the full texts. It takes its icons and setting names from core, so those come first. The
terminal app looks and works exactly as before.

| File | What it does |
|---|---|
| `core/src/icons.rs` | New icons: `Location` (map pin, `⌂`, `@`), `Note` (sticky note, `¶`, `=`) and `Details` (info circle, `▸`, `>`). |
| `core/src/db.rs` | New setting key `NOTE_LINE` (`note_line`): "on" by default. The terminal app doesn't read it; its own notes setting is still `notes_view`. |

No database or sync change, so nothing has to be updated or backed up for this.

### Save to your personal notes

- **Title:** Run only the icon tests
  **Command:** `cargo test -p zerohour-core icons`
  **When:** after adding or changing an icon in `core/src/icons.rs`.

## Colored locations and notes (done 2026-12-27)

### What changed, in plain words

In the shared columns (inline and detail views, 100+ columns) almost everything but the title was grey.
Now the location has the color of the Tasks box and the note is green. Dates and repeat labels are still
grey. The off view, the detail panel and everything under 100 columns look the same as before.

### Rules worth knowing

- **The colors are theme slots:** `task` for the location and `ok` for the note (`Grid::row` in
  `tui/src/ui/grid.rs`). All seven themes work without their own settings.
- **Why not the color of the key letters:** that's `accent`, which is green only in Everforest. In
  Solarized it's hard to read as text, and in Nord it's close to the grey.
- **A new theme** needs `task` and `ok` colors with a contrast of at least 4.5 on its background. A test
  in `core/src/theme.rs` checks it.

### Save to your personal notes

- **Title:** Check that every theme's colors are readable
  **Command:** `cargo test -p zerohour-core theme`
  **When:** after adding a theme or changing a color in `core/src/theme.rs`.

## Less grey in the rest of the app (done 2026-12-27)

### What changed, in plain words

After the locations and notes, the other grey texts that tell you something have a color too. What's only
there for reference is still grey, so the lists stay calm.

| What | Color (theme slot) | Where in the code |
|---|---|---|
| "due in 4d" | `task` | `due_label` in `core/src/view.rs` |
| Count in a box title | the box's color | `section_block` in `tui/src/ui/list.rs` |
| "↻ yearly" on an event, the line under the banner | `event` | `grid.rs`, `list.rs`, `banner.rs` |
| Detail panel border | `task` or `event`, by the selected item | `tui/src/ui/notes.rs` |
| Labels in dialogs and popups | the dialog's color, or `task` | `add.rs`, `reminders.rs`, `sync_settings.rs` |
| Keys in popup hints | `accent` | `key_hint_lines` in `tui/src/ui/mod.rs` |
| Stats card titles | the color of the card's number | `tui/src/ui/stats.rs` |

### Rules worth knowing

- **"due in 4d" isn't normal text (`fg`)** because Everforest's normal text is close to the yellow of today
  and tomorrow. A test checks that `task` stays clear of the yellow and the red in every theme.
- **The due color is in core,** so the Android app gets it when its core pin moves.
- **Key hints** go through `key_hint_lines`. It expects " · " between hints and one word for the key.

### Save to your personal notes

- **Title:** Check the colors of the popups and lists
  **Command:** `cargo test -p zerohour color`
  **When:** after changing which theme slot something uses.

## Choosing the notes view from a popup (done 2026-12-28)

### What changed, in plain words

`V` opens a small "Notes view" popup with the three views: off, inline and detail. It works like the theme
picker: moving shows the view behind the popup right away, `Enter` keeps it and `Esc` puts the old one
back. `o`, `i` and `d` pick a view in one press. `N` still steps to the next view.

| File | What it does |
|---|---|
| `tui/src/app.rs` | `Overlay::NotesPicker`, its keys (`notes_picker_key`), and `save_notes_view`, which `N` and the popup share. |
| `tui/src/input.rs` | The key `V`. |
| `tui/src/ui/settings.rs` | `draw_notes_picker` draws the popup. |

### Rules worth knowing

- **Two marks:** `(x)` is the saved view and `›` is the one you're previewing. They're on different rows
  while you look around.
- **Only `Enter`, `o`, `i` and `d` save.** The setting is still `notes_view` with `off`, `inline` or
  `detail`, so there's no database or sync change.
- **`N` does nothing while the popup is open**, and `V` closes it again without saving.
- **Keyboard only,** like every popup except the calendar, so the terminal can still select text.

### Save to your personal notes

- **Title:** Pick a notes view directly
  **Command:** `V`, then `o` (off), `i` (inline) or `d` (detail)
  **When:** you know which view you want and don't want to cycle with `N`.

- **Title:** Run only the notes popup tests
  **Command:** `cargo test -p zerohour notes_popup`
  **When:** after changing the popup's keys or its look.

## Moving the cursor in text boxes (done 2026-12-30)

### What changed, in plain words

Text boxes used to add to the end and remove the last character, so fixing a typo meant deleting
everything after it. Now every text box has a cursor you move with `←` `→`, `Home` and `End` (also
`Ctrl+A` and `Ctrl+E`). `Delete` removes the character under the cursor, `Backspace` the one before it, and
typing inserts at the cursor. `Ctrl+U` still clears the box. This covers the add/edit dialog, the day time
in the reminders popup and the sync settings (including the password, which stays dots). Keyboard only;
clicking to place the cursor and word jumps (`Ctrl+←`/`→`) were left out on purpose.

| File | What it does |
|---|---|
| `tui/src/ui/line_edit.rs` | The shared `Cursor`: `handle_key` edits a `String`, `render` splits the visible part around the cursor (`View`: before, the character under it, after), with `…` where the text is cut off. |
| `tui/src/ui/add.rs` | Uses it for every text field; `edit_text` is the entry point. |
| `tui/src/ui/reminders.rs` | Uses it while a day time is typed (`start_typing` resets the cursor). |
| `tui/src/ui/sync_settings.rs` | Uses it for the four input rows, drawing dots for the password. |
| `tui/src/app.rs` | `Overlay::Form` is now boxed, because the form grew and clippy objects to a big enum variant. |

### Rules worth knowing

- **The cursor is the character under it, in reverse colors** (a reversed space at the end of the text).
  Nothing is inserted into the text, so the text never shifts or opens a gap while you move. An early
  version drew a `▏` bar as a character, which did exactly that.
- **Positions count characters, not bytes,** so `é` or `日` are edited whole and never split.
- **Each field starts with the cursor at the end.** The form remembers which field its cursor belongs to
  and starts a fresh one when focus moves. A date picked from the calendar also puts it back at the end.
- **`←` `→` on a choice field still change the choice.** The bottom hint says "cursor" on text fields and
  "change" on choice fields.
- **The "every N" box still takes digits only,** and a refused character does nothing at all.
- **Ctrl+D and the other Ctrl shortcuts are not typed.** Only `Ctrl+A`, `Ctrl+E` and `Ctrl+U` are text keys.
- **The sync settings only build with the `sync` feature,** so check both: `cargo clippy --all-targets
  --features sync -- -D warnings` and `cargo test --features sync`.

### Save to your personal notes

- **Title:** Run only the text cursor tests
  **Command:** `cargo test -p zerohour line_edit` (add `--features sync` for the sync settings tests)
  **When:** after changing how text boxes are edited or drawn.

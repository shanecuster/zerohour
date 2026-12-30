# Changelog

All notable changes to zerohour. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

- **Move around in text and fix it in the middle.** Every text box (the add/edit dialog, the reminders
  day time and the sync settings) now has a cursor: `←` `→` move it, `Home` and `End` (or `Ctrl+A` and
  `Ctrl+E`) jump to the ends, `Delete` removes the character under it, `Backspace` the one before it, and
  typing inserts at the cursor. `Ctrl+U` still clears the box. Long text scrolls to keep the cursor in
  view, and the password box still shows dots. On the choice rows `←` `→` still change the choice.
- **Notes view popup**: `V` lists the three notes views (off, inline, detail) with the saved one marked
  `(x)`. Moving previews the view behind the popup, `Enter` keeps it and `Esc` goes back to the old one;
  `o`, `i` and `d` pick a view in one press. `N` still cycles through them, and the saved setting
  (`notes_view`) is the same as before.
- For the Android app, in core only: icons for a location, a note and "more details", and the
  `note_line` setting's name. Nothing changes in the terminal app, the database or sync.

### Changed

- **Less grey, more of your theme**, in every theme:
  - In the shared columns (inline and detail notes views, 100+ columns), locations have the Tasks color
    and notes are green.
  - Due texts after tomorrow ("due in 4d") have the Tasks color, in every view. Today, tomorrow and
    overdue keep their yellow and red. The rule is in core, so the Android app gets it with its next core
    update.
  - The counts in the box titles have their box's color; events' repeat labels and the line under the
    banner have the Events color.
  - The detail panel's border has the color of the selected item's box.
  - Labels in the dialogs and popups, the calendar's weekdays and the stats cards' titles are colored, and
    so are the keys in every popup's hints. Explanations in the popups are normal text.
  - Still grey, to keep the lists calm: dates, hint words, examples, empty lists, and the location and note
    in the off view and under 100 columns.

## [0.2.0] - 2026-12-27

### Added

- **Location**: an optional line of free text on tasks and events (an address, an office name), so
  appointments with the same title can be told apart. The *Location* row is just above *Notes* in the
  add/edit dialog and takes up to 200 characters; a pasted address is put on one line. The list shows
  it muted after the title ("Doctor appointment · Elm St office") in every notes view, only in the
  space the title leaves; the detail panel and the line above the key hints show it too. Reminders
  name it: "Due 2:00 PM · Elm St office". It's only text: nothing looks it up or uses your position.
- Database schema version 7 adds the `location` column, empty on existing items. Items with a
  location sync as document `v: 6`, so older builds skip just those items with the "need a newer
  zerohour" note; items without one keep their format.
- **Skipped items arrive by themselves after an update**: the first sync of a build that reads a newer
  document format compares everything with the server once, so items the older build skipped no longer
  need *Reset sync state*. Your data and changes that haven't synced yet are kept.
- **Notes views**: `N` cycles how the main screen shows notes, saved as `notes_view` (`off` by
  default, which looks exactly as before). *Inline* previews each task's note in its row, between the
  title and the date: the first line only, muted, starting in one fixed column, and left out when the
  longest title leaves under 15 columns, so a title is never cut to make room. *Detail* adds a
  seven-row panel above the key hints with the selected task's or event's note, full date and repeat;
  on terminals under 20 rows the one-line note shows instead. More demo items have notes. No database
  or sync change.
- **Undo for Done and delete**: after completing a task or deleting an item, the status line ends in
  "· u undo", and `u` takes it back: "Reopened" or "Restored". Undoing a Done also removes the
  completion from the stats and the next instance a repeating task got. The offer lasts until the next
  key, and only while the change hasn't synced: once the server has it, sync's rules (a delete and a
  completion always stick) would bring it back, so `u` says "Already synced: can't undo" and changes
  nothing. No database or sync change; core's `Db::undo_delete` and `Db::undo_complete` are shared
  with the Android app.
- **Events that run for days, with a daily reminder**: an optional *Ends on* date for events. Advent of
  Cyber, Dec 1 to Dec 24 every year, reminds once a day at the day time on every day of the range
  ("Day 5 of 24 · 19 days left" … "Last day"), on the desktop (`zerohour remind`) and, with the same
  rules from core, on Android. Yearly ranges keep their calendar dates. While it runs the event is
  listed first ("19 days left", "last day!") and the banner shows "day 5 of 24"; a bell / crossed-out
  bell marks such events. `Space` on one stops its reminders for the current range (and undoes that);
  on the last day of a repeating range the status line offers "keep it, or d to remove it". The
  calendar picker (Ctrl+D / F2) works on the new row and won't pick a day before the start.
- **Repeating tasks with an end**: an optional *Until* date on repeating tasks ("↻ daily until
  Dec 24"); no instance and no reminder after it.
- Database schema versions 5 and 6 add `end_date` and `reminders_stopped_for`, both nullable; existing
  data is unchanged. Version 5 comes from a test build of an earlier design, and its
  `remind_days_before` column is unused. Items with an end date sync as document `v: 5`, so older builds
  skip just those items with the "need a newer zerohour" note (`v: 4` is skipped on purpose; a stray v4
  document is read with its extra fields ignored).

- **Nth-weekday repeats**: "the 4th Thursday of November" (Thanksgiving), "the last Monday of May",
  or "the 1st Friday of every month", for tasks and events. Choose *nth weekday* in the add/edit
  dialog, then the ordinal (1st to 4th, or last), weekday and month (or every month); the next two
  dates show underneath. A full date already in the date field fills the rows in. Unscheduled start
  dates move forward on save and empty dates are filled in, as with weekday repeats. Listed as
  "↻ 4th Thu of Nov" / "↻ every 1st Fri". Stored as `nth:4:thu:nov` / `nth:1:fri:monthly` in the
  existing column (no database change). Synced as document `v: 3`, so older builds skip just those
  items with the "need a newer zerohour" note; all other items keep their format.

- **Desktop reminders**: `zerohour remind` shows the reminders due now as desktop notifications
  (`notify-send`), each one once, and exits; a systemd user timer runs it every minute
  (`zerohour remind --print-units` prints the unit files; nothing is installed for you). It catches
  up on the last 15 minutes but skips anything older, so waking the computer never floods you, and
  tries again when no notification service is running. `--dry-run` shows what would be sent and
  what's next. `n` in the app opens the Reminders settings (on/off, early reminder, day time,
  overdue list) and sends a test notification. Off until switched on; settings stay on this
  computer. Database schema version 4 adds the never-synced `reminders_sent` table; existing data
  is unchanged.

- **Reminder planning in core** (used by the Android app and `zerohour remind`): tasks with a due time are reminded at that time, plus an optional earlier reminder;
  repeating ones on each scheduled day while still open; tasks due on a day without a time at a
  set time of day (09:00 by default); an optional daily list of overdue tasks. Off until switched
  on, set per device and never synced. No database change.

- **Better `--demo` data** for screenshots, all fictional and relative to today: 8 tasks (one due
  later today, one overdue, a Mon–Thu 2:00 PM "Submit weekly report", one with notes), 5 upcoming
  events (Christmas, a product launch, a monthly book club, a concert, a trip), and 12 weeks of
  completion history with a 9-day streak, a few late completions, and a mixed priority breakdown.
  Still in-memory unless combined with `--db`, and never synced.

- **Title banner**: a big "zerohour" at the top of the main screen, in a gradient from the theme's
  accent color to its orange (yellow in Gruvbox, whose accent is orange), with a tagline counting down to the next event ("7 days to
  Your Birthday", "Launch day is today!", or the date when there's none). Half-block letters, or
  plain ASCII in ASCII icon mode. Shows on terminals at least 30 rows tall, not in narrow mode;
  `b` switches it off and on (saved as `banner`, on by default).

- **Due times** on tasks (optional, local wall-clock time): "today 2:00 PM · in 3h", "tomorrow 9:30 AM",
  "today 2:00 PM" once the time has come. Overdue only once the due day is over, like a task without a
  time. 12-hour by default; `T` switches to 24-hour.
  Database schema version 3 adds the column; existing data is unchanged.
- **Weekday repeats**: repeat on chosen days, with presets (weekdays, Mon–Thu) and day checkboxes in the
  add/edit dialog. Unscheduled start dates move forward on save; empty dates are filled in. Works for events too.
- **Calendar picker** for the date field (Ctrl+D or F2): arrows or h/j/k/l, PgUp/PgDn, `t` for today,
  `w` for the week start (Sunday by default), Enter to pick. Mouse clicks and the scroll wheel work while it's open.
- **Layout**: Tasks and Events now share the screen 50/50 by default; `v` switches to fit-to-content (the old layout).
- `CLAUDE.md` with the project's working rules.

- **Optional CouchDB sync** between devices, in builds made with `--features sync`
  (`cargo install --path tui --features sync`). Off by default; local-only builds contain no network code.
  - Sync settings screen (`c`): server URL, database, username, password, on/off switch,
    *Test connection*, and *Reset sync state*.
  - `r` syncs now; with sync on, the app also syncs once at startup in the background.
  - Header indicator: never synced / syncing / synced HH:MM / offline / sync error.
    Offline or failed syncs never block the app.
  - Conflicts: the newest change wins; deletions and completions are sticky.
  - The password is kept in the OS keyring, or in a `0600` file when no keyring is available.
  - Warnings for `http://` URLs and for a clock that is more than a minute off from the server's.
- Database schema version 2: a `sync_docs` table for sync bookkeeping. It's added automatically,
  and existing data is unchanged.

### Changed

- **Shared columns on wide terminals**: from 100 columns, the inline and detail notes views show Tasks
  and Events in one grid: title, location, time, notes. Event times line up under task times, events
  show their notes in the list, and notes run to the edge of the window. The time column is as wide as
  the longest time in either list. Notes keep at least 15 columns: the location shrinks first (to 8),
  then the title. A title is only limited to 40 columns when the notes would otherwise get under 30.
  From 140 columns there's a date column. In the grid the priority is only its icon, and an event's
  repeat label follows its title. The off view, and all views under 100 columns, look as before. No
  database or sync change.
- **Wider gaps between those columns on wide terminals**: 2 blanks under 140 columns, 3 from 140 and 4
  from 180. When space is short the gap goes back to 2 before a note, location or title loses room.
- **Task order**: the next task due is at the top. Overdue tasks come first (the longest overdue
  on top), then by due date and time (on the same day, tasks with a time first), then by priority,
  then the oldest first; tasks without a date are last. Previously priority came first. The
  overdue reminder digest lists its tasks in the same order.
- **Low priority is blue**: its marker and name use each theme's blue (Dracula's cyan) instead of
  the muted gray, in the task list and in the Stats "By priority" line. High and Medium are
  unchanged. Themes have a new `info` color for it.
- **Events colors**: the Events section (its box, markers and countdowns more than a week away) is
  no longer pink. Everforest, Dracula, Gruvbox, Catppuccin, Nord and Solarized use a soft red that
  stays clearly apart from the red of overdue tasks and High priority; Tokyo Night keeps its
  lavender. The title banner now has its own end color, so it no longer follows the Events color.
- A task with a due time is no longer late when its time passes: it turns overdue at midnight, when
  its due day ends, like a task without a time. After the time it reads "today 2:00 PM" (narrow:
  "today") in the normal due-today color, and from the next day "! 1d overdue". This applies to the
  red title, the Overdue count, the on-time rate of new completions, and the overdue digest. The
  reminder at the due time is unchanged. Completions already logged keep the on-time or late flag
  they were given, so a timed task finished late on its due day by an older build still counts as
  late. No database or sync change.
- Completing a repeating task gives the next instance and the completion entry IDs derived from
  the completed task. Nothing visible changes; it lets two devices that complete the same task
  merge instead of duplicating it.
- An edit is always stamped later than the version it replaces, even if this device's clock is
  behind. With a correct clock this is just the current time.
- Completing a repeating task with a due time uses date *and* time: the next instance is the first
  occurrence after both the old due time and now (a daily 2 PM task done late in the morning is next due
  today at 2 PM). Tasks without a time work exactly as before.
- Sync: items with a due time or a weekday repeat are written as document version 2; older builds skip
  only those items. Everything else stays version 1.

### Fixed

HEAD
- Hints and messages in dialogs no longer get cut off on narrower terminals: the add/edit dialog's
  date and time hints, the help overlay, the icon check, the delete confirmation (long titles),
  and the sync settings now wrap their text and grow to fit.
- In the task list, a long timed due label ("today 12:00 PM · in 11h") no longer runs into the
  priority after it: the due column keeps one blank column after its widest label.
  
  feature/due-column-width

## [0.1.0] - 2026-10-08

### Added

- Tasks and countdown events in one terminal UI, with priorities, notes, and due dates.
- Repeats (daily, weekly, monthly, yearly, every N days/weeks/months); repeating tasks create
  their next instance when completed, and repeating events roll over by themselves.
- Statistics screen: totals, streaks, completions per week, on-time rate, priority breakdown.
- Seven themes with a live-preview picker; Nerd Font, Unicode, and ASCII icon modes.
- Narrow mode for small terminals, `--demo` sample data, and `--db <path>`.

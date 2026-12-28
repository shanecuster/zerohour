# zerohour

A terminal to-do list with built-in countdowns, written in Rust with [Ratatui](https://ratatui.rs).

Track **tasks** (things to do) and **events** (dates to count down to) in one clean, themeable TUI.
Add Christmas once and it counts down every year: after the date passes, it rolls over to the next one automatically.

![The zerohour main screen with demo data: a gradient "ZEROHOUR" title banner with a tagline counting down to the next event, a Tasks section, and an Events section with countdowns](docs/screenshots/full-app-display.png)

*The main screen (demo data): the title banner with a tagline counting down to the next event, tasks on top (an overdue one in red, and one due later today with a set time and the hours remaining), and upcoming events with their countdowns below.*

> **Status:** early development.

## Features

- **Tasks and events in one view.** Tasks on top, events underneath, each with its own color and icon.
- **Countdowns that repeat.** Yearly, monthly, weekly, daily, every N days/weeks/months, on chosen weekdays (weekdays, Mon–Thu, or any days you pick), or on the Nth weekday of a month (Thanksgiving is the 4th Thursday of November; also "the 1st Friday of every month").
- **Repeating tasks.** Completing one creates the next instance with the next due date. Give one an end ("daily until Dec 24") and the series stops there.
- **Events that run for days, with a daily reminder.** Give an event an end date (Advent of Cyber, Dec 1 to Dec 24, every year) and it reminds you once a day through the range. `Space` stops that for the year; next year's range comes back on its own.
- **Due times.** Give a task a time ("2pm") and it shows "today 2:00 PM · in 3h", then "today 2:00 PM" once that time comes. It's only overdue when the day is over. 12- or 24-hour clock.
- **Calendar picker** for dates and end dates (Ctrl+D or F2), with the keyboard or a mouse click. Typing dates still works.
- **Locations.** An optional address or office name on any task or event, shown after the title and in reminders, so three doctor appointments don't look the same.
- **Priorities and notes** on every item. `N` or `V` chooses how notes show: one line for the selected item, a preview in each task row, or a panel with the whole note.
- **Statistics.** Completions per week, streaks, overdue count, and more, with a bar chart.
- **Themes.** Everforest, Dracula, Gruvbox, Catppuccin, Nord, Solarized, Tokyo Night, with a live-preview picker.
- **Nerd Font icons** with Unicode and ASCII fallbacks.
- **Title banner.** A big "zerohour" fading from the theme's accent color to its orange, with a countdown to your next event, on terminals 30+ rows tall (`b` hides it).
- **Narrow mode** for small terminal windows, and a 50/50 or fit-to-content layout for the Tasks and Events boxes.
- **Desktop reminders.** `zerohour remind`, run every minute by a systemd user timer, pops up a notification when a task is due ("Fill Out Your Timesheet · Due 2:00 PM"). Off until you switch it on with `n`.
- **Local-first.** Your data lives in a single SQLite file on your machine.
- **Optional sync** between devices through your own CouchDB server. Off by default, and left out of the build unless you ask for it.

## Screenshots

![The Tasks section: tasks with priority markers and due dates, an overdue task in red, a task due later today with a set time and the hours remaining, repeating tasks marked with a circular arrow, and a task with no date](docs/screenshots/tasks.png)

*Tasks, the next one due at the top: overdue first, then by due date and time, then by priority (↑ high, ● medium, ↓ low), with undated tasks last. An overdue task is marked ⚠ and shown in red; a task due later today shows its time and the hours remaining; a task due later in the week shows its time and the days remaining; repeating tasks are marked ↻. A task without a due date simply has no date.*

![The Events section: events with their dates and day countdowns, some marked as repeating monthly or yearly](docs/screenshots/events.png)

*Events count down to their date in days, soonest first. Repeating events show how they repeat (↻ monthly, ↻ yearly) and roll over to the next date on their own.*

![The Add dialog with two choices, Task ("Something to do, optionally with a due date.") and Event ("A date to count down to, like a birthday or holiday.")](docs/screenshots/add-task-or-event.png)

*Adding something starts with one choice: a task or an event.*

![The New task form with fields for title, priority, due date, due time, repeat, and notes, and example formats under the date and time fields](docs/screenshots/new-task-display.png)

*The new-task form. Under the due date and due time, hints show what you can type (12/25, +3d, tomorrow, 2pm, 14:30...); they wrap onto a second line when the dialog is narrow.*

![The statistics screen: summary cards for completed tasks, streak, overdue tasks, and on-time rate, a bar chart of completions for each of the last 12 weeks, and a breakdown by priority](docs/screenshots/statistics.png)

*Statistics: completed tasks (all time, this week, this month), the current and best streak, overdue tasks, the on-time rate, a bar chart of completions for each of the last 12 weeks, and a breakdown by priority.*

![The theme picker listing Everforest, Dracula, Gruvbox, Catppuccin, Nord, Solarized, and Tokyo Night, each with color swatches](docs/screenshots/theme-switcher.png)

*The theme picker previews each theme live as you move through the list.*

## Install

Requires a recent [Rust toolchain](https://rustup.rs).

```sh
git clone https://github.com/shanecuster/zerohour.git
cd zerohour
cargo install --path tui
```

Then run:

```sh
zerohour
```

To include the optional [sync](#sync-optional) feature, install with:

```sh
cargo install --path tui --features sync
```

Without `--features sync`, the app contains no network code at all.

Try it with sample data (fictional, always dated relative to today; nothing is saved or synced):

```sh
zerohour --demo
```

For the best look, set your terminal to a **Nerd Font Mono** font (for example, "JetBrainsMono Nerd Font Mono").
Without one, press `i` in the app to switch to Unicode or ASCII icons.

## Usage

Press `?` inside the app for the full list of keybindings. The basics:

| Key | Action |
|---|---|
| `a` | Add a task or event |
| `Space` / `x` | Complete a task; on an event with an end date, stop (or resume) its daily reminders |
| `e` / `Enter` | Edit the selected item |
| `d` | Delete the selected item |
| `u` | Undo the last Done or delete, while the status line still offers it (see below) |
| `j` / `k` or arrows | Move up and down |
| `g` / `G` | Jump to top / bottom |
| `p` | Show or hide passed events |
| `v` | Layout: split 50/50, or Events fit their content |
| `N` | Next notes view: off (one line for the selected item), inline (a preview in each task row, when there's room beside the titles), or detail (a panel with the selected item's note, date and repeat, on terminals 20+ rows tall). On terminals 100+ columns wide, inline and detail put both lists in shared columns (see below) |
| `V` | Choose the notes view from a list, with a live preview: `↑` `↓` preview, `Enter` keeps, `Esc` goes back; `o`, `i` or `d` picks off, inline or detail at once |
| `T` | Times: 12-hour or 24-hour |
| `b` | Title banner on or off (shows on terminals 30+ rows tall, not in narrow mode) |
| `Tab` / `s` | Switch to the stats screen |
| `t` | Pick a theme |
| `i` | Cycle icon mode (Nerd Font / Unicode / ASCII) |
| `n` | Reminders: on/off, early reminder, day time, overdue list, test notification |
| `?` | Help |
| `q` | Quit |
| `r` | Sync now (sync builds only) |
| `c` | Sync settings (sync builds only) |

In the add/edit dialog:

| Key | Action |
|---|---|
| `Tab` / `↑` `↓` | Move between fields |
| `←` `→` | Change a choice (priority, repeat, and the nth weekday's rows); move between days in the day checkboxes |
| `Space` | Toggle a checkbox or a day |
| `Ctrl+D` / `F2` | Open the calendar on the date field, or on "Ends on" / "Until" |
| `Enter` | Save |
| `Esc` | Close (or close just the calendar) |

In the calendar: arrows or `h` `j` `k` `l` move by day/week, `PgUp` / `PgDn` by month, `t` jumps to today,
`w` switches the first day of the week (Sunday or Monday), `Enter` picks, `Esc` closes.
A mouse click on a day picks it, and the scroll wheel changes the month.

### Columns on wide terminals

From 100 columns, the inline and detail notes views (`N` or `V`) line up Tasks and Events in the same columns:
title, location, time, notes. Events show their notes too. From 140 columns there's also a date column.

- Notes run to the edge of the window and keep at least 15 columns. When space is short the location
  shrinks first, then the title. Titles are only cut (at 40 columns or more, in all but the tightest
  windows) when the notes would otherwise get under 30.
- The priority is shown by its icon only, and an event's repeat follows its title ("Christmas ↻ yearly").
- Locations have the color of the Tasks box and notes are green, in the colors of your theme. Dates
  stay grey.
- Due texts and countdowns say how soon something is with their color, in every view: red is overdue,
  yellow is today or tomorrow (for events, within a week), and after that they have the color of their box.
  An event's "today!" and the days left of a running event are green.
- The off view, and every view under 100 columns, keep the location behind the title, in grey.

### Locations

**Location** in the add/edit dialog is one optional line of text, up to 200 characters: an address, an
office name, "back entrance". The list shows it after the title, as far as there's room
("Doctor appointment · Elm St office"); a title is never shortened for it. See it in full in the detail
panel (`N`), or with `e`. A reminder for the item names it too: "Due 2:00 PM · Elm St office".
zerohour doesn't look the text up on a map or use your position.

### Due times, weekday and nth-weekday repeats

- A **due time** is optional and needs a due date. Type `2pm`, `2:30 pm`, `14:30`, or `noon`.
  It's stored as local wall-clock time, so 2 PM means 2 PM wherever you are (also on a synced device in another time zone).
  The whole due day counts as on time, with or without a time: a task due at 2 PM and done at 2:30 PM is on time, and it only turns overdue (red, "! 1d overdue") at midnight. The time drives the countdown and reminders; it isn't a deadline.
- **Repeat on weekdays**: choose *weekdays*, *Mon–Thu*, or *pick days* and tick the days you want.
  A start date that isn't one of those days moves forward to the next one when you save (the dialog tells you), and an empty date is filled in.
- **Repeat on the Nth weekday of a month**: choose *nth weekday*, then set *On the* (1st, 2nd, 3rd, 4th or last),
  *Weekday*, and *Month* (one month for once a year, or *every month*). The next two dates show under the rows.
  If the date field already holds a full date (like `2026-11-26`), the rows start from it: 4th Thu of Nov.
  There's no "5th" (only some months have one); *last* covers it, so the last Monday of May is May 25 in 2026 and May 31 in 2027.
  As with weekday repeats, a start date that isn't on the rule moves forward when you save, and an empty date is filled in.
  The list shows them as "↻ 4th Thu of Nov" or "↻ every 1st Fri".
- When you complete a repeating task, the next one is due at the **first scheduled time after both its old due time and now**.
  A Mon–Thu 2 PM task completed on Thursday is next due Monday at 2 PM.
  Done late? Missed days are not added; you get the next upcoming one (still today, if today's time hasn't passed yet).

Options:

- `--db <path>`: use a different database file
- `--demo`: load sample tasks, events and 12 weeks of stats history without saving or syncing anything

Your data is stored in `~/.local/share/zerohour/zerohour.db`.

**Upgrading:** new versions update the database automatically and keep your data
(schema version 4 adds a small table for desktop reminders; 5 and 6 add end dates and the "stopped for this year" mark; 7 adds locations).
Back up the file first if you like. If the [reminder timer](#desktop-reminders) is running, stop it before
installing: it runs the new version within a minute, and that updates the database.
Don't go back to an older version once you use locations with sync: editing such an item there removes its location everywhere.
Version 5 came from a test build of an earlier design; one of its columns (`remind_days_before`) is unused and stays empty.
Going back is limited: once you've used a weekday or nth-weekday repeat, an older version of zerohour can't open that database
(it reports "bad data" instead of guessing). Keep a copy of the file before upgrading if you might go back.

## Desktop reminders

`zerohour remind` shows the reminders that are due right now as desktop notifications (through
`notify-send`), each one once, and exits. A systemd user timer runs it every minute. It never opens
the app, so it's fine while zerohour is open in a terminal.

**What gets a reminder** (the same rules as the Android app): a task with a due time, at that time,
plus an earlier reminder if you set one; a repeating task on each of its days while it's still open;
a task due on a day without a time, at the day time (9:00 AM unless changed); an event with an end
date, once a day at the day time on every day of its range (see below); and, if switched on, a daily
list of overdue tasks.

### Setting it up

1. Install zerohour (`cargo install --path tui`) and press `n` in the app. Switch **Reminders** on and
   try **Send a test notification**. The settings are for this computer only: they are never synced,
   and the phone has its own.
2. Print the two unit files and save them (nothing is installed for you):

   ```sh
   mkdir -p ~/.config/systemd/user
   zerohour remind --print-unit service > ~/.config/systemd/user/zerohour-remind.service
   zerohour remind --print-unit timer   > ~/.config/systemd/user/zerohour-remind.timer
   systemctl --user daemon-reload
   systemctl --user enable --now zerohour-remind.timer
   ```

   `zerohour remind --print-units` shows both at once. With `--db <path>`, the service uses that file.
3. Check it: `zerohour remind --dry-run` lists what would be shown now and what's planned for the next
   24 hours, without showing or recording anything. `systemctl --user list-timers zerohour-remind.timer`
   shows the next run, and `journalctl --user -u zerohour-remind` shows each reminder it showed.

To stop: `systemctl --user disable --now zerohour-remind.timer`.

### How it behaves

- **Each reminder once.** What was shown is remembered in the database (a table that's never synced),
  so the next run doesn't show it again.
- **A few minutes late is fine, days late is not.** A run catches up on reminders from the last 15
  minutes (the timer was late, the desktop was still starting). Anything older is skipped: after the
  computer was asleep or off, you don't get a flood of old reminders.
- **No desktop session, no problem.** If there is no notification service (logged out, at a text
  console), the run does nothing and tries again a minute later, as long as the reminder is less
  than 15 minutes old.
- Notifications stay until you dismiss them (or whatever your notification daemon does with them).
  There's no "Done" button yet; complete the task in the app.

### Events that run for days

For something that lasts a while (TryHackMe's Advent of Cyber, Dec 1 to Dec 24 every year), give the
event an **Ends on** date in the add/edit dialog: its date becomes the first day ("Starts") and you get
one reminder a day, at the day time, on every day of the range: "Day 5 of 24 · 19 days left" …
"Last day". The line under the field shows the range ("→ Tue Dec 01 to Thu Dec 24, every year · a
reminder each day (24)"). Empty means no end, and the event counts down as before.

- **Typing it:** `12/24` means the first Dec 24 on or after the start, and `+23` means 23 days after the
  start. `Ctrl+D` / `F2` opens the calendar, which won't pick a day before the start (those are crossed out).
- **The rules:** the end can't be before the start; a one-off event's range is at most a year; a repeating
  event's range has to end before it comes round again.
- **While it runs**, the event is listed first with "19 days left" (and "last day!"), the date column
  shows the last day, and the banner says "Advent of Cyber: day 5 of 24". Events with an end date have
  a bell (bright while the range runs) or a crossed-out bell (stopped).
- **Every year:** a yearly range keeps its calendar dates: Dec 1 to Dec 24 every year. The day after it
  ends, the event counts down to next year's Dec 1.
- **Stop for this year:** select the event and press `Space` (or `x`). Reminders stop until the next
  range; `Space` again undoes it. Before the range starts, it skips the coming one.
- **Keep or remove, on the last day:** for a repeating event, stopping on the last day also says "keep it,
  or d to remove it". Keeping needs nothing. `d` deletes the event (with the usual y/n question).
  `u` right after takes the delete back, until it has synced; once synced it's deleted on every device.
- The time of day is each device's own **day time** setting (`n`). Desktop notifications have no buttons;
  use the app. The desktop timer doesn't sync, so a stop made on another device reaches it once
  zerohour has been opened (or `r` pressed) there.

### Repeating tasks with an end ("until")

A repeating task gets an **Until** row (one-off tasks don't have it). "Daily until Dec 24" makes no
instance after Dec 24: completing the last one ends the series, and no reminder is planned past it.
The line under the field names the last one ("→ last one Thu Dec 24"), and the list shows
"↻ daily until Dec 24" after the title. An instance left open past the end is overdue as usual. A yearly
restart for tasks isn't there yet; an event with an end date covers the yearly part.

### If notifications never appear

`zerohour remind --dry-run` should list the reminder as "would show". If it does but nothing pops up,
the systemd user manager probably doesn't know your desktop's D-Bus address. Run
`systemctl --user show-environment | grep DBUS`; if that prints nothing, add this to your
compositor's startup (for Hyprland, in `hyprland.conf`) and log in again:

```sh
exec-once = dbus-update-activation-environment --systemd DBUS_SESSION_BUS_ADDRESS WAYLAND_DISPLAY
```

## Sync (optional)

zerohour can keep several devices in sync through a [CouchDB](https://couchdb.apache.org) server that you run yourself.
Sync is **off by default**. Until you switch it on, the app never touches the network.

### Before you start

- **Your data is stored unencrypted on the server.** Each task, event, and completion is a plain JSON document.
  Anyone with admin access to the server, or to its disk or backups, can read them.
  Use a server you control, reach it over `https://` or a private network such as Tailscale, and use a separate database and user just for zerohour.
- **Start every additional device with an empty database.** Sync merges everything, and every item has a unique ID.
  If two devices both already contain "Christmas", you will end up with two of them.
  Set up sync on a new device *before* adding anything there, and it simply downloads everything.
- **Keep device clocks correct** (enable NTP / automatic time). When the same item is changed on two devices,
  the newest change wins, so a clock that runs fast wins conflicts it shouldn't. zerohour warns you if your clock
  is more than a minute off from the server's.

### Server setup (once)

zerohour never creates or deletes databases. Create one database and one user for it, for example with `curl`
(`-u admin` asks for the admin password, so it stays out of your shell history; Fauxton, CouchDB's web UI, works too):

```sh
# The database
curl -u admin -X PUT https://couchdb.example.ts.net/zerohour

# A user just for zerohour (pick your own password; this one is a placeholder)
curl -u admin -X PUT https://couchdb.example.ts.net/_users/org.couchdb.user:zerohour-sync \
     -H 'Content-Type: application/json' \
     -d '{"name": "zerohour-sync", "password": "CHANGE-ME", "roles": [], "type": "user"}'

# Only that user may read and write the database
curl -u admin -X PUT https://couchdb.example.ts.net/zerohour/_security \
     -H 'Content-Type: application/json' \
     -d '{"admins": {"names": [], "roles": []}, "members": {"names": ["zerohour-sync"], "roles": []}}'
```

### Turning it on

1. Press `c` to open the sync settings.
2. Fill in the server URL (e.g. `https://couchdb.example.ts.net`), database name, username, and password.
3. Choose **Test connection**, then switch **Sync** on and choose **Save**. The first sync starts right away.

After that, zerohour syncs in the background when it starts, and whenever you press `r`.
The header shows the status: *never synced*, *syncing…*, *synced 14:03*, *offline*, or *sync error*.
A failed or offline sync never blocks the app; your data stays on your device and syncs next time.

`http://` URLs work, but zerohour warns you: the password and your data travel unencrypted unless the network
itself is encrypted (Tailscale, WireGuard, a VPN).

### How conflicts are resolved

- The newest change to an item wins.
- A deletion always sticks, even if another device edited the item later.
- A completed task stays completed, even if another device edited it later.
- Completing the same repeating task on two offline devices creates one next instance, not two.

Items with a due time or a weekday repeat are stored on the server in a newer format (`v: 2`), items with an
nth-weekday repeat in the format after that (`v: 3`), items with an end date (or a stop) in `v: 5`
(`v: 4` was only used by a test build), and items with a location in `v: 6`.
Until a device has been updated, it skips those items entirely: update every device, the phone included, before relying on end dates or locations.
Adding a location to an item an older device already has leaves its old copy there: later changes (a new date, say) don't reach it,
and if you edit that old copy, it can replace the newer one after the update, without the location.
A device running an older zerohour skips just those items and shows "N synced item(s) need a newer zerohour"; everything else keeps syncing.
After updating that device, the items it skipped arrive with its first sync, which compares everything once by itself.
(Versions before 0.2.0 needed *Reset sync state* for that.)
Update every device to use these features everywhere.

### Where the password is kept

Never in the database file. zerohour uses your OS keyring (Secret Service / GNOME Keyring / KWallet on Linux,
Keychain on macOS, Credential Manager on Windows). If no keyring is available, for example on a headless machine,
it uses `~/.config/zerohour/sync-password`, a plain-text file readable only by you (`0600`).
The settings screen shows which one is in use.

### Starting over

**Reset sync state** in the settings forgets which versions the server has. Your data isn't touched.
The next sync compares everything again, without creating duplicates. Changing the server URL or database name does this automatically.

## Project layout

- `core/`: all the logic (data model, repeat and countdown math, storage, stats, reminder planning, themes, icons, and the optional sync in `core/src/sync/`). It has no terminal code, so it can be reused by other front ends.
- `tui/`: the Ratatui terminal interface.

## Roadmap

- [x] Core logic and terminal UI
- [x] Optional sync between devices (self-hosted CouchDB)
- [ ] Native Android app sharing the same Rust core
- [x] Desktop reminders (`zerohour remind` with a systemd user timer)

## Development

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check

# The same with sync compiled in
cargo test --features sync
cargo clippy --all-targets --features sync -- -D warnings
```

The sync tests use an in-memory fake CouchDB, so no server is needed. See [CHANGELOG.md](CHANGELOG.md) for what changed.

## License

MIT. See [LICENSE](LICENSE).

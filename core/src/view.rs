//! What the main screen shows, worked out once for every UI.
//!
//! The TUI and the Android app draw the lists differently (a ratatui table vs. Compose rows),
//! but *what* they show must be the same: which tasks and events are listed and in what order,
//! the "due in 3d" / "78 days" texts, which color slot each text uses, and the tagline under
//! the banner. All of that lives here, so the two apps can never drift apart.
//!
//! Nothing in this file draws anything or knows about colors: it returns plain text plus a
//! [`Slot`] (the *name* of a theme color). Each UI turns the slot into a color with
//! [`Theme::slot`](crate::theme::Theme::slot).
//!
//! Like the rest of `core`, every function takes "today" / "now" as a parameter and never
//! reads the clock, so the tests can pretend it's any moment they like.

use std::cmp::Ordering;

use chrono::{Datelike, NaiveDate, NaiveDateTime};

use crate::clock::{TimeFormat, format_time, format_time_short, relative_text};
use crate::icons::{Icon, IconMode};
use crate::model::{Item, Kind, Priority};
use crate::reminders::{reminded_range, reminders_stopped};
use crate::repeat::{days_until, event_is_visible, event_range, event_target, is_overdue};
use crate::theme::Slot;

/// A piece of text plus how to show it: which theme color, and whether it's bold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    /// The text itself, e.g. "due in 3d".
    pub text: String,
    /// The theme color slot to draw it in.
    pub slot: Slot,
    /// Drawn bold (only "today!" on an event's countdown, so it jumps out).
    pub bold: bool,
}

impl Label {
    /// A label in normal weight. `impl Into<String>` accepts both `&str` and `String`.
    fn plain(text: impl Into<String>, slot: Slot) -> Label {
        Label {
            text: text.into(),
            slot,
            bold: false,
        }
    }
}

// ---- the lists ---------------------------------------------------------------------------

/// The tasks to list: open (not completed) tasks only, sorted for the screen.
///
/// Completed tasks stay in the database as history (and count in the stats), but aren't listed.
///
/// Order, so the next task due is at the top:
/// 1. due date, soonest first, no date last. Overdue tasks need no rule of their own: they are
///    exactly the tasks dated before today, so they come first, the longest overdue on top;
/// 2. on the same day, timed tasks first, earliest first;
/// 3. on the same date and time, highest priority first;
/// 4. then the oldest task first (when it was created).
pub fn open_tasks(items: &[Item]) -> Vec<Item> {
    let mut tasks: Vec<Item> = items
        .iter()
        .filter(|i| i.kind == Kind::Task && !i.is_completed())
        .cloned()
        .collect();
    // `sort_by` takes a function comparing two items. `then_with` only looks at the next rule
    // when the previous one is a tie. In the priority rule `b` and `a` are swapped on purpose:
    // that reverses the order, so High (the largest) comes first.
    tasks.sort_by(|a, b| {
        some_first(a.date, b.date)
            .then_with(|| some_first(a.due_time, b.due_time))
            .then_with(|| b.priority.cmp(&a.priority))
            .then_with(|| a.created_at.cmp(&b.created_at))
    });
    tasks
}

/// Compares two optional values: both present → by value; a present one comes before a
/// missing one ("no due date" sorts last).
///
/// `<T: Ord>` makes this *generic*: it works for any type that can be ordered (dates, times).
fn some_first<T: Ord>(a: Option<T>, b: Option<T>) -> Ordering {
    match (a, b) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// An event plus its precomputed countdown, so drawing doesn't redo date math.
#[derive(Debug, Clone)]
pub struct EventRow {
    /// The event itself.
    pub item: Item,
    /// The date being counted down to (rolled forward if repeating).
    pub target: Option<NaiveDate>,
    /// Days from today to `target`: 0 = today, negative = already passed.
    pub days: Option<i64>,
    /// Set while today is inside the event's range (an event with an end date): which day
    /// of it this is. Such events are listed first, and show "12 days left".
    pub running: Option<RunningDay>,
}

/// Where today falls in a running event's range: "day 5 of 24, 19 days left".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunningDay {
    /// Which day of the range today is, from 1.
    pub day: i64,
    /// How many days the range has.
    pub of: i64,
    /// Days after today until the last day: 0 on the last day.
    pub days_left: i64,
}

impl RunningDay {
    /// Today's place in `item`'s range, if it has one and today is inside it.
    pub fn of_item(item: &Item, today: NaiveDate) -> Option<RunningDay> {
        // `.filter(...)` keeps the value only if the test passes: here, a range containing
        // today.
        let range = event_range(item, today).filter(|range| range.contains(today))?;
        Some(RunningDay {
            day: range.day_number(today),
            of: range.len_days(),
            days_left: days_until(range.end, today),
        })
    }
}

/// The events to list, with their countdowns, sorted soonest first.
///
/// Running events (today is inside their range) come first, the one ending soonest on top.
/// Passed one-off events are left out unless they were marked "keep after pass", or
/// `show_passed` is on (the TUI's `p` key), so you can still edit or delete them. Passed events
/// go to the bottom, the most recently passed first; events without a date go last.
pub fn event_rows(items: &[Item], today: NaiveDate, show_passed: bool) -> Vec<EventRow> {
    let mut events: Vec<EventRow> = items
        .iter()
        .filter(|i| i.kind == Kind::Event)
        .filter(|i| show_passed || event_is_visible(i, today))
        .map(|i| {
            let target = event_target(i, today);
            EventRow {
                item: i.clone(),
                target,
                days: target.map(|t| days_until(t, today)),
                running: RunningDay::of_item(i, today),
            }
        })
        .collect();
    // `sort_by_key` sorts by a computed key; tuples compare element by element, so the first
    // number picks the group (running, upcoming, passed, no date) and the second orders
    // inside it.
    events.sort_by_key(|e| match (e.running, e.days) {
        (Some(running), _) => (0, running.days_left),
        (None, Some(d)) if d >= 0 => (1, d),
        (None, Some(d)) => (2, -d),
        (None, None) => (3, 0),
    });
    events
}

// ---- tagline -----------------------------------------------------------------------------

/// The soonest *upcoming* event in a sorted event list, as (title, days until it).
///
/// Passed events (shown with `p`) have negative days and are skipped. The list from
/// [`event_rows`] is already soonest first, so this is the first upcoming one.
/// The returned `&str` borrows the title from `events`, so no text is copied.
pub fn next_upcoming(events: &[EventRow]) -> Option<(&str, i64)> {
    // `find_map` walks the list and returns the first `Some(...)` the closure produces.
    events.iter().find_map(|row| match row.days {
        Some(days) if days >= 0 => Some((row.item.title.as_str(), days)),
        _ => None,
    })
}

/// The tagline under the banner for a sorted event list (see [`event_rows`]): a running event
/// first ("Advent of Cyber: day 5 of 24"), else the soonest upcoming one (see
/// [`tagline_text`]), else today's date.
pub fn tagline(events: &[EventRow], today: NaiveDate) -> String {
    // Running events are sorted first, so only the first row needs checking.
    if let Some(row) = events.first()
        && let Some(running) = row.running
    {
        return format!("{}: day {} of {}", row.item.title, running.day, running.of);
    }
    tagline_text(next_upcoming(events), today)
}

/// The tagline under the banner: "Christmas is today!", "1 day to Christmas", "77 days to
/// Christmas", or the date (e.g. "Fri Oct 09 2026") when there's no upcoming event.
///
/// `next` is the soonest upcoming event as (title, days until it); see [`next_upcoming`].
pub fn tagline_text(next: Option<(&str, i64)>, today: NaiveDate) -> String {
    match next {
        Some((title, 0)) => format!("{title} is today!"),
        Some((title, 1)) => format!("1 day to {title}"),
        Some((title, days)) => format!("{days} days to {title}"),
        None => long_date(today),
    }
}

/// A full date as shown in the header and the tagline: "Fri Oct 09 2026".
pub fn long_date(date: NaiveDate) -> String {
    date.format("%a %b %d %Y").to_string()
}

// ---- row texts ---------------------------------------------------------------------------

/// A date for a list column: "Fri Dec 25" this year, "Oct 07 2027" in other years (so a
/// rolled-over event can't be mistaken for this year's). Empty when there's no date.
pub fn date_text(date: Option<NaiveDate>, today: NaiveDate) -> String {
    date.map(|d| {
        let format = if d.year() == today.year() {
            "%a %b %d"
        } else {
            "%b %d %Y"
        };
        d.format(format).to_string()
    })
    .unwrap_or_default()
}

/// A task's title as listed: repeating tasks get the repeat icon after the title, and one
/// with an end date also its rule and end: "Advent of Cyber room ↻ daily until Dec 24".
pub fn task_title(task: &Item, mode: IconMode) -> String {
    let mut title = task.title.clone();
    if task.repeat.is_repeating() {
        title.push(' ');
        title.push_str(Icon::Repeat.get(mode));
        // `if let`: only when there is an end date.
        if let Some(end) = task.end_date {
            title.push_str(&format!(
                " {} until {}",
                task.repeat.label(),
                end.format("%b %d")
            ));
        }
    }
    title
}

/// The color slot for a task's title: `Danger` when overdue, otherwise normal text.
pub fn task_title_slot(task: &Item, now: NaiveDateTime) -> Slot {
    if is_overdue(task, now) {
        Slot::Danger
    } else {
        Slot::Fg
    }
}

/// The color slot for a priority (its icon and its name, in the list and in the stats):
/// High = danger, Medium = warn, Low = info (the theme's blue).
pub fn priority_slot(priority: Priority) -> Slot {
    match priority {
        Priority::High => Slot::Danger,
        Priority::Medium => Slot::Warn,
        Priority::Low => Slot::Info,
    }
}

/// An event's repeat text, "↻ yearly", or empty for one-off events.
pub fn repeat_text(item: &Item, mode: IconMode) -> String {
    if item.repeat.is_repeating() {
        format!("{} {}", Icon::Repeat.get(mode), item.repeat.label())
    } else {
        String::new()
    }
}

/// A one-line preview of an item's note for a list row, or `None` if it has no note.
///
/// It's the first line that isn't blank. When more text follows on later lines the preview
/// ends in " …", so you can tell there is more to read. The UI still has to shorten it to the
/// room it has.
pub fn note_preview(item: &Item) -> Option<String> {
    // `as_deref` borrows the `Option<String>` as an `Option<&str>`; `?` returns `None` early
    // when there is no note.
    let note = item.notes.as_deref()?;
    // An iterator over the lines that have text. `next()` takes them one at a time, so it has
    // to be `mut`: asking for a line moves the iterator on.
    let mut lines = note.lines().filter(|line| !line.trim().is_empty());
    let first = lines.next()?;
    // Splitting on whitespace and joining again turns tabs and runs of spaces into single
    // spaces, so nothing in the note can upset the column layout.
    let mut preview = first.split_whitespace().collect::<Vec<_>>().join(" ");
    if lines.next().is_some() {
        preview.push_str(" …");
    }
    Some(preview)
}

/// An item's location for display, or `None` if it has none (or only blanks).
///
/// The form already saves it on one line, but a synced document could hold anything, so line
/// breaks and runs of spaces are turned into single spaces here too.
pub fn location_text(item: &Item) -> Option<String> {
    let words: Vec<&str> = item.location.as_deref()?.split_whitespace().collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// The date and repeat of an item in full, for a detail view:
/// "Thu Oct 15 2026 · 2:00 PM · ↻ Mon–Thu", or "No date".
///
/// Unlike the list columns, dates are never shortened here, so the year is always shown.
/// Repeating events show their next occurrence (the date the list counts down to), and events
/// with an end date show the whole range: "Tue Dec 01 2026 – Thu Dec 24 2026".
pub fn when_text(item: &Item, today: NaiveDate, mode: IconMode, time_format: TimeFormat) -> String {
    // Collect the parts that apply, then join them with a "·".
    let mut parts = Vec::new();

    // The date. The three cases: an event with a range, an event, and a task.
    let date = match (event_range(item, today), item.kind) {
        (Some(range), _) => Some(format!(
            "{} – {}",
            long_date(range.start),
            long_date(range.end)
        )),
        (None, Kind::Event) => event_target(item, today).map(long_date),
        (None, Kind::Task) => item.date.map(long_date),
    };
    parts.push(date.unwrap_or_else(|| "No date".to_string()));

    // The due time and the "until" date only mean something on tasks (see `Item`).
    let is_task = item.kind == Kind::Task;
    if let Some(time) = item.due_time.filter(|_| is_task) {
        parts.push(format_time(time, time_format));
    }
    if item.repeat.is_repeating() {
        let mut repeat = repeat_text(item, mode);
        if let Some(end) = item.end_date.filter(|_| is_task) {
            repeat.push_str(&format!(" until {}", long_date(end)));
        }
        parts.push(repeat);
    }
    parts.join(" · ")
}

/// The "due in 3d" text for a task, and which color slot to draw it in: `Danger` once overdue,
/// `Warn` today and tomorrow, and the Tasks color (`Task`) after that. Far-off events do the
/// same with the Events color (see [`countdown_label`]).
///
/// `narrow` gives the short forms ("3d", "tmrw") used under 60 columns and on the phone.
/// Tasks with a due time get the timed forms (see [`timed_due_label`]) from their due day on;
/// once that day is over they read like untimed ones ("! 1d overdue"), since a task is overdue
/// by the day, not the hour (see [`is_overdue`]). A task without a date gets an empty label.
pub fn due_label(
    task: &Item,
    now: NaiveDateTime,
    narrow: bool,
    mode: IconMode,
    time_format: TimeFormat,
) -> Label {
    // `let ... else` : if the pattern doesn't match (no date), run the `else` block, which
    // must leave the function.
    let Some(due) = task.date else {
        return Label::plain("", Slot::Muted);
    };
    let today = now.date();
    let days = days_until(due, today);
    // A due time only changes the text up to the end of the due day (`days >= 0`). After
    // that, fall through to the untimed forms below. (`if let ... && ...` is a "let chain":
    // the pattern must match AND the condition must hold.)
    if let Some(time) = task.due_time
        && days >= 0
    {
        return timed_due_label(due.and_time(time), days, now, narrow, time_format);
    }
    let overdue = Icon::Overdue.get(mode);
    // Match on (days, narrow) together; guards (`if d > 0`) refine an arm further.
    let text = match (days, narrow) {
        (0, false) => "due today".to_string(),
        (0, true) => "today".to_string(),
        (1, false) => "due tomorrow".to_string(),
        (1, true) => "tmrw".to_string(),
        (d, false) if d > 0 => format!("due in {d}d"),
        (d, true) if d > 0 => format!("{d}d"),
        (d, false) => format!("{overdue} {}d overdue", -d),
        (d, true) => format!("{overdue}{}d", -d),
    };
    let slot = match days {
        d if d < 0 => Slot::Danger,
        0 | 1 => Slot::Warn,
        _ => Slot::Task,
    };
    Label::plain(text, slot)
}

/// The due text for a task with a due time, due today or later (`days >= 0`; earlier days use
/// the untimed forms): "today 2:00 PM · in 3h", "today 2:00 PM" once that time has come,
/// "tomorrow 9:30 AM", or "in 3d · 2:00 PM". Narrow mode keeps just "3h" (today, still ahead),
/// "today" (today, time come), "2PM" (tomorrow) or "3d".
///
/// A time that has come today is never shown as late: no danger color, no overdue marker, no
/// "in 0h". The task is still on time until midnight.
fn timed_due_label(
    due: NaiveDateTime,
    days: i64,
    now: NaiveDateTime,
    narrow: bool,
    time_format: TimeFormat,
) -> Label {
    let (relative, _) = relative_text(due, now);
    let time = format_time(due.time(), time_format);
    // From the due minute itself (14:00:00) the countdown is over. Just before it, the
    // countdown still runs, rounded down: "in 1m" at 13:59:00, "in 0m" from 13:59:01.
    let time_has_come = now >= due;
    let text = match (days, time_has_come, narrow) {
        (0, true, false) => format!("today {time}"),
        (0, true, true) => "today".to_string(),
        (0, false, false) => format!("today {time} · in {relative}"),
        (0, false, true) => relative,
        (1, _, false) => format!("tomorrow {time}"),
        (1, _, true) => format_time_short(due.time(), time_format),
        (d, _, false) => format!("in {d}d · {time}"),
        (d, _, true) => format!("{d}d"),
    };
    let slot = match days {
        0 | 1 => Slot::Warn,
        _ => Slot::Task,
    };
    Label::plain(text, slot)
}

/// The daily-reminder mark for an event row: which icon, in which color slot. `None` for an
/// event without an end date, so lists that don't use the feature look exactly as before.
///
/// - [`Icon::RemindersStopped`], muted: stopped for the current range.
/// - [`Icon::DailyReminder`] in the accent color: the range is running, so today has (or had)
///   a reminder.
/// - [`Icon::DailyReminder`], muted: the range hasn't started yet (or a one-off one passed).
pub fn reminder_mark(item: &Item, today: NaiveDate) -> Option<(Icon, Slot)> {
    if item.kind != Kind::Event || item.end_date.is_none() {
        return None;
    }
    Some(if reminders_stopped(item, today) {
        (Icon::RemindersStopped, Slot::Muted)
    } else if reminded_range(item, today).is_some() {
        (Icon::DailyReminder, Slot::Accent)
    } else {
        (Icon::DailyReminder, Slot::Muted)
    })
}

/// The countdown column for one event row: [`running_label`] while its range runs, else
/// [`countdown_label`].
pub fn event_label(row: &EventRow, narrow: bool) -> Label {
    match row.running {
        Some(running) => running_label(running, narrow),
        None => countdown_label(row.days, narrow),
    }
}

/// The countdown column for a running event: "12 days left" ("12d" when narrow), and
/// "last day!" ("last!") on its last day, in the `Ok` slot so it stands out from countdowns.
pub fn running_label(running: RunningDay, narrow: bool) -> Label {
    let text = match (running.days_left, narrow) {
        (0, false) => "last day!".to_string(),
        (0, true) => "last!".to_string(),
        (1, false) => "1 day left".to_string(),
        (n, false) => format!("{n} days left"),
        (n, true) => format!("{n}d"),
    };
    Label {
        text,
        slot: Slot::Ok,
        bold: running.days_left == 0,
    }
}

/// The "78 days" text for an event's countdown, and how to show it.
///
/// `days` is from [`EventRow::days`]: `None` means the event has no date (shouldn't happen, but
/// old or synced data might), which shows "no date" in the danger color.
pub fn countdown_label(days: Option<i64>, narrow: bool) -> Label {
    let Some(days) = days else {
        return Label::plain("no date", Slot::Danger);
    };
    let text = match (days, narrow) {
        (0, _) => "today!".to_string(),
        (1, false) => "tomorrow".to_string(),
        (d, false) if d > 0 => format!("{d} days"),
        (d, true) if d > 0 => format!("{d}d"),
        (d, false) => format!("{}d ago", -d),
        (d, true) => format!("-{}d", -d),
    };
    // `1..=7` is an inclusive range pattern: matches 1 through 7.
    let slot = match days {
        0 => Slot::Ok,
        1..=7 => Slot::Warn,
        d if d > 7 => Slot::Event,
        _ => Slot::Muted,
    };
    Label {
        text,
        slot,
        bold: days == 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RepeatRule;
    use chrono::{NaiveTime, TimeDelta, Utc};

    /// "Now" for these tests: Fri Oct 9 2026, 00:30.
    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 10, 9)
            .unwrap()
            .and_hms_opt(0, 30, 0)
            .unwrap()
    }

    /// A task due `days` from today (None = no date), at an optional (hour, minute).
    fn task(title: &str, days: Option<i64>, time: Option<(u32, u32)>, p: Priority) -> Item {
        let mut item = Item::new(Kind::Task, title, Utc::now());
        item.date = days.map(|d| now().date() + TimeDelta::days(d));
        item.due_time = time.map(|(h, m)| NaiveTime::from_hms_opt(h, m, 0).unwrap());
        item.priority = p;
        item
    }

    /// A one-off event `days` from today.
    fn event(title: &str, days: i64, keep: bool) -> Item {
        let mut item = Item::new(Kind::Event, title, Utc::now());
        item.date = Some(now().date() + TimeDelta::days(days));
        item.keep_after_pass = keep;
        item
    }

    fn titles(tasks: &[Item]) -> Vec<&str> {
        tasks.iter().map(|t| t.title.as_str()).collect()
    }

    /// `item` with its creation time set to `minute` minutes after a fixed moment, so tests can
    /// say which of two tasks is older without depending on the clock.
    fn created(mut item: Item, minute: i64) -> Item {
        let base = NaiveDate::from_ymd_opt(2026, 1, 1)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc();
        item.created_at = base + TimeDelta::minutes(minute);
        item
    }

    #[test]
    fn tasks_sort_by_date_then_time_then_priority_then_creation() {
        let mut done = task("done", Some(-3), None, Priority::High);
        done.completed_at = Some(Utc::now());
        let items = vec![
            task("low no date", None, None, Priority::Low),
            task("high no date", None, None, Priority::High),
            task("high later", Some(5), None, Priority::High),
            task("low untimed today", Some(0), None, Priority::Low),
            task("high untimed today", Some(0), None, Priority::High),
            task("low 9am today", Some(0), Some((9, 0)), Priority::Low),
            task("low 8am today", Some(0), Some((8, 0)), Priority::Low),
            task("high 9am today", Some(0), Some((9, 0)), Priority::High),
            task("low 1d overdue", Some(-1), None, Priority::Low),
            task("high 1d overdue", Some(-1), None, Priority::High),
            task("medium 4d overdue", Some(-4), None, Priority::Medium),
            done,
            event("not a task", 3, false),
        ];
        assert_eq!(
            titles(&open_tasks(&items)),
            [
                // Overdue first, the longest overdue on top (no special rule: earliest date).
                "medium 4d overdue",
                "high 1d overdue",
                "low 1d overdue",
                // Today: timed tasks first by time; at the same time, High before Low.
                "low 8am today",
                "high 9am today",
                "low 9am today",
                // Then today's untimed tasks, by priority.
                "high untimed today",
                "low untimed today",
                "high later",
                // No date last, by priority.
                "high no date",
                "low no date",
            ]
        );
    }

    #[test]
    fn tasks_with_the_same_date_time_and_priority_keep_the_oldest_first() {
        // Listed newest first (and titled out of alphabetical order) on purpose, so neither
        // the input order nor the title can be what puts them right.
        let items = vec![
            created(task("a newest", Some(2), None, Priority::Medium), 30),
            created(task("c middle", Some(2), None, Priority::Medium), 20),
            created(task("b oldest", Some(2), None, Priority::Medium), 10),
            created(task("z undated newer", None, None, Priority::Low), 50),
            created(task("y undated older", None, None, Priority::Low), 40),
        ];
        assert_eq!(
            titles(&open_tasks(&items)),
            [
                "b oldest",
                "c middle",
                "a newest",
                "y undated older",
                "z undated newer"
            ]
        );
    }

    #[test]
    fn events_sort_upcoming_then_passed_and_hide_passed_one_offs() {
        let mut yearly = event("yearly, rolled over", -10, false);
        yearly.repeat = RepeatRule::Yearly;
        let items = vec![
            event("in 9", 9, false),
            event("today", 0, false),
            event("passed, hidden", -2, false),
            event("passed long ago, kept", -30, true),
            event("passed recently, kept", -1, true),
            yearly,
        ];
        let today = now().date();
        let rows = event_rows(&items, today, false);
        let order: Vec<&str> = rows.iter().map(|r| r.item.title.as_str()).collect();
        assert_eq!(
            order,
            [
                "today",
                "in 9",
                "yearly, rolled over",
                "passed recently, kept",
                "passed long ago, kept",
            ]
        );
        assert_eq!(rows[2].days, Some(355), "a yearly event rolls to next year");
        // With `p`, the hidden one shows too, among the passed ones.
        let all = event_rows(&items, today, true);
        assert!(all.iter().any(|r| r.item.title == "passed, hidden"));
        assert_eq!(all.len(), items.len());
    }

    /// A yearly Dec 1–24 event, and a plain Christmas countdown.
    fn advent_and_christmas() -> Vec<Item> {
        let day = |m: u32, d: u32| NaiveDate::from_ymd_opt(2026, m, d).unwrap();
        let mut advent = Item::new(Kind::Event, "Advent of Cyber", chrono::Utc::now());
        advent.date = Some(day(12, 1));
        advent.end_date = Some(day(12, 24));
        advent.repeat = RepeatRule::Yearly;
        let mut christmas = Item::new(Kind::Event, "Christmas", chrono::Utc::now());
        christmas.date = Some(day(12, 25));
        christmas.repeat = RepeatRule::Yearly;
        // Christmas first, so the sort has something to do.
        vec![christmas, advent]
    }

    #[test]
    fn a_running_event_is_listed_first_with_its_day_and_days_left() {
        let items = advent_and_christmas();
        let dec = |d: u32| NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
        let rows = event_rows(&items, dec(5), false);
        assert_eq!(rows[0].item.title, "Advent of Cyber");
        assert_eq!(
            rows[0].running,
            Some(RunningDay {
                day: 5,
                of: 24,
                days_left: 19
            })
        );
        // It counts down to its last day; the date column shows that day.
        assert_eq!(rows[0].target, Some(dec(24)));
        assert_eq!(event_label(&rows[0], false).text, "19 days left");
        assert_eq!(event_label(&rows[0], true).text, "19d");
        assert_eq!(event_label(&rows[0], false).slot, Slot::Ok);
        assert_eq!(rows[1].running, None);
        assert_eq!(event_label(&rows[1], false).text, "20 days");
        assert_eq!(tagline(&rows, dec(5)), "Advent of Cyber: day 5 of 24");

        // The last day.
        let rows = event_rows(&items, dec(24), false);
        let last = event_label(&rows[0], false);
        assert_eq!((last.text.as_str(), last.bold), ("last day!", true));
        assert_eq!(event_label(&rows[0], true).text, "last!");
        assert_eq!(tagline(&rows, dec(24)), "Advent of Cyber: day 24 of 24");

        // Before it starts: an ordinary countdown to Dec 1 (which is sooner than Christmas).
        let rows = event_rows(
            &items,
            NaiveDate::from_ymd_opt(2026, 11, 22).unwrap(),
            false,
        );
        assert_eq!(rows[0].item.title, "Advent of Cyber");
        assert_eq!(rows[0].running, None);
        assert_eq!(event_label(&rows[0], false).text, "9 days");

        // The day after: it counts to next year's Dec 1 and goes below Christmas.
        let rows = event_rows(&items, dec(25), false);
        assert_eq!(rows[0].item.title, "Christmas");
        assert_eq!(rows[1].target, NaiveDate::from_ymd_opt(2027, 12, 1));
        assert_eq!(tagline(&rows, dec(25)), "Christmas is today!");
    }

    #[test]
    fn a_task_with_an_until_date_names_it_in_its_title() {
        let mut room = Item::new(Kind::Task, "Advent of Cyber room", chrono::Utc::now());
        room.date = NaiveDate::from_ymd_opt(2026, 12, 1);
        room.repeat = RepeatRule::Daily;
        assert_eq!(
            task_title(&room, IconMode::Unicode),
            format!(
                "Advent of Cyber room {}",
                Icon::Repeat.get(IconMode::Unicode)
            )
        );
        room.end_date = NaiveDate::from_ymd_opt(2026, 12, 24);
        assert_eq!(
            task_title(&room, IconMode::Unicode),
            format!(
                "Advent of Cyber room {} daily until Dec 24",
                Icon::Repeat.get(IconMode::Unicode)
            )
        );
        // A one-off task's end date (never set by the form) changes nothing.
        room.repeat = RepeatRule::None;
        assert_eq!(task_title(&room, IconMode::Unicode), "Advent of Cyber room");
    }

    #[test]
    fn reminder_marks_follow_the_range_and_the_stop() {
        let mut items = advent_and_christmas();
        let day = |m: u32, d: u32| NaiveDate::from_ymd_opt(2026, m, d).unwrap();
        let christmas = items[0].clone();
        // No end date: no mark, so the list looks as it always did.
        assert_eq!(reminder_mark(&christmas, day(12, 10)), None);
        let advent = &mut items[1];
        assert_eq!(
            reminder_mark(advent, day(11, 22)),
            Some((Icon::DailyReminder, Slot::Muted)),
            "not started yet"
        );
        assert_eq!(
            reminder_mark(advent, day(12, 10)),
            Some((Icon::DailyReminder, Slot::Accent)),
            "running"
        );
        advent.reminders_stopped_for = Some(day(12, 1));
        assert_eq!(
            reminder_mark(advent, day(12, 10)),
            Some((Icon::RemindersStopped, Slot::Muted)),
            "stopped"
        );
        // The day after: next year's range, not stopped, not started.
        assert_eq!(
            reminder_mark(advent, day(12, 25)),
            Some((Icon::DailyReminder, Slot::Muted))
        );
    }

    #[test]
    fn tagline_wording_and_next_upcoming_skips_passed_events() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 9).unwrap();
        assert_eq!(
            tagline_text(Some(("Launch day", 0)), today),
            "Launch day is today!"
        );
        assert_eq!(
            tagline_text(Some(("Conference", 1)), today),
            "1 day to Conference"
        );
        assert_eq!(
            tagline_text(Some(("Christmas", 77)), today),
            "77 days to Christmas"
        );
        assert_eq!(tagline_text(None, today), "Fri Oct 09 2026");

        let rows = event_rows(
            &[event("kept", -1, true), event("soon", 4, false)],
            now().date(),
            true,
        );
        assert_eq!(next_upcoming(&rows), Some(("soon", 4)));
        assert_eq!(next_upcoming(&[]), None);
    }

    #[test]
    fn untimed_due_labels_wide_and_narrow() {
        let mode = IconMode::Unicode;
        let f = TimeFormat::Hour12;
        let cases = [
            (Some(0), "due today", "today", Slot::Warn),
            (Some(1), "due tomorrow", "tmrw", Slot::Warn),
            (Some(3), "due in 3d", "3d", Slot::Task),
            (Some(-2), "! 2d overdue", "!2d", Slot::Danger),
        ];
        for (days, wide, narrow, slot) in cases {
            let t = task("t", days, None, Priority::Low);
            assert_eq!(
                due_label(&t, now(), false, mode, f),
                Label::plain(wide, slot)
            );
            assert_eq!(
                due_label(&t, now(), true, mode, f),
                Label::plain(narrow, slot)
            );
        }
        let no_date = task("t", None, None, Priority::Low);
        assert_eq!(due_label(&no_date, now(), false, mode, f).text, "");
    }

    #[test]
    fn timed_due_labels_wide_and_narrow() {
        let mode = IconMode::Unicode;
        let f = TimeFormat::Hour12;
        let cases = [
            (0, (12, 0), "today 12:00 PM · in 11h", "11h", Slot::Warn),
            (1, (12, 0), "tomorrow 12:00 PM", "12PM", Slot::Warn),
            (3, (12, 0), "in 3d · 12:00 PM", "3d", Slot::Task),
            // Due yesterday: overdue by the day, so the untimed forms.
            (-1, (1, 30), "! 1d overdue", "!1d", Slot::Danger),
            (-3, (23, 0), "! 3d overdue", "!3d", Slot::Danger),
        ];
        for (days, time, wide, narrow, slot) in cases {
            let t = task("t", Some(days), Some(time), Priority::Low);
            assert_eq!(
                due_label(&t, now(), false, mode, f),
                Label::plain(wide, slot)
            );
            assert_eq!(
                due_label(&t, now(), true, mode, f),
                Label::plain(narrow, slot)
            );
        }
    }

    #[test]
    fn a_timed_task_whose_time_has_come_today_is_not_late() {
        // A task due today (Oct 9) at 2:00 PM, looked at through the day and into Oct 10.
        let mode = IconMode::Unicode;
        let mut t = task("t", Some(0), Some((14, 0)), Priority::Low);
        let day = now().date();
        let at = |h, m, s| day.and_hms_opt(h, m, s).unwrap();
        let next_midnight = (day + TimeDelta::days(1)).and_hms_opt(0, 0, 0).unwrap();
        // (moment, wide 12h, wide 24h, narrow, slot). Narrow is the same in 12h and 24h.
        let cases = [
            (
                at(11, 0, 0),
                "today 2:00 PM · in 3h",
                "today 14:00 · in 3h",
                "3h",
                Slot::Warn,
            ),
            // The final minute still counts down (rounded down, so "1m" at 13:59:00)...
            (
                at(13, 59, 0),
                "today 2:00 PM · in 1m",
                "today 14:00 · in 1m",
                "1m",
                Slot::Warn,
            ),
            (
                at(13, 59, 1),
                "today 2:00 PM · in 0m",
                "today 14:00 · in 0m",
                "0m",
                Slot::Warn,
            ),
            (
                at(13, 59, 59),
                "today 2:00 PM · in 0m",
                "today 14:00 · in 0m",
                "0m",
                Slot::Warn,
            ),
            // ...and from 2:00 PM on, just the time, in the same due-today color.
            (
                at(14, 0, 0),
                "today 2:00 PM",
                "today 14:00",
                "today",
                Slot::Warn,
            ),
            (
                at(17, 0, 0),
                "today 2:00 PM",
                "today 14:00",
                "today",
                Slot::Warn,
            ),
            (
                at(23, 59, 59),
                "today 2:00 PM",
                "today 14:00",
                "today",
                Slot::Warn,
            ),
            // Midnight: the day is over, so it's overdue.
            (
                next_midnight,
                "! 1d overdue",
                "! 1d overdue",
                "!1d",
                Slot::Danger,
            ),
        ];
        for (moment, wide12, wide24, narrow, slot) in cases {
            let label = |narrow, f| due_label(&t, moment, narrow, mode, f);
            assert_eq!(
                label(false, TimeFormat::Hour12),
                Label::plain(wide12, slot),
                "at {moment}"
            );
            assert_eq!(
                label(false, TimeFormat::Hour24),
                Label::plain(wide24, slot),
                "at {moment}"
            );
            for f in [TimeFormat::Hour12, TimeFormat::Hour24] {
                assert_eq!(label(true, f), Label::plain(narrow, slot), "at {moment}");
            }
            // The title turns red only once it's overdue, at midnight.
            let title = if moment < next_midnight {
                Slot::Fg
            } else {
                Slot::Danger
            };
            assert_eq!(task_title_slot(&t, moment), title, "at {moment}");
        }

        // The edges of the day: due at 11:59 PM and at 12:00 AM.
        t.due_time = NaiveTime::from_hms_opt(23, 59, 0);
        let label = |moment| due_label(&t, moment, false, mode, TimeFormat::Hour12);
        assert_eq!(label(at(23, 59, 0)).text, "today 11:59 PM");
        assert_eq!(label(next_midnight).text, "! 1d overdue");
        t.due_time = NaiveTime::from_hms_opt(0, 0, 0);
        let label = |moment| due_label(&t, moment, false, mode, TimeFormat::Hour12);
        assert_eq!(
            label(at(0, 0, 0)),
            Label::plain("today 12:00 AM", Slot::Warn)
        );
        assert_eq!(label(at(23, 59, 0)).text, "today 12:00 AM");
        assert_eq!(label(next_midnight).text, "! 1d overdue");
    }

    #[test]
    fn timed_labels_on_the_nights_the_clocks_change() {
        // Wall-clock times, no zone: the US 2026 change nights read like any other day.
        let mode = IconMode::Unicode;
        let f = TimeFormat::Hour12;
        let mut t = task("t", None, Some((2, 30)), Priority::Low);
        let wide = |t: &Item, moment| due_label(t, moment, false, mode, f).text;

        // Spring forward, Sun Mar 8: due at 2:30 AM, a time the clock skips.
        let spring = NaiveDate::from_ymd_opt(2026, 3, 8).unwrap();
        t.date = Some(spring);
        // At 1:59 the countdown is by the clock face (31 minutes; really one, since 2:00 is
        // skipped). That's the known "in 3h can be off by an hour" on these nights.
        assert_eq!(
            wide(&t, spring.and_hms_opt(1, 59, 0).unwrap()),
            "today 2:30 AM · in 31m"
        );
        // The clock jumps from 1:59 to 3:00: the time has come, and it's not late.
        assert_eq!(
            wide(&t, spring.and_hms_opt(3, 0, 0).unwrap()),
            "today 2:30 AM"
        );
        assert_eq!(
            wide(&t, spring.and_hms_opt(23, 59, 0).unwrap()),
            "today 2:30 AM"
        );
        let monday = NaiveDate::from_ymd_opt(2026, 3, 9).unwrap();
        assert_eq!(
            wide(&t, monday.and_hms_opt(0, 0, 0).unwrap()),
            "! 1d overdue"
        );

        // Fall back, Sun Nov 1: due at 1:30 AM, a time the clock shows twice.
        let fall = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
        t.date = Some(fall);
        t.due_time = NaiveTime::from_hms_opt(1, 30, 0);
        assert_eq!(
            wide(&t, fall.and_hms_opt(1, 30, 0).unwrap()),
            "today 1:30 AM"
        );
        assert_eq!(
            wide(&t, fall.and_hms_opt(23, 59, 0).unwrap()),
            "today 1:30 AM"
        );
        let monday = NaiveDate::from_ymd_opt(2026, 11, 2).unwrap();
        assert_eq!(
            wide(&t, monday.and_hms_opt(0, 0, 0).unwrap()),
            "! 1d overdue"
        );
    }

    #[test]
    fn countdown_labels() {
        let today = countdown_label(Some(0), false);
        assert_eq!(
            (today.text.as_str(), today.slot, today.bold),
            ("today!", Slot::Ok, true)
        );
        assert_eq!(
            countdown_label(Some(1), false),
            Label::plain("tomorrow", Slot::Warn)
        );
        assert_eq!(
            countdown_label(Some(1), true),
            Label::plain("1d", Slot::Warn)
        );
        assert_eq!(
            countdown_label(Some(8), false),
            Label::plain("8 days", Slot::Event)
        );
        assert_eq!(
            countdown_label(Some(-3), false),
            Label::plain("3d ago", Slot::Muted)
        );
        assert_eq!(
            countdown_label(Some(-3), true),
            Label::plain("-3d", Slot::Muted)
        );
        assert_eq!(
            countdown_label(None, true),
            Label::plain("no date", Slot::Danger)
        );
    }

    #[test]
    fn small_texts() {
        let today = now().date();
        assert_eq!(date_text(Some(today), today), "Fri Oct 09");
        assert_eq!(
            date_text(NaiveDate::from_ymd_opt(2027, 10, 7), today),
            "Oct 07 2027"
        );
        assert_eq!(date_text(None, today), "");

        let mut t = task("Report", Some(0), None, Priority::High);
        assert_eq!(task_title(&t, IconMode::Ascii), "Report");
        t.repeat = RepeatRule::Daily;
        assert_eq!(task_title(&t, IconMode::Ascii), "Report ~");
        assert_eq!(repeat_text(&t, IconMode::Unicode), "↻ daily");
        assert_eq!(priority_slot(Priority::High), Slot::Danger);
        assert_eq!(priority_slot(Priority::Medium), Slot::Warn);
        assert_eq!(priority_slot(Priority::Low), Slot::Info);
        assert_eq!(
            task_title_slot(&task("x", Some(-1), None, Priority::Low), now()),
            Slot::Danger
        );
        assert_eq!(
            task_title_slot(&task("x", Some(1), None, Priority::Low), now()),
            Slot::Fg
        );
    }

    #[test]
    fn note_preview_is_the_first_line_with_text() {
        let mut item = task("t", None, None, Priority::Low);
        let mut preview = |notes: Option<&str>| {
            item.notes = notes.map(str::to_string);
            note_preview(&item)
        };
        // No note, or only blank space: nothing to show.
        assert_eq!(preview(None), None);
        assert_eq!(preview(Some("")), None);
        assert_eq!(preview(Some("  \n\t\n")), None);
        // One line, with its spacing tidied up.
        assert_eq!(
            preview(Some("bring\tthe  form ")).unwrap(),
            "bring the form"
        );
        // More lines: the first one with text, marked as having more.
        assert_eq!(preview(Some("\nfirst\nsecond")).unwrap(), "first …");
        assert_eq!(preview(Some("only\n\n")).unwrap(), "only");
    }

    #[test]
    fn location_text_is_one_tidy_line_or_nothing() {
        let mut item = task("t", None, None, Priority::Low);
        assert_eq!(location_text(&item), None);
        item.location = Some(" \n ".into());
        assert_eq!(location_text(&item), None);
        item.location = Some("12 Elm St\nSuite  4".into());
        assert_eq!(location_text(&item).unwrap(), "12 Elm St Suite 4");
    }

    #[test]
    fn when_text_shows_the_full_date_time_and_repeat() {
        let text = |item: &Item, format| when_text(item, now().date(), IconMode::Unicode, format);
        let mut item = task("t", None, None, Priority::Low);
        assert_eq!(text(&item, TimeFormat::Hour12), "No date");

        // A repeating, timed task, in both clock formats, then with an end date.
        item = task("t", Some(3), Some((14, 0)), Priority::Low);
        item.repeat = RepeatRule::Weekly;
        assert_eq!(
            text(&item, TimeFormat::Hour12),
            "Mon Oct 12 2026 · 2:00 PM · ↻ weekly"
        );
        item.end_date = NaiveDate::from_ymd_opt(2026, 12, 24);
        assert_eq!(
            text(&item, TimeFormat::Hour24),
            "Mon Oct 12 2026 · 14:00 · ↻ weekly until Thu Dec 24 2026"
        );
    }

    #[test]
    fn when_text_follows_an_events_next_occurrence_and_range() {
        let text =
            |item: &Item| when_text(item, now().date(), IconMode::Unicode, TimeFormat::Hour12);
        // Stored in 2020; the list counts down to this year's, so the detail shows that too.
        let mut item = event("Christmas", 0, false);
        item.date = NaiveDate::from_ymd_opt(2020, 12, 25);
        item.repeat = RepeatRule::Yearly;
        assert_eq!(text(&item), "Fri Dec 25 2026 · ↻ yearly");
        // With an end date: both ends of this year's range, and no "until".
        item.date = NaiveDate::from_ymd_opt(2020, 12, 1);
        item.end_date = NaiveDate::from_ymd_opt(2020, 12, 24);
        assert_eq!(text(&item), "Tue Dec 01 2026 – Thu Dec 24 2026 · ↻ yearly");
        // One-off: just its date.
        assert_eq!(text(&event("Trip", 1, false)), "Sat Oct 10 2026");
    }
}

//! The month-grid date picker that opens over the add/edit dialog's date fields (Ctrl+D or
//! F2 on the date, and on "Ends on" / "Until").
//!
//! For an end date the picker has an *earliest* day (the start): days before it are crossed
//! out, and picking one is refused with a note in the hint line.
//!
//! ```text
//! ╭ October 2026 ───────────────╮
//! │  Su Mo Tu We Th Fr Sa       │
//! │  27 28 29 30  1  2  3       │
//! │   4  5  6  7  8 [9] 10      │
//! │  ...                        │
//! │  ←→↑↓/hjkl day · PgUp/PgDn  │
//! ╰─────────────────────────────╯
//! ```
//!
//! This file has the picker's state ([`Calendar`]), its keys ([`Calendar::handle_key`]) and
//! its drawing ([`draw`]). The date math (which date is in which cell, moving by months) is in
//! `zerohour_core::calendar`, so the Android app can reuse it. Typing a date into the field
//! still works; the picker is just another way to fill it.
//!
//! **Mouse:** while the picker is open, a left click on a day picks it and the scroll wheel
//! changes the month. [`draw`] returns where the grid landed on screen ([`GridArea`]) so a
//! click position can be turned back into a date ([`GridArea::date_at`]).

use chrono::{Datelike, NaiveDate};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use zerohour_core::calendar::{
    WeekStart, add_days, add_months, month_grid, month_title, same_month,
};
use zerohour_core::theme::Theme;

use super::{centered, color, key_hint_lines, popup_block, popup_text_width};

/// Popup width: the longest hint line (29) + 1 column of padding on each side + 2 borders.
const WIDTH: u16 = 33;
/// Popup height: 2 borders + the weekday header + 6 weeks + 2 hint lines.
const HEIGHT: u16 = 11;

/// The picker's state while it's open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Calendar {
    /// The highlighted day; moving it past the month's edge changes the month shown.
    pub cursor: NaiveDate,
    /// The date already in the field, if any (marked so you can see it).
    pub current: Option<NaiveDate>,
    /// Which day the grid's weeks start on.
    pub week_start: WeekStart,
    /// The first day that may be picked, if any (an end date can't be before the start).
    pub earliest: Option<NaiveDate>,
    /// True right after Enter on a day before `earliest`: the hint line then says why
    /// nothing happened. Any other key clears it.
    pub refused: bool,
}

/// What a key press in the picker means for the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalendarOutcome {
    /// Keep the picker open.
    Continue,
    /// Close without changing the date.
    Cancel,
    /// Put this date in the field and close.
    Pick(NaiveDate),
    /// The user switched the first day of the week (to be saved in settings).
    WeekStartChanged(WeekStart),
}

impl Calendar {
    /// Opens on the field's current date, or on today if the field is empty or unreadable.
    pub fn new(current: Option<NaiveDate>, today: NaiveDate, week_start: WeekStart) -> Calendar {
        Calendar {
            cursor: current.unwrap_or(today),
            current,
            week_start,
            earliest: None,
            refused: false,
        }
    }

    /// Only days on or after `earliest` may be picked (see [`Calendar::allows`]). With no date
    /// in the field yet, the picker opens on `earliest` instead of today: an end date is
    /// usually near the start. `self` is taken by value and returned, so calls can be chained
    /// right after [`Calendar::new`].
    pub fn with_earliest(mut self, earliest: Option<NaiveDate>) -> Calendar {
        self.earliest = earliest;
        if let (None, Some(first)) = (self.current, earliest) {
            self.cursor = first;
        }
        self
    }

    /// True if `date` may be picked: on or after the earliest day, if there is one.
    pub fn allows(&self, date: NaiveDate) -> bool {
        // `is_none_or`: true when there's no earliest day, or the closure says yes.
        self.earliest.is_none_or(|first| date >= first)
    }

    /// Handles one key. `today` is needed for the `t` (jump to today) key.
    pub fn handle_key(&mut self, key: KeyEvent, today: NaiveDate) -> CalendarOutcome {
        // Any key after a refused pick clears the note (Enter may set it again below).
        self.refused = false;
        match key.code {
            // Days and weeks. Moving off the shown month simply shows the new month.
            KeyCode::Left | KeyCode::Char('h') => self.cursor = add_days(self.cursor, -1),
            KeyCode::Right | KeyCode::Char('l') => self.cursor = add_days(self.cursor, 1),
            KeyCode::Up | KeyCode::Char('k') => self.cursor = add_days(self.cursor, -7),
            KeyCode::Down | KeyCode::Char('j') => self.cursor = add_days(self.cursor, 7),
            // Whole months (the day is clamped: Jan 31 → Feb 28).
            KeyCode::PageUp => self.cursor = add_months(self.cursor, -1),
            KeyCode::PageDown => self.cursor = add_months(self.cursor, 1),
            KeyCode::Char('t') => self.cursor = today,
            KeyCode::Char('w') => {
                self.week_start = self.week_start.toggled();
                return CalendarOutcome::WeekStartChanged(self.week_start);
            }
            // A day before the earliest one can't be picked: stay open and say why.
            KeyCode::Enter if !self.allows(self.cursor) => self.refused = true,
            KeyCode::Enter => return CalendarOutcome::Pick(self.cursor),
            KeyCode::Esc | KeyCode::Char('q') => return CalendarOutcome::Cancel,
            _ => {}
        }
        CalendarOutcome::Continue
    }
}

/// Width of one day cell on screen: two digits plus a space.
const CELL_WIDTH: u16 = 3;

/// Where the day grid was drawn: the screen cell of its top-left day (row 0, column 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridArea {
    /// Screen column of the first day cell.
    pub x: u16,
    /// Screen row of the first week.
    pub y: u16,
}

impl GridArea {
    /// The date under screen position (`column`, `row`), or `None` if that's not on a day
    /// (outside the grid, or on the header and hint lines).
    pub fn date_at(self, calendar: &Calendar, column: u16, row: u16) -> Option<NaiveDate> {
        // `checked_sub` returns None instead of wrapping around when the click is left of or
        // above the grid.
        let col = usize::from(column.checked_sub(self.x)? / CELL_WIDTH);
        let week = usize::from(row.checked_sub(self.y)?);
        if col >= 7 || week >= 6 {
            return None;
        }
        Some(month_grid(calendar.cursor, calendar.week_start)[week][col])
    }
}

/// Draws the picker centered on the screen and returns where its day grid is.
pub fn draw(frame: &mut Frame, calendar: &Calendar, theme: &Theme, today: NaiveDate) -> GridArea {
    let area = centered(frame.area(), WIDTH, HEIGHT);
    let block = popup_block(
        &format!(" {} ", month_title(calendar.cursor)),
        theme,
        color(theme.accent),
    );
    let inner = block.inner(area);
    let weekdays = Style::new().fg(color(theme.task));

    let mut lines: Vec<Line> = Vec::new();
    // Column headers: "Su Mo Tu ..." (each padded to the cell width).
    let header: Vec<Span> = calendar
        .week_start
        .day_labels()
        .iter()
        .map(|label| Span::styled(format!("{label} "), weekdays))
        .collect();
    lines.push(Line::from(header));

    for week in month_grid(calendar.cursor, calendar.week_start) {
        let cells: Vec<Span> = week
            .iter()
            .map(|&date| {
                Span::styled(
                    format!("{:>2} ", date.day()),
                    day_style(date, calendar, theme, today),
                )
            })
            .collect();
        lines.push(Line::from(cells));
    }
    // Each hint fits its line, so nothing wraps and the popup keeps its fixed height.
    let hint_width = popup_text_width(WIDTH);
    lines.extend(key_hint_lines(
        "←→↑↓/hjkl day · PgUp/Dn month",
        hint_width,
        0,
        theme,
    ));
    // The second hint line, or (right after a refused pick) why nothing was picked. It fits
    // the 29-column hint width: "not before the start (Dec 01)".
    match (calendar.refused, calendar.earliest) {
        (true, Some(first)) => lines.push(Line::from(Span::styled(
            format!("not before the start ({})", first.format("%b %d")),
            Style::new().fg(color(theme.danger)),
        ))),
        _ => lines.extend(key_hint_lines(
            &format!(
                "t today · w week: {} · ⏎ pick",
                calendar.week_start.day_labels()[0]
            ),
            hint_width,
            0,
            theme,
        )),
    }

    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).block(block), area);
    GridArea {
        x: inner.x,
        // The first week is drawn under the weekday header line.
        y: inner.y + 1,
    }
}

/// How one day cell looks. Several things can apply at once; they're layered in order.
fn day_style(date: NaiveDate, calendar: &Calendar, theme: &Theme, today: NaiveDate) -> Style {
    // Base: days of other months and past days are dimmed.
    let mut style = if !same_month(date, calendar.cursor) || date < today {
        Style::new().fg(color(theme.muted))
    } else {
        Style::new().fg(color(theme.fg))
    };
    // A day that can't be picked (before the start): crossed out, so it reads as "no".
    if !calendar.allows(date) {
        style = Style::new()
            .fg(color(theme.muted))
            .add_modifier(Modifier::CROSSED_OUT);
    }
    // The date already in the field.
    if Some(date) == calendar.current {
        style = style.fg(color(theme.ok)).add_modifier(Modifier::BOLD);
    }
    // Today is underlined and in the accent color.
    if date == today {
        style = style
            .fg(color(theme.accent))
            .add_modifier(Modifier::UNDERLINED);
    }
    // The cursor: drawn like the selected row in the lists.
    if date == calendar.cursor {
        style = style
            .bg(color(theme.selection))
            .add_modifier(Modifier::BOLD);
    }
    style
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyModifiers;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn press(calendar: &mut Calendar, code: KeyCode) -> CalendarOutcome {
        calendar.handle_key(KeyEvent::new(code, KeyModifiers::NONE), d(2026, 10, 9))
    }

    #[test]
    fn opens_on_the_field_date_or_today() {
        let today = d(2026, 10, 9);
        let empty = Calendar::new(None, today, WeekStart::Sunday);
        assert_eq!(empty.cursor, today);
        let filled = Calendar::new(Some(d(2026, 12, 25)), today, WeekStart::Sunday);
        assert_eq!(filled.cursor, d(2026, 12, 25));
    }

    #[test]
    fn arrows_and_vim_keys_move_by_day_and_week() {
        let mut cal = Calendar::new(Some(d(2026, 10, 31)), d(2026, 10, 9), WeekStart::Sunday);
        press(&mut cal, KeyCode::Right);
        assert_eq!(cal.cursor, d(2026, 11, 1), "crosses into the next month");
        press(&mut cal, KeyCode::Char('h'));
        press(&mut cal, KeyCode::Char('k'));
        assert_eq!(cal.cursor, d(2026, 10, 24));
        press(&mut cal, KeyCode::Down);
        press(&mut cal, KeyCode::Char('j'));
        assert_eq!(cal.cursor, d(2026, 11, 7));
        press(&mut cal, KeyCode::Up);
        press(&mut cal, KeyCode::Left);
        press(&mut cal, KeyCode::Char('l'));
        assert_eq!(cal.cursor, d(2026, 10, 31));
    }

    #[test]
    fn page_keys_move_months_and_t_jumps_to_today() {
        let mut cal = Calendar::new(Some(d(2026, 1, 31)), d(2026, 10, 9), WeekStart::Sunday);
        press(&mut cal, KeyCode::PageDown);
        assert_eq!(cal.cursor, d(2026, 2, 28));
        press(&mut cal, KeyCode::PageUp);
        assert_eq!(cal.cursor, d(2026, 1, 28));
        press(&mut cal, KeyCode::Char('t'));
        assert_eq!(cal.cursor, d(2026, 10, 9));
    }

    #[test]
    fn enter_picks_esc_cancels_w_switches_week_start() {
        let mut cal = Calendar::new(None, d(2026, 10, 9), WeekStart::Sunday);
        press(&mut cal, KeyCode::Right);
        assert_eq!(
            press(&mut cal, KeyCode::Enter),
            CalendarOutcome::Pick(d(2026, 10, 10))
        );
        assert_eq!(press(&mut cal, KeyCode::Esc), CalendarOutcome::Cancel);
        assert_eq!(
            press(&mut cal, KeyCode::Char('w')),
            CalendarOutcome::WeekStartChanged(WeekStart::Monday)
        );
        assert_eq!(cal.week_start, WeekStart::Monday);
    }

    #[test]
    fn days_before_the_earliest_are_refused_and_crossed_out() {
        let today = d(2026, 10, 9);
        // An empty end date opens on the start, not on today.
        let mut cal =
            Calendar::new(None, today, WeekStart::Sunday).with_earliest(Some(d(2026, 12, 1)));
        assert_eq!(cal.cursor, d(2026, 12, 1));
        press(&mut cal, KeyCode::Left);
        assert_eq!(press(&mut cal, KeyCode::Enter), CalendarOutcome::Continue);
        assert!(cal.refused, "Nov 30 is before the start");
        press(&mut cal, KeyCode::Right);
        assert!(!cal.refused, "any key clears the note");
        assert_eq!(
            press(&mut cal, KeyCode::Enter),
            CalendarOutcome::Pick(d(2026, 12, 1)),
            "the start itself is fine"
        );
        // A date already in the field still opens on that date.
        let filled = Calendar::new(Some(d(2026, 12, 24)), today, WeekStart::Sunday)
            .with_earliest(Some(d(2026, 12, 1)));
        assert_eq!(filled.cursor, d(2026, 12, 24));

        // Drawn: Nov 30 crossed out, Dec 2 not; after a refusal, the note.
        let theme = &zerohour_core::theme::THEMES[0];
        let mut cal = filled;
        cal.cursor = d(2026, 11, 30);
        assert!(
            day_style(d(2026, 11, 30), &cal, theme, today)
                .add_modifier
                .contains(Modifier::CROSSED_OUT)
        );
        assert!(
            !day_style(d(2026, 12, 2), &cal, theme, today)
                .add_modifier
                .contains(Modifier::CROSSED_OUT)
        );
        press(&mut cal, KeyCode::Enter);
        let screen = draw_to_text(&cal, today);
        assert!(screen.contains("not before the start (Dec 01)"), "{screen}");
    }

    /// The picker drawn on an 80×24 screen, as text.
    fn draw_to_text(cal: &Calendar, today: NaiveDate) -> String {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let theme = &zerohour_core::theme::THEMES[0];
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| {
                draw(frame, cal, theme, today);
            })
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn clicks_map_to_the_dates_drawn_there() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use zerohour_core::theme::THEMES;

        let cal = Calendar::new(Some(d(2026, 10, 9)), d(2026, 10, 9), WeekStart::Sunday);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let mut grid = None;
        terminal
            .draw(|frame| grid = Some(draw(frame, &cal, &THEMES[0], d(2026, 10, 9))))
            .unwrap();
        let grid = grid.unwrap();

        // Read back the digits actually drawn at a cell and compare with the mapped date.
        let buffer = terminal.backend().buffer();
        for (week, col) in [(0, 0), (1, 5), (5, 6)] {
            let x = grid.x + col * CELL_WIDTH;
            let y = grid.y + week;
            let drawn: String = (x..x + 2).map(|cx| buffer[(cx, y)].symbol()).collect();
            let date = grid.date_at(&cal, x + 1, y).unwrap();
            assert_eq!(drawn.trim(), date.day().to_string(), "cell {week},{col}");
        }
        // Oct 9, 2026 (a Friday) is in week 1, column 5 with Sunday first.
        assert_eq!(
            grid.date_at(&cal, grid.x + 15, grid.y + 1),
            Some(d(2026, 10, 9))
        );
        // Outside the grid: nothing.
        assert_eq!(grid.date_at(&cal, grid.x.saturating_sub(1), grid.y), None);
        assert_eq!(
            grid.date_at(&cal, grid.x, grid.y.saturating_sub(1)),
            None,
            "header"
        );
        assert_eq!(grid.date_at(&cal, grid.x + 7 * CELL_WIDTH, grid.y), None);
        assert_eq!(grid.date_at(&cal, grid.x, grid.y + 6), None, "hint line");
    }

    #[test]
    fn weekdays_and_keys_are_colored_and_past_days_stay_quiet() {
        use crate::ui::test_support::text_color;
        use zerohour_core::theme::THEMES;

        // Fri Oct 9 2026, with weeks starting on either day.
        for week_start in [WeekStart::Sunday, WeekStart::Monday] {
            let cal = Calendar::new(Some(d(2026, 10, 9)), d(2026, 10, 9), week_start);
            for theme in THEMES {
                let shown = |text: &str| {
                    text_color(80, 24, text, |frame| {
                        draw(frame, &cal, theme, d(2026, 10, 9));
                    })
                };
                assert_eq!(shown("Tu We Th Fr Sa"), color(theme.task), "{}", theme.name);
                for key in ["PgUp/Dn", "⏎"] {
                    assert_eq!(shown(key), color(theme.accent), "{}: {key}", theme.name);
                }
                for quiet in ["month", "today", " 5  6  7"] {
                    assert_eq!(shown(quiet), color(theme.muted), "{}: {quiet}", theme.name);
                }
            }
        }
    }

    #[test]
    fn draws_at_any_size() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use zerohour_core::theme::THEMES;

        let cal = Calendar::new(Some(d(2026, 10, 9)), d(2026, 10, 9), WeekStart::Sunday);
        for (width, height) in [(80, 24), (40, 14), (6, 3)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    draw(frame, &cal, &THEMES[0], d(2026, 10, 9));
                })
                .unwrap();
            let screen: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            if width == 80 {
                assert!(screen.contains("October 2026"));
                assert!(screen.contains("Su Mo Tu We Th Fr Sa"));
            }
        }
    }
}

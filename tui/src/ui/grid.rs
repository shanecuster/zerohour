//! The column grid the Tasks and Events boxes share on wide terminals.
//!
//! ```text
//! ☐ ▲ Renew car insurance     Agency on 2nd Street  due in 4d     Compare at least three q…
//! ◷   Book club night ↻ mont… Back room of the caf… 8 days        Bring the novel
//!     Title                   Location              Time          Notes
//! ```
//!
//! `list.rs` turns every task and event into a [`GridItem`]: its texts, already in their
//! colors. [`Grid::new`] measures the items of *both* lists and picks one set of column widths,
//! and [`Grid::row`] draws an item with them. Because both boxes use the same `Grid`, a column
//! starts at the same place in each: event times line up under task times.
//!
//! From [`GRID_DATE_WIDTH`] columns there's also a date column, between the location and the time.
//!
//! All items are measured, not just the rows on screen, so nothing moves while you scroll.
//!
//! The location and the note have a color of their own, so a row doesn't read as one long grey
//! line: the Tasks color (`task`), a blue or teal, for the location, and `ok`, a green, for the
//! note. (`accent` is only green in some themes, and in others hard to read as text.) An event's
//! repeat label has the Events color. The date stays muted, which keeps the rows calm.
//!
//! The blank gap between the columns grows with the terminal (see [`preferred_gap`]).
//!
//! **When there isn't room for everything**, the gap goes back to its minimum first (see
//! [`fitting_gap`]). After that (see [`share`]) the notes always keep a useful minimum, the
//! location column gives way first, and the titles last.

use ratatui::layout::Constraint;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Row};
use unicode_width::UnicodeWidthStr;
use zerohour_core::theme::Theme;

use super::list::DATE_WIDTH;
use super::{color, truncate};

/// From this terminal width up the lists can use the grid. Below it, they keep the row layout
/// with the location behind the title.
pub const GRID_WIDTH: u16 = 100;

/// From this terminal width up the grid also shows each item's date ("Fri Dec 25"). At this
/// width it fits even beside a full title, location and time column, with the notes still over
/// their minimum.
pub const GRID_DATE_WIDTH: u16 = 140;

/// The widest the location column gets; a longer location ends in "…".
const MAX_LOCATION: usize = 30;
/// How far the location column can shrink when space is short.
const MIN_LOCATION: usize = 8;
/// The title column's limit when space is short. With enough room it's ignored, so titles
/// aren't cut on a wide terminal.
const TITLE_CAP: usize = 40;
/// Titles may grow past [`TITLE_CAP`] as long as the notes keep this many columns.
const ROOMY_NOTES: usize = 30;
/// The notes never get fewer columns than this: the other columns shrink instead.
const MIN_NOTES: usize = 15;
/// The narrowest time column, so it doesn't change width for every short text.
const MIN_TIME: usize = 13;
/// The fewest blank columns between two text columns. Two, because a full column with only one
/// blank after it would read as one text with the next.
const MIN_GAP: usize = 2;

/// One task or event, ready to be measured and drawn.
///
/// `Span<'static>` is a styled text that owns its string (or uses a constant one), so an item
/// doesn't borrow anything from the app.
pub struct GridItem {
    /// The task or event icon.
    pub marker: Span<'static>,
    /// The one-cell icon after it: a task's priority, or an event's bell (empty without one).
    pub mark: Span<'static>,
    /// The title, in its color (red when overdue).
    pub title: Span<'static>,
    /// An event's repeat label, shown in the Events color after the title ("↻ yearly"); empty
    /// if there is none. Tasks have the repeat icon in their title already.
    pub repeat: String,
    /// The location, or an empty text.
    pub location: String,
    /// The due date or the event's date, drawn only when the grid has a date column.
    pub date: String,
    /// The due text or the countdown.
    pub time: Span<'static>,
    /// The note's preview, if the item has a note.
    pub note: Option<String>,
}

impl GridItem {
    /// How many columns the title needs, including the repeat label and the blank before it.
    fn title_width(&self) -> usize {
        let repeat = match self.repeat.width() {
            0 => 0,
            width => width + 1,
        };
        self.title.width() + repeat
    }
}

/// The column widths both lists are drawn with, not counting the gaps between columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grid {
    /// The task or event icon: 1, or 3 in ASCII mode.
    marker: usize,
    /// The priority icon or bell.
    mark: usize,
    /// The title with its repeat label.
    title: usize,
    /// The location; 0 when no item has one, and then the column is left out.
    location: usize,
    /// The date; 0 on terminals too narrow for that column.
    date: usize,
    /// The due text or countdown.
    time: usize,
    /// The notes: everything that's left, up to the edge of the box.
    notes: usize,
    /// The blank columns after the title, the location, the date and the time.
    gap: usize,
}

impl Grid {
    /// Picks the column widths for rows of `width` columns, from the items of both lists.
    ///
    /// `terminal_width` is the whole terminal's width. It decides whether there's a date column
    /// and how wide the gaps would like to be.
    pub fn new(width: usize, terminal_width: u16, tasks: &[GridItem], events: &[GridItem]) -> Grid {
        // A closure that gives the largest value of some measurement over all items. `fn(..)`
        // is the type of a plain function, so the measurement can be passed in like a value.
        let widest = |measure: fn(&GridItem) -> usize| {
            // `chain` walks the events after the tasks, as if they were one list.
            tasks.iter().chain(events).map(measure).max().unwrap_or(0)
        };
        let marker = widest(|item| item.marker.width());
        // Always at least one cell, so the event titles don't shift when the last task (and its
        // priority icon) is gone.
        let mark = widest(|item| item.mark.width()).max(1);
        let time = widest(|item| item.time.width()).max(MIN_TIME);
        let longest_location = widest(|item| item.location.width());
        let has_notes = widest(|item| usize::from(item.note.is_some())) > 0;

        // The date column has a fixed width, and is only there on a wide enough terminal.
        let date = if terminal_width >= GRID_DATE_WIDTH {
            usize::from(DATE_WIDTH)
        } else {
            0
        };
        let longest_title = widest(GridItem::title_width);

        // The gap comes after the title and the time, and after the location and the date if
        // those columns are there. (`usize::from` turns `true` into 1 and `false` into 0.)
        let gap_count = 2 + usize::from(longest_location > 0) + usize::from(date > 0);
        // What the title, location and notes can divide with a given gap: the row without the
        // other columns, the single blanks after the two icons, and the gaps.
        let space =
            |gap: usize| width.saturating_sub(marker + mark + date + time + 2 + gap_count * gap);
        let gap = fitting_gap(
            preferred_gap(terminal_width),
            space,
            longest_title,
            longest_location,
            has_notes,
        );
        let (title, location, notes) =
            share(space(gap), longest_title, longest_location, has_notes);
        Grid {
            marker,
            mark,
            title,
            location,
            date,
            time,
            notes,
            gap,
        }
    }

    /// The table's column widths, in the order [`Grid::row`] makes the cells.
    ///
    /// The table itself puts one blank between columns. The text columns are wider than their
    /// text can be by the rest of the gap.
    pub fn constraints(&self) -> Vec<Constraint> {
        // The widths fit in a terminal's width (a `u16`), so the fallback is never used.
        let length = |width: usize| Constraint::Length(u16::try_from(width).unwrap_or(u16::MAX));
        // The part of the gap that belongs to the column before it. The gap is at least
        // `MIN_GAP`, so this can't go below zero.
        let padding = self.gap - 1;
        let mut out = vec![
            length(self.marker),
            length(self.mark),
            length(self.title + padding),
        ];
        if self.location > 0 {
            out.push(length(self.location + padding));
        }
        if self.date > 0 {
            out.push(length(self.date + padding));
        }
        out.push(length(self.time + padding));
        // The notes take whatever is left.
        out.push(Constraint::Fill(1));
        out
    }

    /// One table row for `item`. Texts that don't fit their column end in "…".
    pub fn row(&self, item: GridItem, theme: &Theme) -> Row<'static> {
        let muted = Style::new().fg(color(theme.muted));

        // The title, then the repeat label in the room the title leaves. The label is cut
        // before the title is.
        let room = self.title.saturating_sub(item.title.width());
        let mut title = vec![Span::styled(
            truncate(&item.title.content, self.title),
            item.title.style,
        )];
        if !item.repeat.is_empty() {
            title.push(Span::styled(
                truncate(&format!(" {}", item.repeat), room),
                Style::new().fg(color(theme.event)),
            ));
        }

        let mut cells = vec![
            Cell::from(item.marker),
            Cell::from(item.mark),
            Cell::from(Line::from(title)),
        ];
        if self.location > 0 {
            let location = truncate(&item.location, self.location);
            // The same color in both boxes: it says "this is a place", not "this is a task".
            let place = Style::new().fg(color(theme.task));
            cells.push(Cell::from(Span::styled(location, place)));
        }
        if self.date > 0 {
            cells.push(Cell::from(Span::styled(item.date, muted)));
        }
        cells.push(Cell::from(item.time));
        // An item without a note gets an empty cell.
        let note = truncate(&item.note.unwrap_or_default(), self.notes);
        cells.push(Cell::from(Span::styled(
            note,
            Style::new().fg(color(theme.ok)),
        )));
        Row::new(cells)
    }
}

/// The gap between columns a terminal of this width would like: more air on a wider one.
fn preferred_gap(terminal_width: u16) -> usize {
    // Range patterns: `..140` is everything below 140, `140..180` is 140 up to and including
    // 179, and `_` is the rest.
    match terminal_width {
        ..140 => MIN_GAP,
        140..180 => 3,
        _ => 4,
    }
}

/// The widest gap, from `preferred` down to [`MIN_GAP`], that costs no text: every title is
/// whole, the location column is as wide as it wants to be, and the notes keep their minimum.
/// If even the smallest gap can't do that, it's the smallest, and [`share`] shrinks the columns.
///
/// `space` gives what the title, location and notes can divide with a certain gap. It's a
/// closure, passed in so the search can try several gaps; `impl Fn(usize) -> usize` accepts any
/// function or closure of that shape. The other values are the ones [`share`] takes.
fn fitting_gap(
    preferred: usize,
    space: impl Fn(usize) -> usize,
    longest_title: usize,
    longest_location: usize,
    has_notes: bool,
) -> usize {
    let costs_nothing = |gap: usize| {
        let (title, location, notes) =
            share(space(gap), longest_title, longest_location, has_notes);
        title == longest_title
            && location == longest_location.min(MAX_LOCATION)
            && (!has_notes || notes >= MIN_NOTES)
    };
    // `..=` includes the last number, and `rev` tries the widest gap first. `find` stops at
    // the first one that passes; it lends out each number, and `|&gap|` copies it.
    (MIN_GAP..=preferred)
        .rev()
        .find(|&gap| costs_nothing(gap))
        .unwrap_or(MIN_GAP)
}

/// Divides `space` columns over the title, location and notes, in that order.
///
/// `longest_title` and `longest_location` are what those columns would like. With
/// `has_notes` false no item has a note, and nothing is kept free for them.
///
/// 1. The location gets its longest text, up to [`MAX_LOCATION`].
/// 2. The title gets its longest text if that leaves the notes [`ROOMY_NOTES`]; otherwise it's
///    limited to what does, but not to less than [`TITLE_CAP`].
/// 3. If the notes now have less than [`MIN_NOTES`], the location shrinks to at least
///    [`MIN_LOCATION`], and after that the title shrinks.
/// 4. The notes get the rest.
fn share(
    space: usize,
    longest_title: usize,
    longest_location: usize,
    has_notes: bool,
) -> (usize, usize, usize) {
    let (roomy, least) = if has_notes {
        (ROOMY_NOTES, MIN_NOTES)
    } else {
        (0, 0)
    };
    let mut location = longest_location.min(MAX_LOCATION);
    let title_limit = space.saturating_sub(location + roomy).max(TITLE_CAP);
    let mut title = longest_title.min(title_limit);

    // How many columns too many that is, and how many of those the location can give up. (A
    // location column that's already under the minimum gives nothing.)
    let missing = (title + location + least).saturating_sub(space);
    let from_location = missing.min(location.saturating_sub(MIN_LOCATION));
    location -= from_location;
    title = title.saturating_sub(missing - from_location);
    (title, location, space.saturating_sub(title + location))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_room_every_column_gets_its_longest_text() {
        assert_eq!(share(150, 25, 20, true), (25, 20, 105));
        // The location never gets more than its maximum.
        assert_eq!(share(150, 25, 80, true), (25, 30, 95));
    }

    #[test]
    fn a_long_title_is_whole_while_the_notes_keep_thirty() {
        // 70 + 20 + 30 = 120: exactly enough. One less, and the title is cut by one.
        assert_eq!(share(120, 70, 20, true), (70, 20, 30));
        assert_eq!(share(119, 70, 20, true), (69, 20, 30));
        // From there down to 90 the title gives way until it reaches its cap...
        assert_eq!(share(90, 70, 20, true), (40, 20, 30));
        // ...and below that the notes do.
        assert_eq!(share(80, 70, 20, true), (40, 20, 20));
    }

    #[test]
    fn short_of_space_the_location_shrinks_first_and_then_the_title() {
        assert_eq!(share(75, 40, 20, true), (40, 20, 15));
        assert_eq!(share(70, 40, 20, true), (40, 15, 15));
        assert_eq!(share(63, 40, 20, true), (40, 8, 15));
        assert_eq!(share(60, 40, 20, true), (37, 8, 15));
        // A short location column has nothing to give.
        assert_eq!(share(55, 40, 5, true), (35, 5, 15));
    }

    #[test]
    fn without_notes_the_titles_can_use_their_space() {
        assert_eq!(share(80, 60, 20, false), (60, 20, 0));
        assert_eq!(share(80, 30, 20, false), (30, 20, 30));
    }

    #[test]
    fn the_columns_always_fill_the_space_exactly_and_never_jump() {
        for title in [0, 10, 40, 90] {
            for location in [0, 5, 30, 200] {
                let mut before = 0;
                for space in 0..250 {
                    let (t, l, n) = share(space, title, location, true);
                    // With hardly any space the location's minimum may not fit; `GRID_WIDTH`
                    // keeps real terminals far away from that.
                    if space >= MIN_LOCATION + MIN_NOTES {
                        assert_eq!(t + l + n, space, "{title} {location} {space}");
                        assert!(n >= MIN_NOTES);
                    }
                    // A wider window never makes the title narrower.
                    assert!(t >= before, "{title} {location} {space}");
                    before = t;
                }
            }
        }
    }

    #[test]
    fn the_date_fits_from_its_minimum_width_even_with_everything_full() {
        // The worst case: 3-cell ASCII icons, a title and location over their limits, and the
        // longest due text.
        let item = GridItem {
            marker: Span::raw("[ ]"),
            mark: Span::raw("^"),
            title: Span::raw("t".repeat(90)),
            repeat: String::new(),
            location: "l".repeat(200),
            date: "Oct 07 2027".into(),
            time: Span::raw("today 12:00 PM · in 11h"),
            note: Some("n".repeat(200)),
        };
        // Two borders and the row's own borders and padding take 6 columns.
        let grid = Grid::new(
            usize::from(GRID_DATE_WIDTH) - 6,
            GRID_DATE_WIDTH,
            &[item],
            &[],
        );
        assert_eq!((grid.title, grid.location), (TITLE_CAP, MAX_LOCATION));
        assert_eq!((grid.date, grid.time), (11, 23));
        assert!(grid.notes >= MIN_NOTES, "{grid:?}");
        // The 90-column title is cut, so the gap has already given way.
        assert_eq!(grid.gap, MIN_GAP);
    }

    #[test]
    fn the_preferred_gap_grows_at_140_and_180_columns() {
        for (width, gap) in [(100, 2), (139, 2), (140, 3), (179, 3), (180, 4), (200, 4)] {
            assert_eq!(preferred_gap(width), gap, "at {width}");
        }
    }

    #[test]
    fn the_gap_shrinks_before_the_notes_go_under_their_minimum() {
        // Four gaps in 100 columns: 84 to divide with a gap of 4, 88 with 3 and 92 with 2.
        let space = |gap: usize| 100 - 4 * gap;
        // The title and location want `title` + 30, and the notes at least 15.
        let gap = |title: usize| fitting_gap(4, space, title, 30, true);
        assert_eq!(gap(39), 4); // 39 + 30 + 15 = 84
        assert_eq!(gap(40), 3); // 85: too much for a gap of 4
    }

    #[test]
    fn the_gap_shrinks_before_a_title_or_location_is_cut() {
        // A title over the cap is whole only while the notes keep 30 columns: 60 + 10 + 30.
        let gap = |total: usize| fitting_gap(4, |gap| total - 4 * gap, 60, 10, true);
        assert_eq!(gap(116), 4);
        assert_eq!(gap(115), 3);
        assert_eq!(gap(112), 3);
        assert_eq!(gap(111), 2);
        // Under 108 the title is cut at any gap, so the gap stays at its minimum.
        assert_eq!(gap(107), 2);

        // The location, with no notes that could give way: 30 + 30.
        let gap = |total: usize| fitting_gap(4, |gap| total - 4 * gap, 30, 30, false);
        assert_eq!(gap(76), 4);
        assert_eq!(gap(75), 3);
        assert_eq!(gap(71), 2);
        // A location over its own maximum is always cut, which doesn't cost the gap anything.
        assert_eq!(fitting_gap(4, |_| 200, 30, 90, true), 4);
        // The gap never grows past what the terminal's width asks for.
        assert_eq!(fitting_gap(2, |_| 200, 30, 30, true), 2);
    }
}

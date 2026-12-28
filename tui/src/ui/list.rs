//! The main screen: Tasks on top, Events underneath, a key-hint footer at the bottom.
//!
//! ```text
//! ╭─ zerohour ──────────────────────────────── Thu Oct 08 2026 ─╮
//! │╭  Tasks (2) ────────────────────────────────────────────────╮│
//! ││ ☐ ▲ Renew car registration          due in 3d     High    ││
//! │╰────────────────────────────────────────────────────────────╯│
//! │╭  Events (2) ───────────────────────────────────────────────╮│
//! ││ ◷ Christmas                         78 days    ↻ yearly    ││
//! │╰────────────────────────────────────────────────────────────╯│
//! │ a add  space done  e edit  d delete  Tab stats  ? help       │
//! ╰──────────────────────────────────────────────────────────────╯
//! ```
//!
//! Tasks and events each get their own color (theme `task` / `event` slots) AND their own
//! marker icon, so color is never the only way to tell them apart.
//!
//! **Banner**: on tall screens (30+ rows, not narrow), a big "zerohour" title and a
//! next-event tagline sit above the Tasks box (see `banner.rs`); the boxes share what's left.
//! `b` switches it off and on (saved in settings).
//!
//! **Layout** (`v` toggles, saved in settings): *split* gives Tasks and Events equal halves of
//! the height (the default); *fit* sizes the Events box to its rows and gives Tasks the rest.
//!
//! **Notes** (`N` cycles, `V` opens a popup to pick; saved in settings): *off* shows the
//! selected item's note on one line above the key hints; *inline* shows a preview in each task
//! row instead, between the title and the date, when there's room beside the titles; *detail*
//! puts a panel with the selected item's whole note, date and repeat under the boxes (see
//! `notes.rs`) on terminals 20+ rows tall.
//!
//! **Location**: an item that has one shows it muted after its title, in both boxes and every
//! notes view: "Doctor appointment · Elm St office". The title gets its space first; the
//! location gets what's left, and is left out when that's too little to be useful.
//!
//! **Grid**: in the inline and detail views on terminals of [`GRID_WIDTH`]+ columns, both boxes
//! share one set of columns instead (title, location, time, notes; see `grid.rs`), and events
//! show their notes too. From 140 columns there's a date column as well. The priority is only
//! the icon there, and an event's repeat label follows its title.
//!
//! **Narrow mode** (under [`NARROW_WIDTH`] columns): the priority text, repeat label and date
//! columns are dropped, countdowns get shorter ("3d"), and long titles end in `…`.

use chrono::NaiveDate;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Cell, Padding, Paragraph, Row, Table};
use unicode_width::UnicodeWidthStr;
use zerohour_core::icons::{Icon, IconMode, priority_icon};
use zerohour_core::model::{Item, Priority};
use zerohour_core::theme::{Slot, Theme};
use zerohour_core::view::{self, EventRow, Label};

use super::grid::{GRID_WIDTH, Grid, GridItem};
use super::{NARROW_WIDTH, banner, color, notes, screen_block, truncate, width_u16};
use crate::app::{App, LayoutMode, NotesView};

/// From this width up, an extra column shows the actual date ("Fri Dec 25"). The grid has
/// its own, higher limit: [`super::grid::GRID_DATE_WIDTH`].
const DATE_COLUMN_WIDTH: u16 = 90;
/// Width of the date column: "Thu Oct 08" (this year) or "Oct 07 2027" (other years).
pub(super) const DATE_WIDTH: u16 = 11;
/// Ratatui's default gap between table columns.
const COLUMN_SPACING: u16 = 1;
/// The narrowest useful note preview. With less room than this the column is left out: a few
/// letters and a "…" would only be clutter.
const MIN_PREVIEW_WIDTH: usize = 15;
/// What goes between a title and its location.
const LOCATION_SEPARATOR: &str = " · ";
/// The least room a location is shortened into ("Elm St …"). With less, it's only shown if it
/// fits whole ("Gym").
const MIN_LOCATION_WIDTH: usize = 8;
/// The most columns of a location that count when the inline view works out where the note
/// previews start, so one long address can't push every preview off the screen.
const MAX_COUNTED_LOCATION: usize = 24;

/// Draws the main screen into `area`.
pub fn draw(frame: &mut Frame, area: Rect, app: &mut App) {
    let subtitle = if app.demo { " · demo" } else { "" };
    let outer = screen_block(app, subtitle);
    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    let narrow = area.width < NARROW_WIDTH;
    let show_dates = area.width >= DATE_COLUMN_WIDTH;

    // The banner takes its rows first, when it's switched on and the screen has room.
    let banner_height = if app.show_banner && banner::fits(area.width, area.height, app.icon_mode) {
        banner::height(app.icon_mode)
    } else {
        0
    };
    // The notes detail panel, if it's switched on and the boxes keep enough rows. (The 1 is the
    // key-hint line.)
    let show_panel = app.notes_view == NotesView::Detail
        && notes::fits(inner.height.saturating_sub(banner_height + 1));

    // One line for the note of the selected item (if any), one line for the key hints; the two
    // section boxes share what's left according to the layout mode.
    let note_line = app
        .selected_item()
        .and_then(note_line_text)
        // The inline view shows notes in the rows, so this line would only repeat them.
        // So would the panel; but where the panel doesn't fit, the line stands in for it.
        .filter(|_| app.notes_view != NotesView::Inline && !show_panel);
    let notes_height = if show_panel {
        notes::HEIGHT
    } else {
        u16::from(note_line.is_some())
    };
    let sections_height = inner
        .height
        .saturating_sub(banner_height + notes_height + 1);
    let events_height = match app.layout {
        LayoutMode::Split => split_heights(sections_height).1,
        // Fit: the Events box is sized to its rows (+2 for borders), but never more than half
        // the space; Tasks get everything else. (This is the original phase 1 layout.)
        LayoutMode::Fit => {
            let event_rows = app.events.len().max(1) as u16;
            // The panel makes the space to share a lot smaller, so take half of what's left.
            let half = if show_panel {
                sections_height / 2
            } else {
                inner.height / 2
            };
            (event_rows + 2).clamp(3, half.max(3))
        }
    };

    // `Layout::vertical(...).areas(rect)` splits a rectangle into rows. `Fill(1)` takes
    // whatever space is left after the fixed `Length`s.
    let [
        banner_area,
        tasks_area,
        events_area,
        notes_area,
        footer_area,
    ] = Layout::vertical([
        Constraint::Length(banner_height),
        Constraint::Fill(1),
        Constraint::Length(events_height),
        Constraint::Length(notes_height),
        Constraint::Length(1),
    ])
    .areas(inner);

    if banner_height > 0 {
        banner::draw(frame, banner_area, app);
    }
    // On a wide terminal the inline and detail views put both lists in one grid, notes included,
    // so switching between those two moves no column. `unzip` splits the pair into two
    // `Option`s: both `Some` with the grid, both `None` without it.
    let use_grid = app.notes_view != NotesView::Off && area.width >= GRID_WIDTH;
    let (task_grid, event_grid) = use_grid
        .then(|| grid_rows(app, inner.width, area.width))
        .unzip();
    draw_tasks(frame, tasks_area, app, narrow, show_dates, task_grid);
    draw_events(frame, events_area, app, narrow, show_dates, event_grid);
    if show_panel {
        notes::draw(frame, notes_area, app);
    }
    if let Some(text) = note_line {
        let text = truncate(&text, notes_area.width as usize);
        frame.render_widget(
            Paragraph::new(Span::styled(
                text,
                Style::new()
                    .fg(color(app.theme.muted))
                    .add_modifier(Modifier::ITALIC),
            )),
            notes_area,
        );
    }
    draw_footer(frame, footer_area, app.theme, narrow);
}

/// The line above the key hints for the selected item: " notes: …", with the location in front
/// if it has one (" Elm St office · notes: …"), or just the location. `None` if it has
/// neither, so the line takes no space.
fn note_line_text(item: &Item) -> Option<String> {
    let note = item.notes.as_deref().filter(|n| !n.is_empty());
    match (view::location_text(item), note) {
        (Some(location), Some(note)) => {
            Some(format!(" {location}{LOCATION_SEPARATOR}notes: {note}"))
        }
        (Some(location), None) => Some(format!(" {location}")),
        (None, Some(note)) => Some(format!(" notes: {note}")),
        (None, None) => None,
    }
}

/// The title cell of a row, `width` columns wide: the title, then the item's location in the
/// theme's muted color if there's room for it.
///
/// The title is never shortened for the location: it's cut only where it wouldn't have fitted
/// by itself, and then no room is left and the location isn't shown.
fn title_cell(
    title: &str,
    title_style: Style,
    item: &Item,
    width: usize,
    theme: &Theme,
) -> Cell<'static> {
    let mut spans = vec![Span::styled(truncate(title, width), title_style)];
    if let Some(location) = view::location_text(item) {
        // `saturating_sub` stops at 0 instead of going below it (which `usize` can't).
        let room = width.saturating_sub(title.width() + LOCATION_SEPARATOR.width());
        if room >= MIN_LOCATION_WIDTH || location.width() <= room {
            spans.push(Span::styled(
                format!("{LOCATION_SEPARATOR}{}", truncate(&location, room)),
                Style::new().fg(color(theme.muted)),
            ));
        }
    }
    Cell::from(Line::from(spans))
}

/// How many columns a row's title and location want in the inline notes view: the whole title,
/// and up to [`MAX_COUNTED_LOCATION`] columns of the location.
fn wanted_title_width(title: &str, item: &Item) -> usize {
    let location = view::location_text(item).map_or(0, |location| {
        LOCATION_SEPARATOR.width() + location.width().min(MAX_COUNTED_LOCATION)
    });
    title.width() + location
}

/// Split layout: divides `height` lines into (tasks, events) halves. An odd line goes to Tasks.
///
/// Equal halves also give each box its minimum height whenever the screen can fit both: with
/// at least 10 lines, each box gets at least 5 (3 rows plus its borders). On a smaller
/// terminal the two still share equally, so neither disappears.
fn split_heights(height: u16) -> (u16, u16) {
    let events = height / 2;
    (height - events, events)
}

/// The bordered box around one section, titled with its marker, name and item count.
fn section_block<'a>(name: &'a str, count: usize, icon: &'a str, section: Color) -> Block<'a> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(section))
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled(icon, Style::new().fg(section)),
            Span::styled(
                format!(" {name} "),
                Style::new().fg(section).add_modifier(Modifier::BOLD),
            ),
            // Not bold, so the name still stands out from the count.
            Span::styled(format!("({count}) "), Style::new().fg(section)),
        ]))
        // One column of breathing room between the border and the rows.
        .padding(Padding::horizontal(1))
}

/// One list's rows laid out in the shared grid, with the column widths to draw them in.
struct GridRows {
    /// One table row per item.
    rows: Vec<Row<'static>>,
    /// The column widths; the same in both lists.
    constraints: Vec<Constraint>,
}

/// Lays out both lists in one grid, for section boxes `box_width` columns wide, with or without
/// a date column. Returns the tasks' rows and the events' rows.
fn grid_rows(app: &App, box_width: u16, terminal_width: u16) -> (GridRows, GridRows) {
    let tasks: Vec<GridItem> = app.tasks.iter().map(|t| task_grid_item(t, app)).collect();
    let events: Vec<GridItem> = app.events.iter().map(|e| event_grid_item(e, app)).collect();
    let grid = Grid::new(row_width(box_width), terminal_width, &tasks, &events);
    // `into_iter` hands over the items themselves, so `row` can move their texts into cells.
    let lay_out = |items: Vec<GridItem>| GridRows {
        rows: items
            .into_iter()
            .map(|item| grid.row(item, app.theme))
            .collect(),
        constraints: grid.constraints(),
    };
    (lay_out(tasks), lay_out(events))
}

/// A task's texts and colors for the grid.
fn task_grid_item(task: &Item, app: &App) -> GridItem {
    let (theme, mode) = (app.theme, app.icon_mode);
    let title_color = color(theme.slot(view::task_title_slot(task, app.now)));
    let prio_color = priority_color(task.priority, theme);
    // The grid is never used in narrow mode, so the due text is always the full one.
    let due = view::due_label(task, app.now, false, mode, app.time_format);
    GridItem {
        marker: icon_span(Icon::Task, mode, color(theme.task)),
        mark: icon_span(priority_icon(task.priority), mode, prio_color),
        title: Span::styled(view::task_title(task, mode), Style::new().fg(title_color)),
        repeat: String::new(),
        location: view::location_text(task).unwrap_or_default(),
        date: view::date_text(task.date, app.today),
        time: label_span(due, theme),
        note: view::note_preview(task),
    }
}

/// An event's texts and colors for the grid.
fn event_grid_item(row: &EventRow, app: &App) -> GridItem {
    let (theme, mode) = (app.theme, app.icon_mode);
    // The bell or crossed-out bell of an event with daily reminders. Other events leave the
    // cell empty: the tasks have their priority icon there, so the column is always needed.
    let mark = match view::reminder_mark(&row.item, app.today) {
        Some((icon, slot)) => icon_span(icon, mode, color(theme.slot(slot))),
        None => Span::raw(""),
    };
    GridItem {
        marker: icon_span(Icon::Event, mode, color(theme.event)),
        mark,
        title: Span::styled(row.item.title.clone(), Style::new().fg(color(theme.fg))),
        repeat: view::repeat_text(&row.item, mode),
        location: view::location_text(&row.item).unwrap_or_default(),
        date: view::date_text(row.target, app.today),
        time: label_span(view::event_label(row, false), theme),
        note: view::note_preview(&row.item),
    }
}

/// The Tasks section. With `grid` it draws those rows; without, it lays out its own.
fn draw_tasks(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    narrow: bool,
    show_dates: bool,
    grid: Option<GridRows>,
) {
    let theme = app.theme;
    let mode = app.icon_mode;
    let today = app.today;
    let now = app.now;
    let time_format = app.time_format;
    let block = section_block(
        "Tasks",
        app.tasks.len(),
        Icon::Task.get(mode),
        color(theme.task),
    );

    if app.tasks.is_empty() {
        let hint = Paragraph::new(Span::styled(
            " Nothing to do. Press a to add a task.",
            Style::new().fg(color(theme.muted)),
        ))
        .block(block);
        frame.render_widget(hint, area);
        return;
    }

    // Select a row in this table only if the selection is inside the Tasks section.
    let selected = (app.selected < app.tasks.len()).then_some(app.selected);
    app.task_table.select(selected);
    if let Some(GridRows { rows, constraints }) = grid {
        let table = section_table(rows, constraints, block, theme);
        frame.render_stateful_widget(table, area, &mut app.task_table);
        return;
    }

    // Fixed column widths. Icons can be 1 cell (Nerd/Unicode) or 3 (ASCII "[ ]").
    let marker_w = width_u16(Icon::Task.get(mode));
    let prio_w = Priority::ALL
        .iter()
        .map(|&p| width_u16(priority_icon(p).get(mode)))
        .max()
        .unwrap_or(1);
    // The due column is sized from the longest due text actually shown (see
    // `due_column_width`). The texts and their color slots come from core.
    let due_labels: Vec<Label> = app
        .tasks
        .iter()
        .map(|task| view::due_label(task, now, narrow, mode, time_format))
        .collect();
    let longest = due_labels
        .iter()
        .map(|label| width_u16(&label.text))
        .max()
        .unwrap_or(0);
    let due_w = due_column_width(longest, narrow);
    let mut fixed = vec![marker_w, prio_w];
    if show_dates {
        fixed.push(DATE_WIDTH);
    }
    fixed.push(due_w);
    if !narrow {
        fixed.push(6); // "Medium"
    }
    let mut title_w = title_width(area, &fixed);
    // Where the flexible column (it takes the leftover space) goes: the title, after the
    // marker and the priority icon.
    let mut flexible_index = 2;

    // Inline notes: split the title's space into a title column just wide enough for the
    // longest title and its location (so no title is ever cut to make room) and a preview
    // column with the rest.
    // Every row uses the same split, so the previews start in one fixed column.
    let previews: Vec<Option<String>> = app.tasks.iter().map(view::note_preview).collect();
    let mut preview_w = None;
    if app.notes_view == NotesView::Inline && previews.iter().any(Option::is_some) {
        let longest_title = app
            .tasks
            .iter()
            .map(|task| wanted_title_width(&view::task_title(task, mode), task))
            .max()
            .unwrap_or(0);
        preview_w = preview_width(title_w, longest_title);
        if preview_w.is_some() {
            // The title becomes a fixed column, and the preview after it the flexible one.
            // It fits in the terminal's width (a u16), or there would be no preview, so the
            // conversion can't actually fail.
            title_w = longest_title;
            fixed.insert(2, u16::try_from(longest_title).unwrap_or(u16::MAX));
            flexible_index = 3;
        }
    }

    // Build one table row per task. `.iter().map(...).collect()` turns tasks into rows.
    let rows: Vec<Row> = app
        .tasks
        .iter()
        // `.zip` walks two lists side by side, pairing each task with its due label, and
        // then each of those pairs with its note preview.
        .zip(due_labels)
        .zip(previews)
        .map(|((task, due), preview)| {
            let title = view::task_title(task, mode);
            // Overdue titles turn red (core decides: `Danger`, else normal text).
            let title_style = Style::new().fg(color(theme.slot(view::task_title_slot(task, now))));
            let prio_color = priority_color(task.priority, theme);

            let mut cells = vec![
                Cell::from(icon_span(Icon::Task, mode, color(theme.task))),
                Cell::from(icon_span(priority_icon(task.priority), mode, prio_color)),
                title_cell(&title, title_style, task, title_w, theme),
            ];
            if let Some(width) = preview_w {
                // A task without a note gets an empty cell, which keeps the columns lined up.
                // The leading space sets the preview apart from the longest title.
                let text = preview.map(|p| format!(" {}", truncate(&p, width)));
                cells.push(Cell::from(muted_span(text.unwrap_or_default(), theme)));
            }
            if show_dates {
                cells.push(date_cell(task.date, today, theme));
            }
            cells.push(Cell::from(label_span(due, theme)));
            if !narrow {
                cells.push(Cell::from(Span::styled(
                    task.priority.label(),
                    Style::new().fg(prio_color),
                )));
            }
            Row::new(cells)
        })
        .collect();

    let table = section_table(rows, constraints(&fixed, flexible_index), block, theme);
    frame.render_stateful_widget(table, area, &mut app.task_table);
}

/// The Events section. With `grid` it draws those rows; without, it lays out its own.
fn draw_events(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    narrow: bool,
    show_dates: bool,
    grid: Option<GridRows>,
) {
    let theme = app.theme;
    let mode = app.icon_mode;
    let block = section_block(
        "Events",
        app.events.len(),
        Icon::Event.get(mode),
        color(theme.event),
    );

    if app.events.is_empty() {
        let hint = Paragraph::new(Span::styled(
            " No countdowns yet. Press a, then Tab to pick Event.",
            Style::new().fg(color(theme.muted)),
        ))
        .block(block);
        frame.render_widget(hint, area);
        return;
    }

    let selected = app.selected.checked_sub(app.tasks.len());
    app.event_table.select(selected);
    if let Some(GridRows { rows, constraints }) = grid {
        let table = section_table(rows, constraints, block, theme);
        frame.render_stateful_widget(table, area, &mut app.event_table);
        return;
    }

    let marker_w = width_u16(Icon::Event.get(mode));
    let mut fixed = vec![marker_w];
    // The daily-reminder mark (bell / bell-slash) gets its own one-cell column, but only
    // when some event has an end date (and so daily reminders), so a list without them
    // looks exactly as before. `view::reminder_mark` decides the icon and color for both apps.
    let marks: Vec<_> = app
        .events
        .iter()
        .map(|row| view::reminder_mark(&row.item, app.today))
        .collect();
    let show_marks = marks.iter().any(Option::is_some);
    if show_marks {
        fixed.push(
            width_u16(Icon::DailyReminder.get(mode))
                .max(width_u16(Icon::RemindersStopped.get(mode))),
        );
    }
    // The title column goes right after the marker (and the mark, if shown).
    let title_index = fixed.len();
    if show_dates {
        fixed.push(DATE_WIDTH);
    }
    fixed.push(if narrow { 5 } else { 13 });
    if !narrow {
        fixed.push(17); // "↻ every 12 weeks"
    }
    let title_w = title_width(area, &fixed);

    let rows: Vec<Row> = app
        .events
        .iter()
        // `zip` walks two lists side by side: each row with its mark.
        .zip(&marks)
        .map(|(row, mark): (&EventRow, &Option<(Icon, Slot)>)| {
            // "20 days", or "19 days left" / "last day!" while the event's range runs.
            let countdown = view::event_label(row, narrow);
            let mut cells = vec![Cell::from(icon_span(Icon::Event, mode, color(theme.event)))];
            if show_marks {
                // An empty cell for events without daily reminders keeps the columns aligned.
                cells.push(match mark {
                    Some((icon, slot)) => {
                        Cell::from(icon_span(*icon, mode, color(theme.slot(*slot))))
                    }
                    None => Cell::from(""),
                });
            }
            cells.push(title_cell(
                &row.item.title,
                Style::new().fg(color(theme.fg)),
                &row.item,
                title_w,
                theme,
            ));
            if show_dates {
                cells.push(date_cell(row.target, app.today, theme));
            }
            cells.push(Cell::from(label_span(countdown, theme)));
            if !narrow {
                let repeat = view::repeat_text(&row.item, mode);
                let events_color = Style::new().fg(color(theme.event));
                cells.push(Cell::from(Span::styled(repeat, events_color)));
            }
            Row::new(cells)
        })
        .collect();

    let table = section_table(rows, constraints(&fixed, title_index), block, theme);
    frame.render_stateful_widget(table, area, &mut app.event_table);
}

/// How wide the inline note preview's text can be, or `None` if there's too little room.
///
/// `available` is the title column's full width and `longest_title` what the titles need of
/// it. Between the two texts are the table's column gap and one extra blank.
fn preview_width(available: usize, longest_title: usize) -> Option<usize> {
    // `checked_sub` gives `None` instead of a negative number (which `usize` can't hold), and
    // `?` then returns that `None`: the titles alone already fill the column.
    let room = available.checked_sub(longest_title + usize::from(COLUMN_SPACING) + 1)?;
    (room >= MIN_PREVIEW_WIDTH).then_some(room)
}

/// The table both sections are drawn with, so their spacing and selection look the same.
///
/// `'a` is a lifetime: the table holds the block, which borrows its title, so the table can't
/// outlive that text.
fn section_table<'a>(
    rows: Vec<Row<'a>>,
    constraints: Vec<Constraint>,
    block: Block<'a>,
    theme: &Theme,
) -> Table<'a> {
    Table::new(rows, constraints)
        .block(block)
        .column_spacing(COLUMN_SPACING)
        .row_highlight_style(selection_style(theme))
}

/// An icon from the icon table, in the given color.
fn icon_span(icon: Icon, mode: IconMode, color: Color) -> Span<'static> {
    Span::styled(icon.get(mode), Style::new().fg(color))
}

/// Secondary text (a date, a note preview) in the theme's muted color.
fn muted_span(text: String, theme: &Theme) -> Span<'static> {
    Span::styled(text, Style::new().fg(color(theme.muted)))
}

/// A core [`Label`] (the due text or the countdown) in its color and weight.
fn label_span(label: Label, theme: &Theme) -> Span<'static> {
    let style = label_style(&label, theme);
    Span::styled(label.text, style)
}

/// Column constraints: the fixed widths, with one flexible column (the title, or the inline
/// note preview) inserted at `flexible_index` that takes the remaining space.
fn constraints(fixed: &[u16], flexible_index: usize) -> Vec<Constraint> {
    let mut out: Vec<Constraint> = fixed.iter().map(|&w| Constraint::Length(w)).collect();
    out.insert(flexible_index, Constraint::Fill(1));
    out
}

/// Width of the Tasks section's due column, given the widest due text being shown.
///
/// - **Wide mode:** the widest text plus one blank column, and never less than the original
///   13. The extra blank keeps a long timed label ("today 12:00 PM · in 11h") from running
///   straight into the priority after it ("Medium"), which made that row look shifted.
///   A list without due times stays exactly as before: its texts are at most 12 wide.
/// - **Narrow mode:** unchanged: the widest text, at least 5.
fn due_column_width(longest: u16, narrow: bool) -> u16 {
    if narrow {
        longest.max(5)
    } else {
        (longest + 1).max(13)
    }
}

/// How many columns the title gets: the box's inner width minus the fixed columns and the
/// gaps between all columns. We need the number to know where to put the `…`.
fn title_width(area: Rect, fixed: &[u16]) -> usize {
    let gaps = COLUMN_SPACING * fixed.len() as u16; // fixed columns + title = len + 1 columns
    row_width(area.width).saturating_sub(usize::from(fixed.iter().sum::<u16>() + gaps))
}

/// The columns a row has in a section box `box_width` wide: minus the left and right borders
/// and padding.
fn row_width(box_width: u16) -> usize {
    usize::from(box_width.saturating_sub(4))
}

/// The background/bold style of the selected row.
fn selection_style(theme: &Theme) -> Style {
    Style::new()
        .bg(color(theme.selection))
        .add_modifier(Modifier::BOLD)
}

/// Color for a priority (core decides the slot: High = danger, Medium = warn, Low = info, the
/// theme's blue).
fn priority_color(priority: Priority, theme: &Theme) -> Color {
    color(theme.slot(view::priority_slot(priority)))
}

/// A muted date cell (empty if no date). The text comes from core's [`view::date_text`]:
/// the weekday for dates this year, the year instead for other years.
fn date_cell<'a>(date: Option<NaiveDate>, today: NaiveDate, theme: &Theme) -> Cell<'a> {
    Cell::from(muted_span(view::date_text(date, today), theme))
}

/// Turns a core [`Label`]'s slot and weight into a ratatui style in the current theme.
fn label_style(label: &Label, theme: &Theme) -> Style {
    let style = Style::new().fg(color(theme.slot(label.slot)));
    if label.bold {
        style.add_modifier(Modifier::BOLD)
    } else {
        style
    }
}

/// The key-hint line at the bottom: keys in the accent color, words muted.
fn draw_footer(frame: &mut Frame, area: Rect, theme: &Theme, narrow: bool) {
    let keys: &[(&str, &str)] = if narrow {
        &[
            ("a", "add"),
            ("␣", "done"),
            ("e", "edit"),
            ("d", "del"),
            ("?", "help"),
        ]
    } else {
        &[
            ("a", "add"),
            ("space", "done"),
            ("e", "edit"),
            ("d", "delete"),
            ("Tab", "stats"),
            ("t", "theme"),
            ("?", "help"),
            ("q", "quit"),
        ]
    };
    let mut spans = vec![Span::raw(" ")];
    for (key, label) in keys {
        spans.push(Span::styled(
            *key,
            Style::new()
                .fg(color(theme.accent))
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!(" {label}  "),
            Style::new().fg(color(theme.muted)),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The smallest useful section box: 3 rows plus the top and bottom borders.
    const MIN_SECTION_HEIGHT: u16 = 5;

    #[test]
    fn split_gives_equal_halves_with_the_odd_line_to_tasks() {
        assert_eq!(split_heights(20), (10, 10));
        assert_eq!(split_heights(21), (11, 10));
        assert_eq!(split_heights(0), (0, 0));
    }

    #[test]
    fn split_meets_the_minimum_whenever_both_fit() {
        for height in 2 * MIN_SECTION_HEIGHT..200 {
            let (tasks, events) = split_heights(height);
            assert!(tasks >= MIN_SECTION_HEIGHT && events >= MIN_SECTION_HEIGHT);
            assert_eq!(tasks + events, height);
        }
    }

    #[test]
    fn layout_setting_defaults_to_split() {
        assert_eq!(LayoutMode::parse(None), LayoutMode::Split);
        assert_eq!(LayoutMode::parse(Some("garbage")), LayoutMode::Split);
        assert_eq!(LayoutMode::parse(Some("fit")), LayoutMode::Fit);
        for mode in [LayoutMode::Split, LayoutMode::Fit] {
            assert_eq!(LayoutMode::parse(Some(mode.as_str())), mode);
            assert_eq!(mode.toggled().toggled(), mode);
        }
    }
}

#[cfg(test)]
mod column_tests {
    use super::*;
    use chrono::NaiveDateTime;
    use chrono::{NaiveTime, TimeDelta};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use zerohour_core::clock::TimeFormat;
    use zerohour_core::db::{Db, settings_keys};
    use zerohour_core::model::Kind;

    /// "Now" for these tests: Fri Oct 9 2026, 00:30 local, so the labels are predictable.
    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 10, 9)
            .unwrap()
            .and_hms_opt(0, 30, 0)
            .unwrap()
    }

    /// One test task: (title, due in N days, due time as (hour, minute), priority).
    type SampleTask = (&'static str, Option<i64>, Option<(u32, u32)>, Priority);

    /// An app with timed and untimed tasks covering the longest due texts:
    /// "today 12:00 PM · in 11h", "tomorrow 12:00 PM", "in 3d · 12:00 PM", "today 12:15 AM"
    /// (its time has come, but it's not late), "! 1d overdue" (a timed task due yesterday),
    /// plus untimed ones ("due in 3d", "! 2d overdue") and one without a date.
    fn app_with_tasks(format: TimeFormat) -> App {
        let db = Db::open_in_memory().unwrap();
        db.set_setting(settings_keys::ICON_MODE, "unicode").unwrap();
        db.set_setting(settings_keys::TIME_FORMAT, format.as_str())
            .unwrap();
        let today = now().date();
        let tasks: [SampleTask; 8] = [
            ("noon today", Some(0), Some((12, 0)), Priority::Medium),
            ("just past midnight", Some(0), Some((0, 15)), Priority::Low),
            ("noon tomorrow", Some(1), Some((12, 0)), Priority::Low),
            ("late last night", Some(-1), Some((1, 30)), Priority::High),
            ("later this week", Some(3), Some((12, 0)), Priority::Medium),
            ("untimed", Some(3), None, Priority::High),
            ("untimed overdue", Some(-2), None, Priority::Low),
            ("no date", None, None, Priority::Low),
        ];
        for (title, days, time, priority) in tasks {
            let mut item = Item::new(Kind::Task, title, chrono::Utc::now());
            item.date = days.map(|d| today + TimeDelta::days(d));
            item.due_time = time.map(|(h, m)| NaiveTime::from_hms_opt(h, m, 0).unwrap());
            item.priority = priority;
            db.insert_item(&item).unwrap();
        }
        let mut app = App::new(db, false, None).unwrap();
        app.show_banner = false;
        app.now = now();
        app.today = now().date();
        app.refresh().unwrap();
        app
    }

    /// Renders the main screen and returns each task row as a list of cell symbols, so an
    /// index into it is a screen column.
    fn task_rows(app: &mut App, width: u16) -> Vec<Vec<String>> {
        let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw(frame, area, app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        // Row 0 is the screen border, row 1 the Tasks box title; tasks start on row 2.
        (2..2 + app.tasks.len() as u16)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect()
            })
            .collect()
    }

    /// The Events box's rows as plain text, one string per event, at `width` columns.
    fn event_lines(app: &mut App, width: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw(frame, area, app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        // Every event title is unique, so find each event's row by its title.
        let rows: Vec<String> = (0..24)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
            .collect();
        app.events
            .iter()
            .filter_map(|e| rows.iter().find(|r| r.contains(&e.item.title)).cloned())
            .collect()
    }

    /// An app on Fri Oct 9 2026 with two one-off events: Halloween (in 22 days) and Concert
    /// (in 5 days). With `ranged`, the Concert runs from 2 days ago through those 5 days (a
    /// festival), stopped if `stopped`.
    fn app_with_events(ranged: bool, stopped: bool) -> App {
        let db = Db::open_in_memory().unwrap();
        db.set_setting(settings_keys::ICON_MODE, "unicode").unwrap();
        let today = now().date();
        for (title, days) in [("Halloween", 22), ("Concert", 5)] {
            let mut event = Item::new(Kind::Event, title, chrono::Utc::now());
            event.date = Some(today + TimeDelta::days(days));
            if title == "Concert" && ranged {
                event.date = Some(today - TimeDelta::days(2));
                event.end_date = Some(today + TimeDelta::days(days));
                event.reminders_stopped_for = event.date.filter(|_| stopped);
            }
            db.insert_item(&event).unwrap();
        }
        let mut app = App::new(db, false, None).unwrap();
        app.show_banner = false;
        app.today = today;
        app.refresh().unwrap();
        app
    }

    #[test]
    fn running_events_come_first_with_a_bell_and_days_left() {
        // No end dates anywhere: no mark column (the layout is as before).
        let before = event_lines(&mut app_with_events(false, false), 80);
        assert_eq!(before.len(), 2);
        assert!(before.iter().all(|r| !r.contains('♪') && !r.contains('⊘')));
        assert!(before[0].contains("Concert") && before[0].contains("5 days"));

        // The running Concert: first, the bright bell, "5 days left".
        let mut app = app_with_events(true, false);
        let lines = event_lines(&mut app, 80);
        assert!(lines[0].contains("◷ ♪ Concert"), "{}", lines[0]);
        assert!(lines[0].contains("5 days left"), "{}", lines[0]);
        // The other event has an empty mark cell, so the titles still line up.
        assert_eq!(
            column_of_text(&lines[1], "Halloween"),
            column_of_text(&lines[0], "Concert")
        );

        // Stopped: the bell-slash.
        let lines = event_lines(&mut app_with_events(true, true), 80);
        assert!(lines.iter().any(|r| r.contains("◷ ⊘ Concert")), "{lines:?}");
    }

    /// The character column where `text` starts in `line`.
    fn column_of_text(line: &str, text: &str) -> usize {
        line[..line.find(text).unwrap()].chars().count()
    }

    /// The screen column where `text` starts in `row`, if it's there in full.
    fn column_of(row: &[String], text: &str) -> Option<usize> {
        let line: String = row.concat();
        let byte = line.find(text)?;
        // All characters in these rows are 1 column wide, so a character count is a column.
        Some(line[..byte].chars().count())
    }

    #[test]
    fn due_and_priority_columns_line_up_at_every_width_and_format() {
        for format in [TimeFormat::Hour12, TimeFormat::Hour24] {
            let mut app = app_with_tasks(format);
            for width in [60, 80, 120] {
                let rows = task_rows(&mut app, width);
                let mut due_starts = Vec::new();
                let mut priority_starts = Vec::new();
                for (task, row) in app.tasks.iter().zip(&rows) {
                    let label = view::due_label(task, now(), false, IconMode::Unicode, format).text;
                    let priority = column_of(row, task.priority.label()).unwrap();
                    priority_starts.push(priority);
                    if label.is_empty() {
                        continue; // no date, no due text
                    }
                    let due = column_of(row, &label).unwrap_or_else(|| {
                        panic!(
                            "{format:?} at {width}: {label:?} is cut off: {}",
                            row.concat()
                        )
                    });
                    // At least one blank column between the due text and the priority, on
                    // top of the table's own one-column gap.
                    assert!(
                        due + label.chars().count() + 2 <= priority,
                        "{format:?} at {width}: {label:?} runs into the priority: {}",
                        row.concat()
                    );
                    due_starts.push(due);
                }
                let same = |starts: &[usize]| starts.windows(2).all(|w| w[0] == w[1]);
                assert!(
                    same(&due_starts),
                    "{format:?} at {width}: due {due_starts:?}"
                );
                assert!(
                    same(&priority_starts),
                    "{format:?} at {width}: priority {priority_starts:?}"
                );
            }
        }
    }

    #[test]
    fn the_longest_forms_are_the_ones_tested() {
        // Guards the test above: these exact texts must be among the labels it checks.
        let app = app_with_tasks(TimeFormat::Hour12);
        let labels: Vec<String> = app
            .tasks
            .iter()
            .map(|t| view::due_label(t, now(), false, IconMode::Unicode, TimeFormat::Hour12).text)
            .collect();
        for expected in [
            "today 12:00 PM · in 11h",
            "tomorrow 12:00 PM",
            "in 3d · 12:00 PM",
            "today 12:15 AM",
            "! 1d overdue",
            "due in 3d",
            "! 2d overdue",
        ] {
            assert!(
                labels.iter().any(|l| l == expected),
                "{expected:?} in {labels:?}"
            );
        }
    }

    #[test]
    fn untimed_lists_and_narrow_mode_keep_their_old_widths() {
        // Wide mode: untimed texts are at most 12 wide, so the column stays 13 as before.
        for longest in 0..=12 {
            assert_eq!(due_column_width(longest, false), 13);
        }
        assert_eq!(due_column_width(23, false), 24, "longest + one blank");
        // Narrow mode: exactly the old rule.
        for longest in 0..30 {
            assert_eq!(due_column_width(longest, true), longest.max(5));
        }
    }

    #[test]
    fn nth_weekday_labels_fit_the_repeat_column() {
        use chrono::{Month, Weekday};
        use zerohour_core::model::{Ordinal, RepeatRule};
        let db = Db::open_in_memory().unwrap();
        db.set_setting(settings_keys::ICON_MODE, "unicode").unwrap();
        // The longest yearly and monthly labels, plus Thanksgiving. A long title makes the
        // title column take every column it can, so the repeat column gets only its own 17.
        let rules = [
            (Ordinal::Last, Weekday::Mon, Some(Month::May)),
            (Ordinal::Last, Weekday::Mon, None),
            (Ordinal::Fourth, Weekday::Thu, Some(Month::November)),
        ];
        for (nth, weekday, month) in rules {
            let mut item = Item::new(
                Kind::Event,
                "a very long event title ".repeat(6),
                chrono::Utc::now(),
            );
            item.repeat = RepeatRule::NthWeekday {
                nth,
                weekday,
                month,
            };
            item.date = Some(zerohour_core::repeat::scheduled_on_or_after(
                item.repeat,
                now().date(),
            ));
            db.insert_item(&item).unwrap();
        }
        let mut app = App::new(db, false, None).unwrap();
        app.show_banner = false;
        app.now = now();
        app.today = now().date();
        app.refresh().unwrap();
        for width in [60, 80, 120] {
            let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    draw(frame, area, &mut app);
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            let screen: Vec<String> = (0..24)
                .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
                .collect();
            for label in ["↻ last Mon of May", "↻ every last Mon", "↻ 4th Thu of Nov"] {
                assert!(
                    screen.iter().any(|row| row.contains(label)),
                    "at {width}: {label:?} is cut off:\n{}",
                    screen.join("\n")
                );
            }
        }
    }

    #[test]
    fn narrow_mode_rows_still_line_up() {
        let mut app = app_with_tasks(TimeFormat::Hour12);
        let rows = task_rows(&mut app, 50);
        // Narrow mode has no priority text; the due column must still start in one place.
        let starts: Vec<usize> = app
            .tasks
            .iter()
            .zip(&rows)
            .filter_map(|(task, row)| {
                let label =
                    view::due_label(task, now(), true, IconMode::Unicode, TimeFormat::Hour12).text;
                (!label.is_empty()).then(|| column_of(row, &label).unwrap())
            })
            .collect();
        assert!(starts.windows(2).all(|w| w[0] == w[1]), "{starts:?}");
    }
}

/// Tests for the notes views (`N`): what each one draws, and when it gives way.
#[cfg(test)]
mod notes_tests {
    use super::*;
    use crate::ui::test_support::text_color;
    use chrono::TimeDelta;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use zerohour_core::db::{Db, settings_keys};
    use zerohour_core::model::Kind;

    /// The first task's note, long enough to be cut at every width tested.
    const LONG_NOTE: &str = "Ask for the quiet room at the back, bring the signed form and \
                             two copies of the plan, and check whether the small projector is \
                             free that morning or has to be booked separately at the desk";

    /// Thu Oct 8 2026, so dates and countdowns are predictable.
    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 10, 8).unwrap()
    }

    /// An app showing notes the given way, with three tasks (a long note, no note, a short
    /// note) and one event with a note. The first task is selected and the banner is off.
    fn app_with_notes(notes_view: NotesView) -> App {
        let db = Db::open_in_memory().unwrap();
        db.set_setting(settings_keys::ICON_MODE, "unicode").unwrap();
        let items = [
            (Kind::Task, "Plan the meeting", 3, Some(LONG_NOTE)),
            (Kind::Task, "Water the plants", 4, None),
            (Kind::Task, "Pick up the parcel", 5, Some("Locker 12")),
            (Kind::Event, "Lake trip", 20, Some("Pack the boots")),
        ];
        for (kind, title, days, notes) in items {
            let mut item = Item::new(kind, title, chrono::Utc::now());
            item.date = Some(today() + TimeDelta::days(days));
            item.notes = notes.map(str::to_string);
            db.insert_item(&item).unwrap();
        }
        let mut app = App::new(db, false, None).unwrap();
        app.show_banner = false;
        app.notes_view = notes_view;
        app.today = today();
        app.now = today().and_hms_opt(9, 0, 0).unwrap();
        app.refresh().unwrap();
        app
    }

    /// The terminal widths to check the original row layout at in the given view. The inline and
    /// detail views are only checked below 100 columns, where they keep that layout; the off
    /// view keeps it at every width.
    fn row_layout_widths(view: NotesView) -> &'static [u16] {
        match view {
            NotesView::Off => &[50, 60, 80, 99, 120, 200],
            NotesView::Inline | NotesView::Detail => &[50, 60, 80, 99],
        }
    }

    /// Draws the main screen and returns its rows as text.
    fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw(frame, area, app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
            .collect()
    }

    /// The first row containing `text`; fails the test if there is none.
    fn row_with<'a>(rows: &'a [String], text: &str) -> &'a str {
        rows.iter()
            .find(|row| row.contains(text))
            .unwrap_or_else(|| panic!("{text:?} not in:\n{}", rows.join("\n")))
    }

    /// The screen column where `text` starts in `row`.
    fn column(row: &str, text: &str) -> usize {
        // Every character in these rows is one column wide, so counting them is enough.
        row[..row.find(text).unwrap()].chars().count()
    }

    #[test]
    fn preview_needs_room_beside_the_longest_title() {
        // 20 for the title, 2 blanks, and exactly the minimum left.
        assert_eq!(
            preview_width(22 + MIN_PREVIEW_WIDTH, 20),
            Some(MIN_PREVIEW_WIDTH)
        );
        assert_eq!(preview_width(21 + MIN_PREVIEW_WIDTH, 20), None);
        // Titles that fill or overflow the column leave nothing.
        assert_eq!(preview_width(20, 20), None);
        assert_eq!(preview_width(10, 20), None);
    }

    #[test]
    fn off_shows_the_selected_note_on_one_line_above_the_keys() {
        for width in [50, 80, 120, 200] {
            let rows = screen(&mut app_with_notes(NotesView::Off), width, 24);
            assert!(
                rows[21].contains(" notes: Ask for the quiet room"),
                "{width}"
            );
            assert!(rows[22].contains("a add"), "{width}");
            // Only there: the rows and the rest of the screen have no notes.
            let mentions = rows.iter().filter(|r| r.contains("Ask for")).count();
            assert_eq!(mentions, 1, "at {width}");
            assert!(!rows.iter().any(|r| r.contains("Locker 12")), "{width}");
        }
    }

    #[test]
    fn inline_previews_start_in_one_column_between_title_and_date() {
        for width in [80, 99] {
            let rows = screen(&mut app_with_notes(NotesView::Inline), width, 24);
            let long = row_with(&rows, "Plan the meeting");
            let short = row_with(&rows, "Pick up the parcel");
            assert_eq!(column(long, "Ask for"), column(short, "Locker 12"));
            // The long note is cut with "…", before the due text.
            assert!(column(long, "…") < column(long, "due in 3d"), "{long}");
            // The bottom line is gone, so the selected note appears only once.
            assert!(!rows.iter().any(|r| r.contains("notes:")), "at {width}");
        }
    }

    #[test]
    fn inline_leaves_tasks_without_a_note_and_every_other_column_alone() {
        for width in [80, 99] {
            let off = screen(&mut app_with_notes(NotesView::Off), width, 24);
            let inline = screen(&mut app_with_notes(NotesView::Inline), width, 24);
            // The row without a note is the same in both, character for character.
            assert_eq!(
                row_with(&off, "Water the plants"),
                row_with(&inline, "Water the plants")
            );
            // In the other rows, the due column hasn't moved.
            assert_eq!(
                column(row_with(&off, "Plan the"), "due in 3d"),
                column(row_with(&inline, "Plan the"), "due in 3d")
            );
        }
    }

    #[test]
    fn inline_hides_the_preview_rather_than_cut_a_title() {
        // Too narrow: full titles, no preview, and still no bottom line.
        let rows = screen(&mut app_with_notes(NotesView::Inline), 48, 24);
        row_with(&rows, "Pick up the parcel");
        assert!(!rows.iter().any(|r| r.contains("Ask for")));
        assert!(!rows.iter().any(|r| r.contains("notes:")));

        // Wide, but one title needs the space: shown in full, and the preview gives way.
        let mut app = app_with_notes(NotesView::Inline);
        let title = "A long title that needs nearly all of the row";
        app.tasks[1].title = title.to_string();
        let rows = screen(&mut app, 99, 24);
        row_with(&rows, title);
        assert!(!rows.iter().any(|r| r.contains("Locker 12")));
    }

    #[test]
    fn detail_shows_the_whole_note_date_and_repeat() {
        for width in [50, 80, 120, 200] {
            let mut app = app_with_notes(NotesView::Detail);
            app.tasks[0].repeat = zerohour_core::model::RepeatRule::Weekly;
            let rows = screen(&mut app, width, 24);
            // The panel is the 7 rows above the key hints (row 22).
            assert!(rows[15].contains("╭ Plan the meeting ─"), "{}", rows[15]);
            assert!(rows[16].contains("Sun Oct 11 2026 · ↻ weekly"), "{width}");
            // Joining the wrapped lines gives the note back (at 50 columns it needs a fifth
            // line, so the panel ends it with "…").
            let text = crate::ui::test_support::normalize(&rows[17..21].join(" "));
            if width == 50 {
                assert!(text.starts_with("Ask for the quiet") && text.ends_with('…'));
            } else {
                assert_eq!(text, LONG_NOTE);
            }
            assert!(!rows.iter().any(|r| r.contains("notes:")), "at {width}");
        }
    }

    #[test]
    fn detail_follows_the_selection_without_moving_the_lists() {
        let mut app = app_with_notes(NotesView::Detail);
        let first = screen(&mut app, 80, 24);
        // A task without a note, then the event: same boxes above, new text in the panel.
        app.selected = 1;
        let no_note = screen(&mut app, 80, 24);
        app.selected = 3;
        let event = screen(&mut app, 80, 24);
        assert!(no_note[15].contains("Water the plants"));
        assert!(no_note[17].contains("No note"));
        assert!(event[15].contains("Lake trip"));
        assert!(event[16].contains("Wed Oct 28 2026"));
        assert!(event[17].contains("Pack the boots"));
        for rows in [&no_note, &event] {
            assert_eq!(rows[..15], first[..15]);
        }
    }

    #[test]
    fn detail_on_a_short_terminal_looks_like_off() {
        // 20 rows is the first height with the panel; below it, the one-line note is back.
        let rows = screen(&mut app_with_notes(NotesView::Detail), 80, 20);
        assert!(rows[11].contains("╭ Plan the meeting ─"), "{}", rows[11]);
        for height in [10, 19] {
            assert_eq!(
                screen(&mut app_with_notes(NotesView::Detail), 80, height),
                screen(&mut app_with_notes(NotesView::Off), 80, height)
            );
        }
    }

    #[test]
    fn detail_leaves_both_boxes_room_in_either_layout() {
        for layout in [LayoutMode::Split, LayoutMode::Fit] {
            let mut app = app_with_notes(NotesView::Detail);
            app.layout = layout;
            // Many events: in the fit layout they must not squeeze the tasks out.
            app.events = vec![app.events[0].clone(); 12];
            let rows = screen(&mut app, 80, 20);
            for title in ["Plan the", "Water the", "Pick up the", "Lake trip"] {
                row_with(&rows, title);
            }
        }
    }

    #[test]
    fn detail_with_nothing_selected_draws_an_empty_panel() {
        let mut app = app_with_notes(NotesView::Detail);
        app.tasks.clear();
        app.events.clear();
        let rows = screen(&mut app, 80, 24);
        assert!(rows[15].contains("╭──"), "{}", rows[15]);
        assert!(rows[22].contains("a add"));
    }

    #[test]
    fn inline_without_any_notes_looks_like_off() {
        let mut views = [NotesView::Off, NotesView::Inline].map(|view| {
            let mut app = app_with_notes(view);
            for task in &mut app.tasks {
                task.notes = None;
            }
            app
        });
        let [off, inline] = views.each_mut().map(|app| screen(app, 99, 24));
        assert_eq!(off, inline);
    }

    /// Three appointments with the same title at different places, one of them an event.
    fn app_with_locations(notes_view: NotesView) -> App {
        let mut app = app_with_notes(notes_view);
        let places = ["Elm St office", "Oak Ave office, 2nd floor, room 210"];
        for (task, place) in app.tasks.iter_mut().zip(places) {
            task.title = "Doctor appointment".into();
            task.location = Some(place.into());
        }
        app.events[0].item.title = "Doctor appointment".into();
        app.events[0].item.location = Some("Main hospital".into());
        app
    }

    #[test]
    fn the_location_follows_the_title_in_every_notes_view_and_width() {
        for view in [NotesView::Off, NotesView::Inline, NotesView::Detail] {
            // Not at 60: just above narrow mode the wide columns leave the least room for the
            // title, so even the short location here is cut or left out.
            for &width in row_layout_widths(view).iter().filter(|&&w| w != 60) {
                let rows = screen(&mut app_with_locations(view), width, 24);
                let context = format!("{view:?} at {width}:\n{}", rows.join("\n"));
                for place in ["Elm St office", "Oak Ave", "Main hospital"] {
                    let text = format!("Doctor appointment · {place}");
                    assert!(rows.iter().any(|r| r.contains(&text)), "{text:?} {context}");
                }
                // The long one is cut with "…" where it doesn't fit, before the due text.
                let long = row_with(&rows, "· Oak Ave");
                let whole = long.contains("Oak Ave office, 2nd floor, room 210");
                assert!(whole || long.contains('…'), "{context}");
                assert!(
                    long.contains("4d"),
                    "the due text is still there: {context}"
                );
            }
        }
    }

    #[test]
    fn a_location_never_costs_a_title_or_moves_a_column() {
        for view in [NotesView::Off, NotesView::Inline, NotesView::Detail] {
            for &width in row_layout_widths(view) {
                let mut plain = app_with_locations(view);
                for task in &mut plain.tasks {
                    task.location = None;
                }
                let plain = screen(&mut plain, width, 24);
                let with = screen(&mut app_with_locations(view), width, 24);
                // The third task has no location: its title and due text stay where they are.
                let (a, b) = (
                    row_with(&plain, "Pick up the parcel"),
                    row_with(&with, "Pick up the parcel"),
                );
                assert_eq!(column(a, "5d"), column(b, "5d"), "{view:?} at {width}");
            }
        }
        // A title that fills the column is shown whole, without its location.
        let mut app = app_with_locations(NotesView::Off);
        let title = "x".repeat(34); // exactly the title column at 50 columns
        app.tasks[0].title = title.clone();
        let rows = screen(&mut app, 50, 24);
        assert!(row_with(&rows, &title).contains("3d"));
        assert!(!row_with(&rows, &title).contains('·'));
    }

    #[test]
    fn a_location_needs_useful_room_unless_it_fits_whole() {
        let shown = |title_len: usize, location: &str| {
            let mut app = app_with_locations(NotesView::Off);
            app.tasks[0].title = "x".repeat(title_len);
            app.tasks[0].location = Some(location.into());
            // The title column is 34 wide at 50 columns.
            row_with(&screen(&mut app, 50, 24), "xxx").to_string()
        };
        // 34 - 23 - 3 = 8 columns left: shortened into them. One less: left out.
        assert!(shown(23, "Elm St office").contains("· Elm St …"));
        assert!(!shown(24, "Elm St office").contains('·'));
        // A short one still shows when all of it fits.
        assert!(shown(28, "Gym").contains("· Gym"));
        assert!(!shown(29, "Gym").contains('·'));
    }

    #[test]
    fn inline_previews_start_after_the_locations_and_a_long_one_counts_only_partly() {
        let mut app = app_with_locations(NotesView::Inline);
        // Short titles, so the counted 24 columns still leave a preview at 99 columns.
        app.tasks[0].title = "Doctor".into();
        app.tasks[1].title = "Doctor".into();
        app.tasks[1].location = Some("a very long address ".repeat(8));
        let rows = screen(&mut app, 99, 24);
        let long = row_with(&rows, "a very long");
        let noted = row_with(&rows, "Elm St office");
        // 6 for the title, 3 for the separator, 24 counted, then the usual 2 blanks.
        let start = column(noted, "Doctor") + 6 + 3 + 24 + 2;
        assert_eq!(column(noted, "Ask for"), start);
        assert_eq!(column(long, "…"), start - 3, "the location ends its column");
    }

    #[test]
    fn the_line_above_the_keys_names_the_location_first() {
        let mut app = app_with_locations(NotesView::Off);
        // Selected: a task with a location and a note.
        let rows = screen(&mut app, 120, 24);
        assert!(
            rows[21].contains(" Elm St office · notes: Ask for"),
            "{}",
            rows[21]
        );
        // A location without a note: just the location, in full.
        app.selected = 1;
        let rows = screen(&mut app, 120, 24);
        assert!(rows[21].contains(" Oak Ave office, 2nd floor, room 210 "));
        assert!(!rows[21].contains("notes:"));
        // The inline view has no such line.
        app.notes_view = NotesView::Inline;
        let rows = screen(&mut app, 120, 24);
        assert!(!rows[21].contains("Oak Ave"), "{}", rows[21]);
    }

    #[test]
    fn detail_shows_the_location_between_the_date_and_the_note() {
        let mut app = app_with_locations(NotesView::Detail);
        let rows = screen(&mut app, 80, 24);
        assert!(rows[16].contains("Sun Oct 11 2026"));
        assert!(rows[17].contains("Location: Elm St office"), "{}", rows[17]);
        assert!(rows[18].contains("Ask for the quiet room"));
        // The panel keeps its height: the boxes above are where they are without a location.
        app.selected = 2;
        let without = screen(&mut app, 80, 24);
        assert_eq!(rows[..15], without[..15]);
        assert!(without[17].contains("Locker 12"));
    }

    // ---- the shared grid (100+ columns) ----------------------------------------------------

    /// The views that use the grid on a wide terminal.
    const GRID_VIEWS: [NotesView; 2] = [NotesView::Inline, NotesView::Detail];

    /// Terminal widths to check the grid at, including its first one and those on both sides of
    /// each change (the date column, and the gap between columns).
    const GRID_WIDTHS: [u16; 7] = [100, 120, 139, 140, 179, 180, 200];

    /// The blanks expected between the columns at a terminal width, when there's room.
    fn gap_at(width: u16) -> String {
        let blanks = if width < 140 {
            2
        } else if width < 180 {
            3
        } else {
            4
        };
        " ".repeat(blanks)
    }

    #[test]
    fn tasks_and_events_line_up_in_the_grid() {
        use zerohour_core::clock::TimeFormat;
        for view in GRID_VIEWS {
            for (width, format) in GRID_WIDTHS
                .into_iter()
                .flat_map(|w| [(w, TimeFormat::Hour12), (w, TimeFormat::Hour24)])
            {
                let mut app = app_with_locations(view);
                app.time_format = format;
                // The longest due text there is, on a task without a location.
                app.tasks[2].date = Some(today());
                app.tasks[2].due_time = chrono::NaiveTime::from_hms_opt(23, 0, 0);
                let rows = screen(&mut app, width, 24);
                let context = format!("{view:?} {format:?} at {width}:\n{}", rows.join("\n"));
                let task = row_with(&rows, "Elm St");
                let timed = row_with(&rows, "Locker");
                let event = row_with(&rows, "Main ho");
                assert_eq!(column(task, "Doctor"), column(event, "Doctor"), "{context}");
                assert_eq!(
                    column(task, "Elm St"),
                    column(event, "Main ho"),
                    "{context}"
                );
                assert_eq!(
                    column(task, "due in"),
                    column(event, "20 days"),
                    "{context}"
                );
                assert_eq!(column(task, "due in"), column(timed, "today "), "{context}");
                assert_eq!(column(task, "Ask"), column(event, "Pack"), "{context}");
                assert_eq!(column(task, "Ask"), column(timed, "Locker"), "{context}");
                // The timed text is whole, with exactly the gap after it.
                let expected = format!("in 14h{}Locker", gap_at(width));
                assert!(timed.contains(&expected), "{context}");
                // The priority is only an icon here.
                assert!(!task.contains("Medium"), "{context}");
            }
        }
    }

    /// The color `text` is drawn in on the main screen (see [`text_color`]).
    fn color_of(app: &mut App, width: u16, text: &str) -> Color {
        text_color(width, 24, text, |frame| {
            let area = frame.area();
            draw(frame, area, app);
        })
    }

    /// The app of [`app_with_locations`] in every theme, one after the other, with a name to
    /// show when a test fails.
    fn in_every_theme(view: NotesView) -> impl Iterator<Item = (App, String)> {
        zerohour_core::theme::THEMES.iter().map(move |theme| {
            let mut app = app_with_locations(view);
            app.theme = theme;
            (app, format!("{} {view:?}", theme.name))
        })
    }

    #[test]
    fn grid_locations_repeats_and_dates_have_their_own_colors() {
        use zerohour_core::model::RepeatRule;
        for (mut app, context) in GRID_VIEWS.into_iter().flat_map(in_every_theme) {
            app.events[0].item.repeat = RepeatRule::Yearly;
            let (place, muted) = (color(app.theme.task), color(app.theme.muted));
            let events_color = color(app.theme.event);
            for width in GRID_WIDTHS {
                // A task's location and an event's: one color for both.
                for text in ["Elm St", "Main ho"] {
                    assert_eq!(color_of(&mut app, width, text), place, "{context}: {text}");
                }
                assert_eq!(
                    color_of(&mut app, width, "↻ yearly"),
                    events_color,
                    "{context}"
                );
                if width >= 140 {
                    assert_eq!(color_of(&mut app, width, "Wed Oct 28"), muted, "{context}");
                }
            }
        }
    }

    #[test]
    fn counts_have_their_sections_color_in_every_view() {
        for view in [NotesView::Off, NotesView::Inline, NotesView::Detail] {
            for (mut app, context) in in_every_theme(view) {
                let (tasks, events) = (color(app.theme.task), color(app.theme.event));
                for width in [50, 80, 120] {
                    // Three tasks and one event; the names are in the same color.
                    let found = color_of(&mut app, width, "Tasks (3)");
                    assert_eq!(found, tasks, "{context} at {width}");
                    let found = color_of(&mut app, width, "Events (1)");
                    assert_eq!(found, events, "{context} at {width}");
                }
            }
        }
    }

    #[test]
    fn repeat_labels_have_the_events_color_outside_the_grid_too() {
        use zerohour_core::model::RepeatRule;
        for (mut app, context) in in_every_theme(NotesView::Off) {
            app.events[0].item.repeat = RepeatRule::Yearly;
            let found = color_of(&mut app, 120, "↻ yearly");
            assert_eq!(found, color(app.theme.event), "{context}");
        }
    }

    #[test]
    fn the_line_under_the_banner_has_the_events_color() {
        for (mut app, context) in in_every_theme(NotesView::Off) {
            app.show_banner = true;
            // 40 rows: the banner needs a taller screen than the other tests use.
            let found = text_color(100, 40, "20 days to", |frame| {
                let area = frame.area();
                draw(frame, area, &mut app);
            });
            assert_eq!(found, color(app.theme.event), "{context}");
        }
    }

    #[test]
    fn grid_notes_are_green_and_the_panel_keeps_normal_text() {
        for (mut app, context) in GRID_VIEWS.into_iter().flat_map(in_every_theme) {
            let (note, text) = (color(app.theme.ok), color(app.theme.fg));
            for width in GRID_WIDTHS {
                // A task's note and an event's.
                for start in ["Ask for", "Locker", "Pack"] {
                    assert_eq!(color_of(&mut app, width, start), note, "{context}: {start}");
                }
            }
            if app.notes_view == NotesView::Detail {
                // The end of the long note is only in the panel: the column cuts it before that.
                let whole = color_of(&mut app, 120, "separately at the desk");
                assert_eq!(whole, text, "{context}: the panel");
            }
        }
    }

    #[test]
    fn the_panel_has_the_selected_items_color() {
        for (mut app, context) in in_every_theme(NotesView::Detail) {
            let theme = app.theme;
            // The panel drawn by itself, so its corner is the only one on the screen.
            let in_panel = |app: &App, text: &str| {
                text_color(80, notes::HEIGHT, text, |frame| {
                    notes::draw(frame, frame.area(), app);
                })
            };
            // The first item is a task, and the one after the three tasks an event.
            for (selected, expected) in [(0, theme.task), (3, theme.event)] {
                app.selected = selected;
                assert_eq!(in_panel(&app, "╭"), color(expected), "{context}");
                // The label has the color locations have in the lists, for both kinds.
                let label = in_panel(&app, "Location:");
                assert_eq!(label, color(theme.task), "{context}");
            }
            // The date stays quiet.
            assert_eq!(
                in_panel(&app, "Wed Oct 28"),
                color(theme.muted),
                "{context}"
            );
            // Nothing selected: an ordinary frame.
            app.tasks.clear();
            app.events.clear();
            assert_eq!(in_panel(&app, "╭"), color(theme.border), "{context}");
        }
    }

    #[test]
    fn inline_previews_outside_the_grid_stay_muted() {
        for theme in zerohour_core::theme::THEMES {
            // Without locations, which would take the previews' room at this width.
            let mut app = app_with_notes(NotesView::Inline);
            app.theme = theme;
            let found = color_of(&mut app, 99, "Locker 12");
            assert_eq!(found, color(theme.muted), "{}", theme.name);
        }
    }

    #[test]
    fn outside_the_grid_the_location_stays_muted() {
        // The off view at any width, and the other views where they're too narrow for the grid.
        for (view, widths) in [
            (NotesView::Off, &[80, 99, 100, 200][..]),
            (NotesView::Inline, &[80, 99][..]),
            (NotesView::Detail, &[80, 99][..]),
        ] {
            for (mut app, context) in in_every_theme(view) {
                let muted = color(app.theme.muted);
                for &width in widths {
                    let found = color_of(&mut app, width, "· Elm St");
                    assert_eq!(found, muted, "{context} at {width}");
                }
            }
        }
    }

    #[test]
    fn the_grid_starts_at_its_minimum_width_and_never_in_the_off_view() {
        for view in GRID_VIEWS {
            let below = screen(&mut app_with_locations(view), GRID_WIDTH - 1, 24);
            row_with(&below, "Doctor appointment · Elm St office");
            let at = screen(&mut app_with_locations(view), GRID_WIDTH, 24);
            row_with(&at, "Doctor appointment  Elm St");
        }
        for width in GRID_WIDTHS {
            let rows = screen(&mut app_with_locations(NotesView::Off), width, 24);
            let row = row_with(&rows, "Doctor appointment · Elm St office");
            assert!(row.contains("Medium"), "{row}");
        }
    }

    #[test]
    fn grid_notes_run_to_the_edge_of_the_box() {
        for view in GRID_VIEWS {
            for width in GRID_WIDTHS {
                let rows = screen(&mut app_with_notes(view), width, 24);
                // LONG_NOTE fits nowhere, so its "…" is the last thing before the padding.
                let row = row_with(&rows, "Plan the meeting");
                assert!(row.ends_with("… ││"), "{view:?} at {width}: {row}");
            }
        }
    }

    #[test]
    fn grid_titles_are_whole_when_the_notes_have_room() {
        let title = &"t".repeat(70);
        for view in GRID_VIEWS {
            let mut app = app_with_locations(view);
            app.tasks[1].title = title.clone();
            row_with(&screen(&mut app, 200, 24), title);
            // With less room it's cut to the cap, and every other title is still whole.
            let rows = screen(&mut app, 120, 24);
            row_with(&rows, &format!("{}…  ", &title[..39]));
            row_with(&rows, "Pick up the parcel");
        }
    }

    #[test]
    fn a_running_repeating_event_keeps_its_bell_days_and_repeat_label_in_the_grid() {
        use zerohour_core::model::RepeatRule;
        for view in GRID_VIEWS {
            let mut app = app_with_notes(view);
            let mut event = Item::new(Kind::Event, "Winter market", chrono::Utc::now());
            event.date = Some(today() - TimeDelta::days(2));
            event.end_date = Some(today() + TimeDelta::days(5));
            event.repeat = RepeatRule::Yearly;
            let items = [app.events[0].item.clone(), event];
            app.events = view::event_rows(&items, today(), false);
            let rows = screen(&mut app, 120, 24);
            let running = row_with(&rows, "Winter market");
            assert!(running.contains("◷ ♪ Winter market ↻ yearly "), "{running}");
            // Its days line up with the other event's, whose bell cell is empty.
            let other = row_with(&rows, "◷   Lake trip");
            assert_eq!(column(running, "5 days left"), column(other, "20 days"));
        }
    }

    #[test]
    fn the_grid_leaves_out_columns_nobody_uses_and_survives_empty_lists() {
        for view in GRID_VIEWS {
            // No locations: the time follows the longest title directly.
            let rows = screen(&mut app_with_notes(view), 120, 24);
            row_with(&rows, "Pick up the parcel  due in 5d");

            // Either list empty: the usual hint, and the other list still in the grid.
            let mut app = app_with_notes(view);
            app.tasks.clear();
            let rows = screen(&mut app, 120, 24);
            row_with(&rows, "Nothing to do.");
            row_with(&rows, "◷   Lake trip");
            app.events.clear();
            row_with(&screen(&mut app, 120, 24), "No countdowns yet.");
        }
    }

    #[test]
    fn detail_adds_only_the_panel_to_the_inline_grid() {
        let inline = screen(&mut app_with_locations(NotesView::Inline), 120, 24);
        let detail = screen(&mut app_with_locations(NotesView::Detail), 120, 24);
        for text in ["Elm St office", "Pick up the parcel", "Main hospital"] {
            assert_eq!(row_with(&inline, text), row_with(&detail, text));
        }
        // The panel has the whole note of the selected task.
        assert!(detail[17].contains("Location: Elm St office"));
        assert!(detail[18].contains("Ask for the quiet room"));
        assert!(!inline[17].contains("Location:"));

        // Too short for the panel: the one-line note stands in for it, and the grid stays.
        let short = screen(&mut app_with_locations(NotesView::Detail), 120, 19);
        row_with(&short, "Doctor appointment  Elm St office");
        assert!(short[16].contains("notes: Ask for"), "{}", short[16]);
    }

    #[test]
    fn the_grid_shows_dates_from_their_minimum_width() {
        for view in GRID_VIEWS {
            for width in GRID_WIDTHS {
                let rows = screen(&mut app_with_locations(view), width, 24);
                let task = row_with(&rows, "Elm St");
                let event = row_with(&rows, "Main ho");
                let shown = width >= 140;
                // The date column is one wider than these dates, hence the extra blank.
                let gap = gap_at(width);
                let (due, days) = (
                    format!("Sun Oct 11 {gap}due in 3d"),
                    format!("Wed Oct 28 {gap}20 days"),
                );
                assert_eq!(task.contains(&due), shown, "{task}");
                assert_eq!(event.contains(&days), shown, "{event}");
                if shown {
                    assert_eq!(column(task, "Sun Oct"), column(event, "Wed Oct"));
                }
            }
        }
    }

    #[test]
    fn the_gaps_before_location_time_and_notes_follow_the_terminal_width() {
        for view in GRID_VIEWS {
            // At 99 columns there is no grid: the location is still right behind the title.
            let rows = screen(&mut app_with_locations(view), 99, 24);
            row_with(&rows, "Doctor appointment · Elm St office");

            for width in GRID_WIDTHS {
                let gap = gap_at(width);
                let mut app = app_with_locations(view);
                // The first task has the longest title, location and time, so each of its
                // columns is full and only the gap is left between the texts.
                app.tasks[1].location = None;
                app.tasks[0].location = Some("Elm St office, 2nd floor".into());
                app.tasks[0].date = Some(today());
                app.tasks[0].due_time = chrono::NaiveTime::from_hms_opt(23, 0, 0);
                let rows = screen(&mut app, width, 24);
                let row = row_with(&rows, "Elm St");
                // From 140 columns the date is between the location and the time.
                let time = if width < 140 {
                    "today 11:00 PM · in 14h".to_string()
                } else {
                    format!("Thu Oct 08 {gap}today 11:00 PM · in 14h")
                };
                let expected = format!("2nd floor{gap}{time}{gap}Ask for");
                assert!(row.contains(&expected), "{expected:?} at {width}: {row}");
                let expected = format!("Doctor appointment{gap}Elm St");
                assert!(row.contains(&expected), "{expected:?} at {width}: {row}");
            }
        }
    }

    #[test]
    fn a_long_title_takes_the_wide_gap_before_it_is_cut() {
        for view in GRID_VIEWS {
            // Which gap is used at 200 columns for a title of this length, and is it whole?
            let row = |length: usize| {
                let mut app = app_with_locations(view);
                app.tasks[0].title = "t".repeat(length);
                row_with(&screen(&mut app, 200, 24), "ttt").to_string()
            };
            // Of the row's 194 columns, 28 go to the icons, date and time and 30 each to the
            // location and the notes. That leaves 106 for the title and four gaps:
            // 90 with gaps of 4, 94 with 3 and 98 with 2.
            for (length, blanks) in [(90, 4), (91, 3), (94, 3), (95, 2), (98, 2)] {
                let expected = format!("{}{}Elm St", "t".repeat(length), " ".repeat(blanks));
                assert!(row(length).contains(&expected), "{length}: {}", row(length));
            }
            // One more, and the title is cut, with the gap at its minimum.
            let expected = format!("{}…  Elm St", "t".repeat(97));
            assert!(row(99).contains(&expected), "{}", row(99));
        }
    }
}

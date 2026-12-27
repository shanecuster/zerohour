//! The notes detail panel: the selected item's whole note, with its date and repeat, in a box
//! between the lists and the key hints. `N` switches to it (see `NotesView` in `app.rs`).
//!
//! ```text
//! ╭ Book a cabin for the lake trip ──────────────────────────────╮
//! │ Wed Oct 14 2026                                              │
//! │ Two nights, close to the trailhead. Check the cancellation   │
//! │ policy first.                                                │
//! │                                                              │
//! │                                                              │
//! ╰──────────────────────────────────────────────────────────────╯
//! ```
//!
//! The panel is always [`HEIGHT`] rows, whatever is selected, so the lists above don't jump
//! while you move through them. On a terminal too short for it (see [`fits`]) `list.rs` leaves
//! it out and shows the one-line note instead.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Padding, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
use zerohour_core::view;

use super::{color, popup_text_width, truncate, wrap_text};
use crate::app::App;

/// Lines of note text the panel has room for; a longer note ends in "…".
const NOTE_LINES: u16 = 4;
/// The panel's height: the note, one line for the date and repeat, and the two borders.
pub const HEIGHT: u16 = NOTE_LINES + 1 + 2;
/// The rows the Tasks and Events boxes must keep between them for the panel to show: 5 each,
/// i.e. 3 items plus the borders.
const MIN_SECTIONS: u16 = 2 * 5;

/// Is there room for the panel? `rows` is what the two section boxes would share without it.
/// Without the banner that works out to a terminal at least 20 rows tall.
pub fn fits(rows: u16) -> bool {
    rows >= HEIGHT + MIN_SECTIONS
}

/// Draws the panel for the selected item into `area`.
pub fn draw(frame: &mut Frame, area: Rect, app: &App) {
    let theme = app.theme;
    let muted = Style::new().fg(color(theme.muted));
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(color(theme.border)))
        .padding(Padding::horizontal(1));

    // `let ... else`: with both lists empty nothing is selected. Draw the empty box anyway, so
    // the screen doesn't jump when the first item is added.
    let Some(item) = app.selected_item() else {
        frame.render_widget(block, area);
        return;
    };

    // Two borders and a column of padding on each side, the same as a popup.
    let width = popup_text_width(area.width);
    // The item's title sits on the top border, with a blank on each side.
    let block = block.title(Span::styled(
        format!(" {} ", truncate(&item.title, width.saturating_sub(2))),
        Style::new()
            .fg(color(theme.fg))
            .add_modifier(Modifier::BOLD),
    ));

    // First the date and repeat, then the note (or a muted placeholder, so an item without
    // one doesn't look like a drawing mistake).
    let when = view::when_text(item, app.today, app.icon_mode, app.time_format);
    let mut lines = vec![Line::from(Span::styled(truncate(&when, width), muted))];
    match item.notes.as_deref().filter(|n| !n.trim().is_empty()) {
        Some(note) => {
            let text = Style::new().fg(color(theme.fg));
            lines.extend(
                note_lines(note, width, usize::from(NOTE_LINES))
                    .into_iter()
                    .map(|line| Line::from(Span::styled(line, text))),
            );
        }
        None => lines.push(Line::from(Span::styled("No note", muted))),
    }
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// Wraps a note to `width` columns, keeping its own line breaks, in at most `max` lines. If
/// the note is longer than that, the last line ends in "…".
fn note_lines(note: &str, width: usize, max: usize) -> Vec<String> {
    // `flat_map` wraps each line of the note into one or more screen lines and chains the
    // results into a single list.
    let mut lines: Vec<String> = note
        .trim()
        .lines()
        .flat_map(|line| wrap_text(&break_long_words(line, width), width, 0))
        .collect();
    if lines.len() > max {
        lines.truncate(max);
        // `last_mut` lends out the last element so it can be changed in place.
        if let Some(last) = lines.last_mut() {
            // Adding the mark can make the line too long; `truncate` then ends it in "…" too.
            *last = truncate(&format!("{last} …"), width);
        }
    }
    lines
}

/// Splits every word wider than `width` into pieces that fit, with spaces between them, so
/// [`wrap_text`] moves the rest to the next line. On its own it would cut such a word short,
/// and a note is where you'd keep a long web address.
fn break_long_words(line: &str, width: usize) -> String {
    let mut out = String::new();
    for word in line.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        // Words that fit are never broken, only moved to the next line whole.
        let too_wide = word.width() > width;
        let mut used = 0;
        for ch in word.chars() {
            let w = ch.width().unwrap_or(0);
            if too_wide && used + w > width {
                out.push(' ');
                used = 0;
            }
            out.push(ch);
            used += w;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_wraps_and_keeps_its_own_line_breaks() {
        assert_eq!(
            note_lines("one two three\nfour", 8, 4),
            vec!["one two", "three", "four"]
        );
    }

    #[test]
    fn a_note_that_does_not_fit_ends_in_an_ellipsis() {
        // Room for the mark after the last line, and a last line that's already full.
        assert_eq!(note_lines("aa bb cc dd", 5, 1), vec!["aa b…"]);
        assert_eq!(note_lines("aa\nbb\ncc", 5, 2), vec!["aa", "bb …"]);
        // Exactly full: nothing is missing, so no mark.
        assert_eq!(note_lines("aa\nbb", 5, 2), vec!["aa", "bb"]);
    }

    #[test]
    fn a_long_web_address_is_shown_in_full_over_several_lines() {
        let address = "https://example.com/a/long/path/to/a/page";
        let lines = note_lines(address, 12, 10);
        assert_eq!(lines.concat(), address);
        assert!(lines.iter().all(|line| line.width() <= 12), "{lines:?}");
        // A character wider than the panel can't be split; it must not hang or crash.
        note_lines("日本", 1, 4);
    }

    #[test]
    fn the_panel_leaves_the_lists_three_rows_each() {
        assert!(fits(HEIGHT + 10));
        assert!(!fits(HEIGHT + 9));
    }
}

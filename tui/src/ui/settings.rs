//! Settings popups: the theme picker, the notes view popup, the first-run icon check, and the
//! delete confirmation.
//!
//! The theme picker previews live: moving the selection changes `app.theme` immediately (see
//! `App::theme_picker_key`), so the whole screen behind the popup shows what you'll get. The
//! notes view popup does the same with `app.notes_view` (see `App::notes_picker_key`).
//! Phase 2 will add the sync settings here.

use ratatui::Frame;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use zerohour_core::icons::{Icon, IconMode};
use zerohour_core::theme::{THEMES, Theme};

use super::{
    centered, color, key_hint_lines, popup_block, popup_height, popup_text_width, wrap_text,
    wrapped_lines,
};
use crate::app::NotesView;

/// The theme list with color swatches. `selected` is the row being previewed.
pub fn draw_theme_picker(frame: &mut Frame, theme: &Theme, selected: usize, icons: IconMode) {
    let height = THEMES.len() as u16 + 6;
    let area = centered(frame.area(), 46, height);
    let title = format!(" {} Theme ", Icon::Settings.get(icons));
    let block = popup_block(&title, theme, color(theme.accent));

    let mut lines = Vec::new();
    // `.enumerate()` gives each item's position along with the item: (0, first), (1, second)...
    for (i, t) in THEMES.iter().enumerate() {
        let is_selected = i == selected;
        let name_style = if is_selected {
            Style::new()
                .fg(color(theme.accent))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(color(theme.fg))
        };
        // Swatches show each theme's OWN colors (not the current theme's), so you can
        // compare them before moving the selection there.
        let swatch = |rgb| Span::styled("██", Style::new().fg(color(rgb)));
        lines.push(Line::from(vec![
            Span::styled(if is_selected { "› " } else { "  " }, name_style),
            Span::styled(format!("{:<14}", t.name), name_style),
            swatch(t.bg),
            swatch(t.task),
            swatch(t.event),
            swatch(t.accent),
            swatch(t.danger),
        ]));
    }
    lines.push(Line::default());
    let muted = Style::new().fg(color(theme.muted));
    lines.extend(key_hint_lines(
        "↑↓ preview · Enter keep · Esc cancel",
        popup_text_width(area.width),
        0,
        theme,
    ));
    lines.push(Line::from(vec![
        Span::styled("i ", Style::new().fg(color(theme.accent))),
        Span::styled(format!("icons: {}", icons.as_str()), muted),
    ]));

    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// A view's name and its short explanation, as the notes view popup lists them.
fn notes_view_row(view: NotesView) -> (&'static str, &'static str) {
    match view {
        NotesView::Off => ("Off", "one line for the selected item"),
        NotesView::Inline => ("Inline", "in the lists, best at 100+ columns"),
        NotesView::Detail => ("Detail", "a panel with the whole note, at 20+ rows"),
    }
}

/// The notes view popup: one choice of three.
///
/// Two marks that can be on different rows: `›` is on the view being previewed (`selected`),
/// and `(x)` is on the saved one (`saved`), so you can see what `Esc` goes back to. They are
/// plain characters, like the `[x]` of a checkbox, so they look the same in every icon mode.
pub fn draw_notes_picker(frame: &mut Frame, theme: &Theme, selected: NotesView, saved: NotesView) {
    /// Width before the explanation: 2 for `›`, 4 for `(x)` and a space, 9 for the name.
    const NAME_COLUMN: usize = 15;
    // 62 columns or the terminal width; the height follows from the wrapped text.
    let width = 62.min(frame.area().width);
    let text_width = popup_text_width(width);

    let mut lines = Vec::new();
    for view in NotesView::ALL {
        let is_selected = view == selected;
        let style = if is_selected {
            Style::new()
                .fg(color(theme.accent))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(color(theme.fg))
        };
        let (name, what) = notes_view_row(view);
        let pointer = if is_selected { "›" } else { " " };
        let mark = if view == saved { "(x)" } else { "( )" };
        // On a very narrow terminal the explanation wraps within its own column, so its next
        // lines stay under it instead of running back under the marks.
        let parts = wrap_text(what, text_width.saturating_sub(NAME_COLUMN), 0);
        for (i, part) in parts.into_iter().enumerate() {
            let start = if i == 0 {
                // `{name:<9}` pads the name to 9 columns, so the explanations line up.
                format!("{pointer} {mark} {name:<9}")
            } else {
                " ".repeat(NAME_COLUMN)
            };
            lines.push(Line::from(Span::styled(format!("{start}{part}"), style)));
        }
    }
    lines.push(Line::default());
    lines.extend(key_hint_lines(
        "↑↓ preview · o/i/d pick · Enter keep · Esc cancel",
        text_width,
        0,
        theme,
    ));

    let area = centered(frame.area(), width, popup_height(lines.len()));
    let block = popup_block(" Notes view ", theme, color(theme.accent));
    // `Clear` wipes what's behind the popup first, so the list doesn't show through.
    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// First-run question: can this terminal show Nerd Font icons?
pub fn draw_icon_check(frame: &mut Frame, theme: &Theme) {
    // 64 columns or the terminal width; the height follows from the wrapped text.
    let width = 64.min(frame.area().width);
    let text_width = popup_text_width(width);
    let accent = Style::new()
        .fg(color(theme.accent))
        .add_modifier(Modifier::BOLD);
    let muted = Style::new().fg(color(theme.muted));

    // Show a few Nerd Font glyphs. If the font lacks them, they appear as boxes or "?".
    let samples = [Icon::Task, Icon::Event, Icon::Repeat, Icon::Stats]
        .map(|icon| icon.get(IconMode::Nerd))
        .join("  ");

    let mut lines = wrapped_lines(
        "Do you see icons between the brackets (not boxes or ?)",
        text_width,
        0,
        Style::new().fg(color(theme.fg)),
    );
    lines.extend([
        Line::default(),
        Line::from(vec![
            Span::raw("        [  "),
            Span::styled(samples, Style::new().fg(color(theme.task))),
            Span::raw("  ]"),
        ]),
        Line::default(),
        Line::from(vec![
            Span::styled("y ", accent),
            Span::raw("yes, use Nerd Font icons"),
        ]),
        Line::from(vec![
            Span::styled("n ", accent),
            Span::raw(format!(
                "no, use plain symbols ({} {})",
                Icon::Task.get(IconMode::Unicode),
                Icon::Event.get(IconMode::Unicode)
            )),
        ]),
        Line::default(),
    ]);
    lines.extend(wrapped_lines(
        "Want the icons? Set your terminal font to a Nerd Font \"Mono\" variant, \
         e.g. JetBrainsMono Nerd Font Mono. Change modes anytime with i.",
        text_width,
        0,
        muted,
    ));
    let area = centered(frame.area(), width, popup_height(lines.len()));
    let block = popup_block(" Icon check ", theme, color(theme.accent));
    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// "Delete this item?" confirmation, in the danger color.
///
/// A long title wraps onto more lines and the popup grows to fit, so the y/n keys below it are
/// never pushed out of view.
pub fn draw_confirm_delete(frame: &mut Frame, theme: &Theme, title: &str) {
    let width = 50.min(frame.area().width);
    let accent = Style::new()
        .fg(color(theme.danger))
        .add_modifier(Modifier::BOLD);
    let mut lines = wrapped_lines(
        &format!("Delete \"{title}\"?"),
        popup_text_width(width),
        0,
        Style::new().fg(color(theme.fg)),
    );
    lines.extend([
        Line::default(),
        Line::from(vec![
            Span::styled("y ", accent),
            Span::raw("delete   "),
            Span::styled(
                "n ",
                Style::new()
                    .fg(color(theme.accent))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("keep"),
        ]),
    ]);
    let area = centered(frame.area(), width, popup_height(lines.len()));
    let block = popup_block(" Delete? ", theme, color(theme.danger));
    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_support::{WIDTHS, assert_shows, screen_text, text_color};

    #[test]
    fn theme_picker_is_never_cut_off() {
        for width in WIDTHS {
            let screen = screen_text(width, 40, |frame| {
                draw_theme_picker(frame, &THEMES[0], 0, IconMode::Unicode);
            });
            let mut expected: Vec<&str> = THEMES.iter().map(|t| t.name).collect();
            expected.extend(["↑↓ preview · Enter keep · Esc cancel", "icons: unicode"]);
            assert_shows(&screen, width, &expected);
        }
    }

    #[test]
    fn notes_popup_is_never_cut_off() {
        for width in WIDTHS {
            let screen = screen_text(width, 24, |frame| {
                draw_notes_picker(frame, &THEMES[0], NotesView::Off, NotesView::Off);
            });
            let expected = [
                "Notes view",
                "› (x) Off one line for the selected item",
                "( ) Inline in the lists, best at 100+ columns",
                "( ) Detail a panel with the whole note, at 20+ rows",
                "↑↓ preview · o/i/d pick · Enter keep · Esc cancel",
            ];
            assert_shows(&screen, width, &expected);
        }
        // Narrower than the popup wants to be: the explanations wrap in their own column.
        let narrow = screen_text(40, 24, |frame| {
            draw_notes_picker(frame, &THEMES[0], NotesView::Off, NotesView::Off);
        });
        assert_shows(
            &narrow,
            40,
            &["( ) Detail a panel with the whole note, at 20+ rows"],
        );
    }

    #[test]
    fn notes_popup_marks_the_saved_view_apart_from_the_previewed_one() {
        let screen = screen_text(80, 24, |frame| {
            draw_notes_picker(frame, &THEMES[0], NotesView::Detail, NotesView::Off);
        });
        assert_shows(&screen, 80, &["(x) Off", "( ) Inline", "› ( ) Detail"]);
        assert!(!screen.contains("› (x)"), "{screen}");
        assert_eq!(screen.matches("(x)").count(), 1, "one saved view: {screen}");
    }

    #[test]
    fn notes_popup_colors_come_from_every_theme() {
        for theme in THEMES {
            let shown = |text: &str| {
                text_color(80, 24, text, |frame| {
                    draw_notes_picker(frame, theme, NotesView::Inline, NotesView::Off);
                })
            };
            // The previewed row stands out; the others are normal text, even the saved one.
            let previewed = "› ( ) Inline   in the lists, best at 100+ columns";
            assert_eq!(shown(previewed), color(theme.accent), "{}", theme.name);
            assert_eq!(shown("(x) Off"), color(theme.fg), "{}", theme.name);
            assert_eq!(shown("( ) Detail"), color(theme.fg), "{}", theme.name);
        }
    }

    #[test]
    fn icon_check_is_never_cut_off() {
        for width in WIDTHS {
            let screen = screen_text(width, 40, |frame| draw_icon_check(frame, &THEMES[0]));
            assert_shows(
                &screen,
                width,
                &[
                    "Do you see icons between the brackets (not boxes or ?)",
                    "y yes, use Nerd Font icons",
                    "n no, use plain symbols (☐ ◷)",
                    "Want the icons? Set your terminal font to a Nerd Font \"Mono\" variant, \
                     e.g. JetBrainsMono Nerd Font Mono. Change modes anytime with i.",
                ],
            );
        }
    }

    #[test]
    fn delete_confirmation_with_a_long_title_is_never_cut_off() {
        let title = "Call the insurance company about the windshield claim, the rental car, \
                     and the repair shop's estimate before Friday afternoon";
        for width in WIDTHS {
            let screen = screen_text(width, 40, |frame| {
                draw_confirm_delete(frame, &THEMES[0], title);
            });
            let question = format!("Delete \"{title}\"?");
            assert_shows(&screen, width, &[question.as_str(), "y delete n keep"]);
        }
    }
}

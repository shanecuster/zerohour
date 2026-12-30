//! A cursor for one-line text boxes: move with ← → Home End, type or delete in the middle of
//! the text, and draw the box with the cursor where it really is.
//!
//! Zerohour has three places where you type text: the add/edit dialog, the reminders popup
//! (a day time) and the sync settings. They all used to do the same two things, add a
//! character at the end and remove the last one, so fixing a typo near the start meant
//! deleting everything after it. This module is the one shared place that knows how to edit
//! text at a cursor, so all three behave the same.
//!
//! The text itself stays wherever it already lived (a `String` in the form). A [`Cursor`]
//! only remembers *where in that string* the cursor is, and how far the box is scrolled when
//! the text is wider than the box. Keeping them apart means the form data (which lives in
//! `core`, shared with the Android app) did not have to change.
//!
//! The cursor is drawn the way most terminal editors do it: the character *under* the cursor is
//! shown in reverse colors (at the end of the text, a reversed space). Nothing is inserted into
//! the text, so the text never shifts or opens a gap when the cursor moves through it.
//!
//! Positions are counted in *characters*, not bytes. A Rust `String` is UTF-8, where one
//! character can take several bytes (`é` takes two, `日` three), and cutting a string in the
//! middle of a character is a panic. Counting characters and converting to a byte position only
//! at the moment of editing ([`byte_index`]) keeps every edit on a character boundary.

use std::cell::Cell;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use unicode_width::UnicodeWidthChar;

/// The mark drawn where text is cut off at the left or right edge of the box.
const ELLIPSIS: char = '…';

/// A text box ready to draw: the text split around the cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    /// The visible text before the cursor (starting with `…` if the start is cut off).
    pub before: String,
    /// The character under the cursor, or a space when the cursor is at the end of the text.
    pub under: String,
    /// The visible text after the cursor (ending with `…` if the end is cut off).
    pub after: String,
}

impl View {
    /// The three parts as styled spans: `style` for the text, and the same style in reverse
    /// colors for the character under the cursor.
    pub fn spans(&self, style: Style) -> Vec<Span<'static>> {
        vec![
            Span::styled(self.before.clone(), style),
            Span::styled(self.under.clone(), style.add_modifier(Modifier::REVERSED)),
            Span::styled(self.after.clone(), style),
        ]
    }

    /// The width of the drawn box in terminal columns (all three parts). Used by the tests to
    /// check that a view never overflows its box.
    #[cfg(test)]
    pub fn width(&self) -> usize {
        use unicode_width::UnicodeWidthStr;
        self.before.width() + self.under.width() + self.after.width()
    }
}

/// Where the cursor is in a one-line text box, and how far the box is scrolled.
///
/// `Cursor::default()` puts the cursor at the end of the text, which is where it should start
/// when a box gains focus (and it keeps following the end if text is only added there).
#[derive(Debug, Clone, Default)]
pub struct Cursor {
    /// The cursor's place as a character count from the start of the text (0 = before the first
    /// character). `None` means "at the end, whatever the text is now", which is why a freshly
    /// made cursor needs no knowledge of the text. `Option` is Rust's way of saying "a value, or
    /// no value yet".
    pos: Option<usize>,
    /// The index of the first character shown when the text is wider than the box.
    ///
    /// This is a `Cell` because drawing only gets `&self` (a read-only borrow), yet must be
    /// able to adjust the scroll so the cursor stays on screen. A `Cell` is a small box whose
    /// content can be replaced even through a shared reference, which is safe here because it
    /// only holds a plain number.
    scroll: Cell<usize>,
}

impl Cursor {
    /// The cursor's character position in `text`, kept inside the text.
    ///
    /// The clamp (`min`) matters when the text was changed somewhere else (a date picked from
    /// the calendar, say), so the stored position could point past the new end.
    pub fn pos(&self, text: &str) -> usize {
        let len = text.chars().count();
        self.pos.map_or(len, |p| p.min(len))
    }

    /// Handles one key for the text box. Returns `true` if the key was meant for the text box
    /// (so the caller should stop), `false` if it is none of its business (Enter, Tab, Esc...).
    ///
    /// - `text` is the string being edited; it is changed in place.
    /// - `key` is the key that was pressed.
    /// - `accept` says whether a typed character may go in (the "every N" box only takes
    ///   digits). A refused character is swallowed, so it does nothing anywhere else either.
    ///
    /// Keys: ← → move one character; Home or Ctrl+A go to the start; End or Ctrl+E go to the
    /// end; Backspace removes the character before the cursor and Delete the one under it;
    /// Ctrl+U clears the whole box; any other character is inserted at the cursor.
    pub fn handle_key(
        &mut self,
        text: &mut String,
        key: &KeyEvent,
        accept: impl Fn(char) -> bool,
    ) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let len = text.chars().count();
        let pos = self.pos(text);

        match key.code {
            KeyCode::Left => self.pos = Some(pos.saturating_sub(1)),
            // `min(len)` stops the cursor at the end of the text.
            KeyCode::Right => self.pos = Some((pos + 1).min(len)),
            KeyCode::Home => self.pos = Some(0),
            KeyCode::End => self.pos = None,
            KeyCode::Char('a') if ctrl => self.pos = Some(0),
            KeyCode::Char('e') if ctrl => self.pos = None,
            // Ctrl+U clears the box, like in a shell.
            KeyCode::Char('u') if ctrl => {
                text.clear();
                self.pos = None;
            }
            KeyCode::Backspace => {
                // Nothing to remove at the very start.
                if pos > 0 {
                    text.remove(byte_index(text, pos - 1));
                    self.pos = Some(pos - 1);
                }
            }
            KeyCode::Delete => {
                // Nothing under the cursor at the very end.
                if pos < len {
                    text.remove(byte_index(text, pos));
                }
            }
            // Any other character without Ctrl is text. (Ctrl+<letter> is left to the caller,
            // for shortcuts such as Ctrl+D on the date field.)
            KeyCode::Char(c) if !ctrl => {
                if accept(c) {
                    text.insert(byte_index(text, pos), c);
                    self.pos = Some(pos + 1);
                }
            }
            // Not a text-editing key: tell the caller it is theirs.
            _ => return false,
        }
        true
    }

    /// Splits the text around the cursor for drawing, fitting `width` terminal columns.
    ///
    /// If the text is wider than the box, only a part is shown, with `…` marking each cut
    /// edge, and the part moves along so the cursor is always visible. Wide characters (like
    /// `日`) count as two columns. One column is kept free for the cursor at the end.
    ///
    /// `&self` only: the scroll is adjusted through its `Cell` (see the field's comment).
    pub fn render(&self, text: &str, width: usize) -> View {
        // Work on a list of characters so "the 5th character" is a simple index.
        let chars: Vec<char> = text.chars().collect();
        let len = chars.len();
        let cursor = self.pos(text);
        // The columns left for text once the end-of-text cursor has its own.
        let room = width.saturating_sub(1);
        // `|c| ...` is a closure: a small function written in place. It gives a character's
        // width in columns (zero for invisible ones).
        let col = |c: char| c.width().unwrap_or(0);

        // Where would the shown part end if it began at `start`? Fill the box from `start`,
        // leaving a column for the `…` on each cut side.
        let end_for = |start: usize| -> usize {
            // A left `…` takes a column when the text is cut there.
            let mut used = usize::from(start > 0);
            let mut end = start;
            while end < len && used + col(chars[end]) <= room {
                used += col(chars[end]);
                end += 1;
            }
            // Cut on the right too: make room for its `…` by dropping characters.
            while end < len && end > start && used + 1 > room {
                end -= 1;
                used -= col(chars[end]);
            }
            end
        };

        let mut start = self.scroll.get().min(len);
        // Text that fits whole is shown whole, from the start.
        let total: usize = chars.iter().map(|&c| col(c)).sum();
        if total <= room {
            start = 0;
        } else {
            // The cursor moved left of the shown part: scroll back, keeping two characters of
            // context before it.
            if cursor < start {
                start = cursor.saturating_sub(2);
            }
            // The cursor is right of the shown part: scroll on until it is inside. Inside means
            // the character under it is shown, or (at the end of the text) the whole tail is.
            let visible = |start: usize| {
                let end = end_for(start);
                if cursor == len {
                    end == len
                } else {
                    cursor < end
                }
            };
            while !visible(start) && start < cursor {
                start += 1;
            }
            // Don't leave empty space on the right if more text could be shown on the left
            // (after deleting, for example).
            while start > 0 && end_for(start - 1) >= len {
                start -= 1;
            }
        }
        self.scroll.set(start);
        let end = end_for(start);

        // The character under the cursor (a space past the end of the text).
        let under = chars.get(cursor).map_or(' ', |&c| c);
        let before_end = cursor.max(start).min(end.max(start));
        let mut before = String::new();
        if start > 0 {
            before.push(ELLIPSIS);
        }
        before.extend(&chars[start..before_end]);
        // Everything after the cursor's own character, up to where the view ends.
        let mut after = String::new();
        if cursor + 1 < end {
            after.extend(&chars[cursor + 1..end]);
        }
        if end < len {
            after.push(ELLIPSIS);
        }
        View {
            before,
            under: under.to_string(),
            after,
        }
    }
}

/// The byte position in `text` of the character with index `chars` (the length of `text` if
/// `chars` is past the end). `str` methods like `insert` and `remove` want byte positions.
fn byte_index(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(byte, _)| byte)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plain key press.
    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// A Ctrl+letter press.
    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    /// Presses `code` on the text box and returns whether it was handled.
    fn press(cursor: &mut Cursor, text: &mut String, code: KeyCode) -> bool {
        cursor.handle_key(text, &key(code), |_| true)
    }

    /// A drawn box as text, with the character under the cursor in brackets: `ab[c]d`.
    fn show(view: &View) -> String {
        format!("{}[{}]{}", view.before, view.under, view.after)
    }

    /// Types every character of `s`.
    fn type_str(cursor: &mut Cursor, text: &mut String, s: &str) {
        for c in s.chars() {
            press(cursor, text, KeyCode::Char(c));
        }
    }

    #[test]
    fn typing_adds_at_the_end_and_backspace_removes_the_last() {
        let (mut cursor, mut text) = (Cursor::default(), String::new());
        type_str(&mut cursor, &mut text, "abc");
        assert_eq!(text, "abc");
        press(&mut cursor, &mut text, KeyCode::Backspace);
        assert_eq!(text, "ab");
    }

    #[test]
    fn arrows_move_the_cursor_and_typing_goes_in_at_the_cursor() {
        let (mut cursor, mut text) = (Cursor::default(), "hllo".to_string());
        // At the end; go back three characters to sit after the "h".
        for _ in 0..3 {
            press(&mut cursor, &mut text, KeyCode::Left);
        }
        assert_eq!(cursor.pos(&text), 1);
        press(&mut cursor, &mut text, KeyCode::Char('e'));
        assert_eq!(text, "hello");
        // The cursor moved on past the new character.
        assert_eq!(cursor.pos(&text), 2);
    }

    #[test]
    fn backspace_and_delete_work_in_the_middle() {
        let (mut cursor, mut text) = (Cursor::default(), "abcd".to_string());
        press(&mut cursor, &mut text, KeyCode::Left); // between c and d
        press(&mut cursor, &mut text, KeyCode::Backspace); // removes c
        assert_eq!(text, "abd");
        assert_eq!(cursor.pos(&text), 2);
        press(&mut cursor, &mut text, KeyCode::Delete); // removes d, under the cursor
        assert_eq!(text, "ab");
        // Delete at the end does nothing.
        press(&mut cursor, &mut text, KeyCode::Delete);
        assert_eq!(text, "ab");
    }

    #[test]
    fn the_cursor_stops_at_both_ends() {
        let (mut cursor, mut text) = (Cursor::default(), "ab".to_string());
        press(&mut cursor, &mut text, KeyCode::Right);
        assert_eq!(cursor.pos(&text), 2);
        for _ in 0..5 {
            press(&mut cursor, &mut text, KeyCode::Left);
        }
        assert_eq!(cursor.pos(&text), 0);
        // Backspace at the start does nothing.
        press(&mut cursor, &mut text, KeyCode::Backspace);
        assert_eq!(text, "ab");
    }

    #[test]
    fn home_end_and_ctrl_a_ctrl_e_jump() {
        let (mut cursor, mut text) = (Cursor::default(), "hello".to_string());
        press(&mut cursor, &mut text, KeyCode::Home);
        assert_eq!(cursor.pos(&text), 0);
        press(&mut cursor, &mut text, KeyCode::End);
        assert_eq!(cursor.pos(&text), 5);
        cursor.handle_key(&mut text, &ctrl('a'), |_| true);
        assert_eq!(cursor.pos(&text), 0);
        cursor.handle_key(&mut text, &ctrl('e'), |_| true);
        assert_eq!(cursor.pos(&text), 5);
    }

    #[test]
    fn ctrl_u_clears_the_box() {
        let (mut cursor, mut text) = (Cursor::default(), "hello".to_string());
        press(&mut cursor, &mut text, KeyCode::Left);
        cursor.handle_key(&mut text, &ctrl('u'), |_| true);
        assert_eq!(text, "");
        assert_eq!(cursor.pos(&text), 0);
    }

    #[test]
    fn other_ctrl_letters_are_left_to_the_caller() {
        let (mut cursor, mut text) = (Cursor::default(), String::new());
        // Ctrl+D (the date picker) is not text and must not be typed or swallowed.
        assert!(!cursor.handle_key(&mut text, &ctrl('d'), |_| true));
        assert_eq!(text, "");
    }

    #[test]
    fn keys_that_are_not_for_the_box_are_not_handled() {
        let (mut cursor, mut text) = (Cursor::default(), "x".to_string());
        for code in [
            KeyCode::Enter,
            KeyCode::Tab,
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::Esc,
        ] {
            assert!(!press(&mut cursor, &mut text, code), "{code:?}");
        }
    }

    #[test]
    fn a_refused_character_is_swallowed() {
        let (mut cursor, mut text) = (Cursor::default(), String::new());
        let digits_only = |c: char| c.is_ascii_digit();
        assert!(cursor.handle_key(&mut text, &key(KeyCode::Char('x')), digits_only));
        assert!(cursor.handle_key(&mut text, &key(KeyCode::Char('7')), digits_only));
        assert_eq!(text, "7");
    }

    #[test]
    fn multi_byte_characters_are_edited_whole() {
        let (mut cursor, mut text) = (Cursor::default(), "héllo日本".to_string());
        press(&mut cursor, &mut text, KeyCode::Left); // before 本
        press(&mut cursor, &mut text, KeyCode::Backspace); // removes 日
        assert_eq!(text, "héllo本");
        for _ in 0..4 {
            press(&mut cursor, &mut text, KeyCode::Left);
        }
        // Now between h and é.. delete é
        press(&mut cursor, &mut text, KeyCode::Delete);
        assert_eq!(text, "hllo本");
        press(&mut cursor, &mut text, KeyCode::Char('ü'));
        assert_eq!(text, "hüllo本");
    }

    #[test]
    fn a_stale_position_is_kept_inside_the_text() {
        let (mut cursor, mut text) = (Cursor::default(), "abcdef".to_string());
        press(&mut cursor, &mut text, KeyCode::Left);
        // The text is replaced from outside, shorter than the old cursor position.
        text = "ab".to_string();
        assert_eq!(cursor.pos(&text), 2);
        assert_eq!(show(&cursor.render(&text, 10)), "ab[ ]");
    }

    #[test]
    fn render_marks_the_character_under_the_cursor() {
        let (mut cursor, mut text) = (Cursor::default(), "abc".to_string());
        assert_eq!(show(&cursor.render(&text, 10)), "abc[ ]");
        press(&mut cursor, &mut text, KeyCode::Left);
        assert_eq!(show(&cursor.render(&text, 10)), "ab[c]");
        press(&mut cursor, &mut text, KeyCode::Home);
        assert_eq!(show(&cursor.render(&text, 10)), "[a]bc");
        // An empty box is just the bar.
        assert_eq!(show(&Cursor::default().render("", 10)), "[ ]");
    }

    #[test]
    fn long_text_shows_the_end_while_the_cursor_is_there() {
        let cursor = Cursor::default();
        // 8 columns: one for the bar, one for the left "…", six for text.
        assert_eq!(show(&cursor.render("abcdefghij", 8)), "…efghij[ ]");
    }

    #[test]
    fn the_view_scrolls_to_keep_the_cursor_visible_both_ways() {
        let (mut cursor, mut text) = (Cursor::default(), "abcdefghij".to_string());
        let width = 8;
        // From the end, go to the start: the beginning comes into view.
        cursor.render(&text, width);
        press(&mut cursor, &mut text, KeyCode::Home);
        let shown = show(&cursor.render(&text, width));
        assert!(shown.starts_with("[a]"), "{shown}");
        assert!(shown.ends_with('…'), "{shown}");
        // And back to the end: the end is in view again.
        press(&mut cursor, &mut text, KeyCode::End);
        assert_eq!(show(&cursor.render(&text, width)), "…efghij[ ]");
    }

    #[test]
    fn the_cursor_in_the_middle_of_long_text_stays_in_view() {
        let (mut cursor, mut text) = (Cursor::default(), "abcdefghijklmnop".to_string());
        let width = 8;
        cursor.render(&text, width);
        // Walk left one character at a time: the character under the cursor must be in every
        // view, and the view must never be wider than the box.
        for _ in 0..16 {
            press(&mut cursor, &mut text, KeyCode::Left);
            let view = cursor.render(&text, width);
            let shown = show(&view);
            let expected = text.chars().nth(cursor.pos(&text)).unwrap_or(' ');
            assert_eq!(view.under, expected.to_string(), "{shown}");
            assert!(view.width() <= width, "{shown}");
        }
    }

    #[test]
    fn wide_characters_count_as_two_columns() {
        let cursor = Cursor::default();
        // 6 columns: the end cursor 1, "…" 1, leaving 4 for two wide characters.
        assert_eq!(show(&cursor.render("日本語です", 6)), "…です[ ]");
    }

    #[test]
    fn tiny_boxes_never_panic() {
        let (mut cursor, mut text) = (Cursor::default(), "hello".to_string());
        for width in 0..4 {
            cursor.render(&text, width);
            press(&mut cursor, &mut text, KeyCode::Left);
            cursor.render(&text, width);
        }
    }

    #[test]
    fn only_the_character_under_the_cursor_is_drawn_reversed() {
        let (mut cursor, mut text) = (Cursor::default(), "abc".to_string());
        press(&mut cursor, &mut text, KeyCode::Left);
        let spans = cursor.render(&text, 10).spans(Style::new());
        let reversed = |span: &Span| span.style.add_modifier.contains(Modifier::REVERSED);
        assert_eq!(
            spans.iter().map(|s| s.content.as_ref()).collect::<Vec<_>>(),
            ["ab", "c", ""]
        );
        assert_eq!(
            spans.iter().map(reversed).collect::<Vec<_>>(),
            [false, true, false]
        );
    }
}

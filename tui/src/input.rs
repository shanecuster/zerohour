//! Key bindings for the main and stats screens.
//!
//! Translating raw key presses into named [`Action`]s here keeps all the bindings in one place:
//! to change a key, edit [`main_action`] and the help text in `ui/help.rs` — nothing else.
//!
//! Popups (the add form, theme picker, confirmations) read keys directly because their keys
//! depend on what's on screen (typing text into a field, for example).

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Everything the user can ask for on the main/stats screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Move the selection up one row.
    Up,
    /// Move the selection down one row.
    Down,
    /// Jump to the first row.
    Top,
    /// Jump to the last row.
    Bottom,
    /// Open the add dialog.
    Add,
    /// Edit the selected item.
    Edit,
    /// Complete the selected task.
    Complete,
    /// Delete the selected item (asks first).
    Delete,
    /// Undo the last Done or delete, while the status line still offers it.
    Undo,
    /// Switch between the main screen and the stats screen.
    ToggleStats,
    /// Open the theme picker.
    Theme,
    /// Cycle icon mode: Nerd Font -> Unicode -> ASCII.
    CycleIcons,
    /// Show/hide one-off events whose date has passed.
    TogglePassed,
    /// Switch the main screen between split 50/50 and fit-to-content.
    ToggleLayout,
    /// Cycle how notes are shown: off -> inline -> detail.
    CycleNotes,
    /// Open the popup that chooses how notes are shown.
    NotesPicker,
    /// Switch between 12-hour and 24-hour times.
    ToggleTimeFormat,
    /// Show or hide the big title banner.
    ToggleBanner,
    /// Open the Reminders popup (this device's reminder settings).
    Reminders,
    /// Show the help overlay.
    Help,
    /// Open the sync settings (only in builds with the `sync` feature).
    #[cfg(feature = "sync")]
    SyncSettings,
    /// Sync with the server now (only in builds with the `sync` feature).
    #[cfg(feature = "sync")]
    SyncNow,
    /// Leave the app.
    Quit,
}

/// Maps a key press to an action, or `None` if the key does nothing here.
///
/// `match` on a tuple lets us check the key and its modifiers (Ctrl, Shift...) together.
/// `KeyCode::Char('j') | KeyCode::Down` means "either of these".
pub fn main_action(key: KeyEvent) -> Option<Action> {
    // Ctrl+C always quits, like in most terminal programs.
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        return Some(Action::Quit);
    }
    let action = match key.code {
        KeyCode::Char('k') | KeyCode::Up => Action::Up,
        KeyCode::Char('j') | KeyCode::Down => Action::Down,
        KeyCode::Char('g') | KeyCode::Home => Action::Top,
        KeyCode::Char('G') | KeyCode::End => Action::Bottom,
        KeyCode::Char('a') => Action::Add,
        KeyCode::Char('e') | KeyCode::Enter => Action::Edit,
        KeyCode::Char(' ') | KeyCode::Char('x') => Action::Complete,
        KeyCode::Char('d') | KeyCode::Delete => Action::Delete,
        KeyCode::Char('u') => Action::Undo,
        KeyCode::Tab | KeyCode::BackTab | KeyCode::Char('s') => Action::ToggleStats,
        KeyCode::Char('t') => Action::Theme,
        KeyCode::Char('i') => Action::CycleIcons,
        KeyCode::Char('p') => Action::TogglePassed,
        KeyCode::Char('v') => Action::ToggleLayout,
        KeyCode::Char('T') => Action::ToggleTimeFormat,
        KeyCode::Char('b') => Action::ToggleBanner,
        KeyCode::Char('n') => Action::Reminders,
        // Capital N (Shift+N): the terminal sends it as its own character, like `T` and `G`.
        KeyCode::Char('N') => Action::CycleNotes,
        // `N` steps to the next notes view; capital V ("view") opens the list of all three.
        KeyCode::Char('V') => Action::NotesPicker,
        KeyCode::Char('?') | KeyCode::F(1) => Action::Help,
        // `#[cfg]` on a match arm: in local-only builds this key simply does nothing, exactly
        // as before sync existed.
        #[cfg(feature = "sync")]
        KeyCode::Char('c') => Action::SyncSettings,
        #[cfg(feature = "sync")]
        KeyCode::Char('r') => Action::SyncNow,
        // Esc deliberately does NOT quit: it's the "close this popup" key, and pressing it
        // one time too many shouldn't exit the app.
        KeyCode::Char('q') => Action::Quit,
        _ => return None,
    };
    Some(action)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn vim_keys_and_arrows_both_move() {
        assert_eq!(main_action(press(KeyCode::Char('j'))), Some(Action::Down));
        assert_eq!(main_action(press(KeyCode::Down)), Some(Action::Down));
        assert_eq!(main_action(press(KeyCode::Char('k'))), Some(Action::Up));
        assert_eq!(main_action(press(KeyCode::Up)), Some(Action::Up));
    }

    #[test]
    fn b_toggles_the_banner() {
        assert_eq!(
            main_action(press(KeyCode::Char('b'))),
            Some(Action::ToggleBanner)
        );
    }

    #[test]
    fn ctrl_c_quits_and_unknown_keys_do_nothing() {
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(main_action(ctrl_c), Some(Action::Quit));
        assert_eq!(main_action(press(KeyCode::Char('z'))), None);
        assert_eq!(main_action(press(KeyCode::Char('u'))), Some(Action::Undo));
        assert_eq!(
            main_action(press(KeyCode::Char('n'))),
            Some(Action::Reminders)
        );
        assert_eq!(
            main_action(press(KeyCode::Char('N'))),
            Some(Action::CycleNotes)
        );
        // `V` and `v` are different keys: the notes popup and the layout.
        assert_eq!(
            main_action(press(KeyCode::Char('V'))),
            Some(Action::NotesPicker)
        );
        assert_eq!(
            main_action(press(KeyCode::Char('v'))),
            Some(Action::ToggleLayout)
        );
    }

    #[cfg(feature = "sync")]
    #[test]
    fn sync_keys_exist_in_sync_builds() {
        assert_eq!(
            main_action(press(KeyCode::Char('r'))),
            Some(Action::SyncNow)
        );
        assert_eq!(
            main_action(press(KeyCode::Char('c'))),
            Some(Action::SyncSettings)
        );
    }

    #[cfg(not(feature = "sync"))]
    #[test]
    fn local_only_builds_have_no_sync_keys() {
        assert_eq!(main_action(press(KeyCode::Char('r'))), None);
        assert_eq!(main_action(press(KeyCode::Char('c'))), None);
    }
}

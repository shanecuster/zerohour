//! App state and what each key does.
//!
//! [`App`] holds everything the UI needs: the database handle, the sorted lists shown on screen,
//! which row is selected, which screen/popup is open, and the current theme and icon mode.
//!
//! The flow is always the same:
//! 1. `main.rs` reads a key and calls [`App::handle_key`].
//! 2. We change state (and write to the database if needed), then call [`App::refresh`] to
//!    reload the lists from the database.
//! 3. `main.rs` redraws the screen from the new state (see `ui/mod.rs`).
//!
//! Database errors never crash the app: they are shown as a red status message instead.

use anyhow::Result;
use chrono::{Local, NaiveDate, NaiveDateTime, Timelike, Utc};
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::widgets::TableState;
use zerohour_core::calendar::WeekStart;
use zerohour_core::calendar::add_days;
use zerohour_core::clock::TimeFormat;
use zerohour_core::db::{Db, UndoOutcome, settings_keys};
use zerohour_core::form::FormData;
use zerohour_core::icons::IconMode;
use zerohour_core::model::{Item, Kind};
use zerohour_core::reminders::{ReminderSettings, reminders_stopped};
use zerohour_core::repeat::event_range;
use zerohour_core::stats::{self, Stats};
use zerohour_core::theme::{THEMES, Theme, theme_by_name, theme_index};
use zerohour_core::view::{self, EventRow};

use crate::input::{Action, main_action};
use crate::notify::NotifySend;
use crate::remind::Notifier;
#[cfg(feature = "sync")]
use crate::sync::{Job, SyncUi, WorkerMsg};
use crate::ui::add::{Form, FormOutcome, FormPrefs};
use crate::ui::calendar::GridArea;
use crate::ui::reminders::{RemindersForm, RemindersOutcome};
#[cfg(feature = "sync")]
use crate::ui::sync_settings::{SyncForm, SyncFormOutcome};

/// Which full screen is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    /// Tasks + Events.
    Main,
    /// Statistics and charts.
    Stats,
}

/// How the main screen divides its height between the Tasks and Events boxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutMode {
    /// Equal halves (the default), so neither section gets squeezed.
    Split,
    /// The Events box is sized to its rows (up to half the screen); Tasks get the rest.
    Fit,
}

impl LayoutMode {
    /// The text saved in the settings table.
    pub fn as_str(self) -> &'static str {
        match self {
            LayoutMode::Split => "split",
            LayoutMode::Fit => "fit",
        }
    }

    /// Reads the saved text; anything unknown (or nothing saved) means the default, `Split`.
    pub fn parse(s: Option<&str>) -> LayoutMode {
        match s {
            Some("fit") => LayoutMode::Fit,
            _ => LayoutMode::Split,
        }
    }

    /// The other mode (what `v` switches to).
    pub fn toggled(self) -> LayoutMode {
        match self {
            LayoutMode::Split => LayoutMode::Fit,
            LayoutMode::Fit => LayoutMode::Split,
        }
    }
}

/// How the main screen shows items' notes. `N` cycles through the three, and `V` opens a popup
/// to pick one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotesView {
    /// One line above the key hints with the selected item's note (the default, and how the
    /// screen looked before this setting existed).
    Off,
    /// A one-line preview in each task's row, between the title and the date.
    Inline,
    /// A panel under the lists with the selected item's whole note, date and repeat.
    Detail,
}

impl NotesView {
    /// Every view, in the order the popup lists them (the same order `N` cycles through).
    /// `[NotesView; 3]` is an array: a list whose length is fixed and part of its type.
    pub const ALL: [NotesView; 3] = [NotesView::Off, NotesView::Inline, NotesView::Detail];

    /// The text saved in the settings table.
    pub fn as_str(self) -> &'static str {
        match self {
            NotesView::Off => "off",
            NotesView::Inline => "inline",
            NotesView::Detail => "detail",
        }
    }

    /// Reads the saved text; anything unknown (or nothing saved) means the default, `Off`.
    pub fn parse(s: Option<&str>) -> NotesView {
        match s {
            Some("inline") => NotesView::Inline,
            Some("detail") => NotesView::Detail,
            _ => NotesView::Off,
        }
    }

    /// The next view in the cycle (what `N` switches to): off → inline → detail → off.
    pub fn next(self) -> NotesView {
        match self {
            NotesView::Off => NotesView::Inline,
            NotesView::Inline => NotesView::Detail,
            NotesView::Detail => NotesView::Off,
        }
    }

    /// The view before this one, for moving up in the popup: the opposite of [`Self::next`].
    pub fn previous(self) -> NotesView {
        match self {
            NotesView::Off => NotesView::Detail,
            NotesView::Inline => NotesView::Off,
            NotesView::Detail => NotesView::Inline,
        }
    }

    /// The status line's message after switching to this view. It says when a view needs more
    /// room, so choosing it never seems to do nothing. `&'static str`: the texts are part of
    /// the program itself, so they can be handed out without copying.
    pub fn status_text(self) -> &'static str {
        match self {
            NotesView::Off => "Notes: off (one line for the selected item)",
            NotesView::Inline => "Notes: inline (best at 100+ columns)",
            NotesView::Detail => "Notes: detail (shows at 20+ rows)",
        }
    }
}

/// Which popup (if any) is open on top of the screen. Only one at a time.
///
/// Variants carry the popup's own state, e.g. the theme picker remembers the theme that was
/// active when it opened, so `Esc` can put it back.
#[derive(Debug, Clone)]
pub enum Overlay {
    None,
    Help,
    /// The add/edit dialog (boxed: it is by far the biggest popup state, and an enum is as
    /// big as its biggest variant, so boxing keeps every `Overlay` small).
    Form(Box<Form>),
    /// Theme picker: `selected` is being previewed live; `original` is restored on `Esc`.
    ThemePicker {
        selected: usize,
        original: usize,
    },
    /// Notes view popup (`V`): `selected` is being previewed live; `original` is the saved view,
    /// which keeps its mark in the list and is restored on `Esc`.
    NotesPicker {
        selected: NotesView,
        original: NotesView,
    },
    /// "Really delete?" for the item with this id/title.
    ConfirmDelete {
        id: String,
        title: String,
    },
    /// First-run "do you see this icon?" question.
    IconCheck,
    /// The Reminders popup (`n`).
    Reminders(RemindersForm),
    /// The sync settings popup (only in builds with the `sync` feature).
    #[cfg(feature = "sync")]
    SyncSettings(SyncForm),
}

/// A one-line message shown on the bottom border (e.g. "Done: Pay rent").
#[derive(Debug, Clone)]
pub struct Status {
    pub text: String,
    /// Errors are drawn in the theme's `danger` color.
    pub is_error: bool,
}

/// What `u` can take back: the last Done or delete, offered in the status line until the next
/// key (see [`App::undo`]). Core decides whether it still can: only while the change hasn't
/// synced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoOffer {
    /// A delete of the item with this id and title.
    Delete { id: String, title: String },
    /// A Done on the task with this id and title (for a repeating task, its next instance
    /// goes too).
    Complete { id: String, title: String },
}

/// The whole application state.
pub struct App {
    /// Where everything is stored.
    db: Db,
    /// Today's local date. Refreshed each tick so the countdowns roll over at midnight.
    pub today: NaiveDate,
    /// The local date and time, refreshed every tick, so a due time's "in 3h" counts down and
    /// switches to "today 2:00 PM" the minute it comes, without waiting for a key press.
    pub now: NaiveDateTime,
    /// 12-hour ("2:00 PM", the default) or 24-hour ("14:00") times; `T` switches.
    pub time_format: TimeFormat,
    /// Open tasks, sorted by core: next due first (overdue on top), then time, priority, age.
    pub tasks: Vec<Item>,
    /// Visible events, sorted by days remaining.
    pub events: Vec<EventRow>,
    /// The selected row, counting tasks first then events (so j/k flows from one into the other).
    pub selected: usize,
    /// Scroll state of the Tasks table (ratatui keeps the scroll offset in here).
    pub task_table: TableState,
    /// Scroll state of the Events table.
    pub event_table: TableState,
    pub screen: Screen,
    pub overlay: Overlay,
    /// The active theme (a borrow of an entry in core's `THEMES` list).
    pub theme: &'static Theme,
    pub icon_mode: IconMode,
    /// Statistics, recomputed on every refresh.
    pub stats: Stats,
    pub status: Option<Status>,
    /// The Done or delete the status line offers to undo with `u`, if any. Cleared with the
    /// status message, so it only lasts until the next key or message.
    pub undo_offer: Option<UndoOffer>,
    /// Also show one-off events whose date has passed (toggled with `p`).
    pub show_passed: bool,
    /// Split 50/50 or fit-to-content (toggled with `v`, saved in settings).
    pub layout: LayoutMode,
    /// How notes are shown: off, inline or detail (`N` cycles, `V` picks; saved in settings).
    pub notes_view: NotesView,
    /// Show the big title banner when the screen has room (toggled with `b`, saved in
    /// settings; on unless switched off).
    pub show_banner: bool,
    /// First day of the week in the date picker (switched with `w` in the picker).
    pub week_start: WeekStart,
    /// Where the date picker's day grid was last drawn, while it's open (for mouse clicks).
    /// Written by the drawing code, read by [`App::handle_mouse`].
    pub calendar_grid: Option<GridArea>,
    /// Set to true to leave the main loop.
    pub should_quit: bool,
    /// Running with `--demo` (in-memory data, nothing is saved).
    pub demo: bool,
    /// Sync settings, status and background jobs (only with the `sync` feature).
    #[cfg(feature = "sync")]
    pub sync: SyncUi,
    /// Show a status message when the running sync finishes successfully. True for syncs
    /// you asked for; false for the quiet one at startup (errors are always shown).
    #[cfg(feature = "sync")]
    announce_sync: bool,
}

impl App {
    /// Builds the app from an open database: loads settings, then the lists.
    ///
    /// `db_path` is the database file (for sync's background connection); `None` in demo
    /// mode, which never syncs.
    pub fn new(db: Db, demo: bool, db_path: Option<std::path::PathBuf>) -> Result<App> {
        // Local-only builds have no use for the path. `let _ =` marks it as deliberately unused.
        #[cfg(not(feature = "sync"))]
        let _ = db_path;
        #[cfg(feature = "sync")]
        let sync = SyncUi::new(&db, db_path)?;
        let theme = theme_by_name(&db.get_setting(settings_keys::THEME)?.unwrap_or_default());
        // No saved icon mode means this is the first run: ask whether Nerd Font icons show up.
        let saved_icons = db.get_setting(settings_keys::ICON_MODE)?;
        let icon_mode = saved_icons
            .as_deref()
            .and_then(IconMode::parse)
            .unwrap_or(IconMode::Nerd);
        let overlay = if saved_icons.is_none() && !demo {
            Overlay::IconCheck
        } else {
            Overlay::None
        };

        // Read before `db` moves into the struct below (after a move, `db` can't be used here).
        let layout = LayoutMode::parse(db.get_setting(settings_keys::LAYOUT)?.as_deref());
        let notes_view = NotesView::parse(db.get_setting(settings_keys::NOTES_VIEW)?.as_deref());
        // Anything but an explicit "off" (including nothing saved yet) means on.
        let show_banner = db.get_setting(settings_keys::BANNER)?.as_deref() != Some("off");
        let week_start = WeekStart::parse(db.get_setting(settings_keys::WEEK_START)?.as_deref());
        let time_format = TimeFormat::parse(db.get_setting(settings_keys::TIME_FORMAT)?.as_deref());

        let mut app = App {
            db,
            today: local_today(),
            now: local_now(),
            time_format,
            tasks: Vec::new(),
            events: Vec::new(),
            selected: 0,
            task_table: TableState::default(),
            event_table: TableState::default(),
            screen: Screen::Main,
            overlay,
            theme,
            icon_mode,
            stats: Stats::default(),
            status: None,
            undo_offer: None,
            show_passed: false,
            layout,
            notes_view,
            show_banner,
            week_start,
            calendar_grid: None,
            should_quit: false,
            demo,
            #[cfg(feature = "sync")]
            sync,
            #[cfg(feature = "sync")]
            announce_sync: false,
        };
        if demo {
            app.set_status("Demo mode: sample data, nothing is saved. Press ? for help.");
        }
        app.refresh()?;
        // With sync on, sync once at startup, in the background. The app is usable right
        // away; the lists update when the sync finishes. Offline? Just a header indicator.
        #[cfg(feature = "sync")]
        if app.sync.visible() {
            let settings = app.sync.settings.clone();
            app.sync.start(Job::Sync, settings);
        }
        Ok(app)
    }

    /// Reloads tasks, events and stats from the database and re-sorts them.
    ///
    /// Called after every change. Keeps the same item selected if it still exists.
    pub fn refresh(&mut self) -> Result<()> {
        let selected_id = self.selected_item().map(|item| item.id.clone());
        let today = self.today;
        let items = self.db.list_items()?;

        // Which tasks and events to list, and in what order, is decided in core
        // (`zerohour_core::view`), so the Android app lists exactly the same things.
        let tasks = view::open_tasks(&items);
        let events = view::event_rows(&items, today, self.show_passed);

        let completions = self.db.list_completions()?;
        self.stats = stats::compute(&completions, &items, self.now, &Local);
        self.tasks = tasks;
        self.events = events;

        // Put the selection back on the same item, or keep it in range if that item is gone.
        match selected_id {
            Some(id) => self.select_id(&id),
            None => self.clamp_selection(),
        }
        Ok(())
    }

    /// Called by the main loop after every key and at least once a second. If the date
    /// changed (we passed midnight), reload so countdowns update and repeating events roll
    /// over. With sync, also picks up results from the background worker.
    pub fn tick(&mut self) {
        let now = local_now();
        // Reload when the minute changes and, of course, at midnight, when tasks due
        // yesterday turn overdue and repeating events roll over. (Due times passing no longer
        // change anything that's loaded: the due texts are worked out from `now` at each
        // draw. The once-a-minute reload is kept as a cheap refresh of the stats.)
        let changed = now.date() != self.today || now.minute() != self.now.minute();
        self.now = now;
        if changed {
            self.today = now.date();
            if let Err(e) = self.refresh() {
                self.set_error(e);
            }
        }
        #[cfg(feature = "sync")]
        if let Err(e) = self.poll_sync() {
            self.set_error(e);
        }
    }

    /// How long the main loop may wait for a key before calling [`App::tick`] again.
    /// Short while a sync job runs, so its result shows up promptly.
    pub fn poll_interval(&self) -> std::time::Duration {
        #[cfg(feature = "sync")]
        if self.sync.busy() {
            return std::time::Duration::from_millis(200);
        }
        std::time::Duration::from_secs(1)
    }

    /// Entry point for every key press. Errors become a status message instead of a crash.
    pub fn handle_key(&mut self, key: KeyEvent) {
        if let Err(e) = self.try_handle_key(key) {
            self.set_error(e);
        }
    }

    /// True while the date picker is open: the only time the app wants mouse events.
    ///
    /// Capturing the mouse stops the terminal's own text selection, so `main.rs` switches
    /// capture on only while this is true.
    pub fn wants_mouse(&self) -> bool {
        matches!(&self.overlay, Overlay::Form(form) if form.calendar.is_some())
    }

    /// A mouse event: in the open date picker, a left click picks a day and the scroll wheel
    /// changes the month. Everything else is ignored.
    pub fn handle_mouse(&mut self, mouse: MouseEvent) {
        let grid = self.calendar_grid;
        let Overlay::Form(form) = &mut self.overlay else {
            return;
        };
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(grid) = grid {
                    form.click_calendar(grid, mouse.column, mouse.row);
                }
            }
            MouseEventKind::ScrollUp => form.scroll_calendar(-1),
            MouseEventKind::ScrollDown => form.scroll_calendar(1),
            _ => {}
        }
    }

    /// Routes the key to the open popup, or to the current screen if no popup is open.
    fn try_handle_key(&mut self, key: KeyEvent) -> Result<()> {
        // Ctrl+C quits from anywhere, even inside a popup.
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.should_quit = true;
            return Ok(());
        }

        // `match &mut self.overlay` borrows the popup state mutably so it can be updated in
        // place. Each arm finishes using that borrow before calling other `self` methods —
        // Rust's borrow checker insists on that, which prevents a whole class of bugs where
        // state is changed from two places at once.
        match &mut self.overlay {
            Overlay::None => {}
            Overlay::Form(form) => {
                let outcome = form.handle_key(key, self.today);
                match outcome {
                    FormOutcome::Continue => {}
                    FormOutcome::Cancel => self.overlay = Overlay::None,
                    FormOutcome::Save(data) => {
                        self.overlay = Overlay::None;
                        self.save_form(data)?;
                    }
                    FormOutcome::WeekStartChanged(start) => {
                        self.week_start = start;
                        self.db
                            .set_setting(settings_keys::WEEK_START, start.as_str())?;
                    }
                }
                return Ok(());
            }
            Overlay::ThemePicker { selected, original } => {
                let (selected, original) = (*selected, *original);
                self.theme_picker_key(key, selected, original)?;
                return Ok(());
            }
            Overlay::NotesPicker { selected, original } => {
                // `*` copies the two small values out, which ends the borrow of `self.overlay`
                // so the method below may change `self`.
                let (selected, original) = (*selected, *original);
                self.notes_picker_key(key, selected, original)?;
                return Ok(());
            }
            Overlay::ConfirmDelete { id, title } => {
                let (id, title) = (id.clone(), title.clone());
                match key.code {
                    KeyCode::Char('y') | KeyCode::Enter => {
                        self.overlay = Overlay::None;
                        self.db.delete_item(&id, Utc::now())?;
                        self.refresh()?;
                        self.set_status(format!("Deleted \"{title}\" · u undo"));
                        self.undo_offer = Some(UndoOffer::Delete { id, title });
                    }
                    KeyCode::Char('n') | KeyCode::Esc => self.overlay = Overlay::None,
                    _ => {}
                }
                return Ok(());
            }
            Overlay::IconCheck => {
                match key.code {
                    KeyCode::Char('y') => self.set_icon_mode(IconMode::Nerd)?,
                    KeyCode::Char('n') => self.set_icon_mode(IconMode::Unicode)?,
                    // Anything else: decide later (we'll ask again next start).
                    _ => {}
                }
                self.overlay = Overlay::None;
                return Ok(());
            }
            Overlay::Reminders(form) => {
                let outcome = form.handle_key(key);
                self.reminders_outcome(outcome)?;
                return Ok(());
            }
            Overlay::Help => {
                // Any key closes help.
                self.overlay = Overlay::None;
                return Ok(());
            }
            #[cfg(feature = "sync")]
            Overlay::SyncSettings(form) => {
                let outcome = form.handle_key(key);
                self.sync_form_outcome(outcome)?;
                return Ok(());
            }
        }

        // No popup open: translate the key into an action for the current screen.
        if let Some(action) = main_action(key) {
            // A new action clears the old message, and with it the offer to undo. `take()`
            // moves the offer out (leaving `None`), so `u` can still use it.
            let offer = self.undo_offer.take();
            self.status = None;
            if action == Action::Undo {
                self.undo(offer)?;
            } else {
                self.handle_action(action)?;
            }
        }
        Ok(())
    }

    /// Does what an [`Action`] asks for.
    fn handle_action(&mut self, action: Action) -> Result<()> {
        // These work on every screen.
        match action {
            Action::Quit => {
                self.should_quit = true;
                return Ok(());
            }
            Action::ToggleStats => {
                self.screen = match self.screen {
                    Screen::Main => Screen::Stats,
                    Screen::Stats => Screen::Main,
                };
                return Ok(());
            }
            Action::Theme => {
                let index = theme_index(self.theme.name);
                self.overlay = Overlay::ThemePicker {
                    selected: index,
                    original: index,
                };
                return Ok(());
            }
            Action::CycleIcons => {
                let next = self.icon_mode.next();
                self.set_icon_mode(next)?;
                self.set_status(format!("Icons: {}", next.as_str()));
                return Ok(());
            }
            Action::Help => {
                self.overlay = Overlay::Help;
                return Ok(());
            }
            Action::Reminders => {
                let settings = ReminderSettings::load(&self.db)?;
                self.overlay = Overlay::Reminders(RemindersForm::new(settings));
                return Ok(());
            }
            #[cfg(feature = "sync")]
            Action::SyncSettings => {
                self.open_sync_settings();
                return Ok(());
            }
            #[cfg(feature = "sync")]
            Action::SyncNow => {
                self.sync_now();
                return Ok(());
            }
            _ => {}
        }

        // The rest only make sense on the main screen.
        if self.screen != Screen::Main {
            return Ok(());
        }
        let rows = self.row_count();
        match action {
            Action::Up => self.selected = self.selected.saturating_sub(1),
            Action::Down => {
                if self.selected + 1 < rows {
                    self.selected += 1;
                }
            }
            Action::Top => self.selected = 0,
            Action::Bottom => self.selected = rows.saturating_sub(1),
            Action::Add => self.overlay = Overlay::Form(Box::new(Form::new_add(self.form_prefs()))),
            Action::Edit => {
                if let Some(item) = self.selected_item() {
                    self.overlay = Overlay::Form(Box::new(Form::edit(item, self.form_prefs())));
                }
            }
            Action::Complete => self.complete_selected()?,
            Action::Delete => {
                if let Some(item) = self.selected_item() {
                    self.overlay = Overlay::ConfirmDelete {
                        id: item.id.clone(),
                        title: item.title.clone(),
                    };
                }
            }
            Action::ToggleBanner => {
                self.show_banner = !self.show_banner;
                self.db.set_setting(
                    settings_keys::BANNER,
                    if self.show_banner { "on" } else { "off" },
                )?;
                // Say when it's on but can't show, so the key never seems to do nothing.
                self.set_status(if self.show_banner {
                    "Banner on (shows when the terminal is 30+ rows tall and not narrow)"
                } else {
                    "Banner off"
                });
            }
            Action::ToggleTimeFormat => {
                self.time_format = self.time_format.toggled();
                self.db
                    .set_setting(settings_keys::TIME_FORMAT, self.time_format.as_str())?;
                self.set_status(match self.time_format {
                    TimeFormat::Hour12 => "Times: 12-hour (2:00 PM)",
                    TimeFormat::Hour24 => "Times: 24-hour (14:00)",
                });
            }
            Action::ToggleLayout => {
                self.layout = self.layout.toggled();
                self.db
                    .set_setting(settings_keys::LAYOUT, self.layout.as_str())?;
                self.set_status(match self.layout {
                    LayoutMode::Split => "Layout: tasks and events share the screen 50/50",
                    LayoutMode::Fit => "Layout: events box fits its content",
                });
            }
            Action::CycleNotes => self.save_notes_view(self.notes_view.next())?,
            Action::NotesPicker => {
                // Opens on the current view, which is also the one to go back to on `Esc`.
                self.overlay = Overlay::NotesPicker {
                    selected: self.notes_view,
                    original: self.notes_view,
                };
            }
            Action::TogglePassed => {
                self.show_passed = !self.show_passed;
                self.refresh()?;
                self.set_status(if self.show_passed {
                    "Showing passed events"
                } else {
                    "Hiding passed events"
                });
            }
            // Already handled above; listed so the compiler checks we covered every action.
            Action::Quit
            | Action::ToggleStats
            | Action::Theme
            | Action::CycleIcons
            | Action::Reminders
            | Action::Help
            | Action::Undo => {}
            #[cfg(feature = "sync")]
            Action::SyncSettings | Action::SyncNow => {}
        }
        Ok(())
    }

    /// Does what the Reminders popup asked for: saves a changed setting at once, sends the
    /// test notification, or closes.
    fn reminders_outcome(&mut self, outcome: RemindersOutcome) -> Result<()> {
        // `let ... else`: the rest only makes sense while the popup is still open.
        let Overlay::Reminders(form) = &mut self.overlay else {
            return Ok(());
        };
        match outcome {
            RemindersOutcome::Continue => {}
            RemindersOutcome::Close => self.overlay = Overlay::None,
            RemindersOutcome::Save(settings) => {
                if let Err(e) = settings.save(&self.db) {
                    // Show the problem in the popup and go back to what is really saved.
                    form.message = Some((e.to_string(), true));
                    form.settings = ReminderSettings::load(&self.db)?;
                }
            }
            RemindersOutcome::Test => {
                // A real notification through the same path `zerohour remind` uses. It
                // returns as soon as the notification daemon has taken it.
                form.message = Some(
                    match NotifySend.send(
                        zerohour_core::APP_NAME,
                        "Test notification: your reminders will look like this.",
                    ) {
                        Ok(()) => ("Test sent.".to_string(), false),
                        Err(reason) => (format!("Couldn't send it: {reason}"), true),
                    },
                );
            }
        }
        Ok(())
    }

    /// Keys inside the theme picker. Moving the selection previews the theme immediately.
    fn theme_picker_key(&mut self, key: KeyEvent, selected: usize, original: usize) -> Result<()> {
        let count = THEMES.len();
        let new_selected = match key.code {
            KeyCode::Up | KeyCode::Char('k') => (selected + count - 1) % count,
            KeyCode::Down | KeyCode::Char('j') => (selected + 1) % count,
            KeyCode::Char('i') => {
                self.set_icon_mode(self.icon_mode.next())?;
                selected
            }
            KeyCode::Enter => {
                // Keep it: save the choice.
                self.db
                    .set_setting(settings_keys::THEME, THEMES[selected].name)?;
                self.overlay = Overlay::None;
                self.set_status(format!("Theme: {}", THEMES[selected].name));
                return Ok(());
            }
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('t') => {
                // Cancel: put the original theme back.
                self.theme = &THEMES[original];
                self.overlay = Overlay::None;
                return Ok(());
            }
            _ => selected,
        };
        self.theme = &THEMES[new_selected];
        self.overlay = Overlay::ThemePicker {
            selected: new_selected,
            original,
        };
        Ok(())
    }

    /// Keys inside the Notes view popup. Moving the selection previews the view immediately, and
    /// nothing is saved until `Enter` or one of the letters picks a view.
    fn notes_picker_key(
        &mut self,
        key: KeyEvent,
        selected: NotesView,
        original: NotesView,
    ) -> Result<()> {
        // First sort the keys into "keep this view", "move there" and "cancel". The `match`
        // gives back the view to keep, if there is one; the other arms are done and return.
        let keep = match key.code {
            KeyCode::Enter => selected,
            // The first letter of each view picks it in one press.
            KeyCode::Char('o') => NotesView::Off,
            KeyCode::Char('i') => NotesView::Inline,
            KeyCode::Char('d') => NotesView::Detail,
            KeyCode::Up | KeyCode::Char('k') => {
                self.preview_notes_view(selected.previous(), original);
                return Ok(());
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.preview_notes_view(selected.next(), original);
                return Ok(());
            }
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('V') => {
                // Cancel: put the original view back.
                self.notes_view = original;
                self.overlay = Overlay::None;
                return Ok(());
            }
            _ => return Ok(()),
        };
        // Save before closing: if saving fails, the popup stays open and `Esc` still works.
        self.save_notes_view(keep)?;
        self.overlay = Overlay::None;
        Ok(())
    }

    /// Shows a view behind the open popup without saving it. `original` is passed along
    /// unchanged, so `Esc` can still go back to it.
    fn preview_notes_view(&mut self, selected: NotesView, original: NotesView) {
        self.notes_view = selected;
        self.overlay = Overlay::NotesPicker { selected, original };
    }

    /// Switches to a notes view, saves it and says so in the status line. `N` and the popup both
    /// end here, so they always do the same thing.
    fn save_notes_view(&mut self, view: NotesView) -> Result<()> {
        self.db
            .set_setting(settings_keys::NOTES_VIEW, view.as_str())?;
        self.notes_view = view;
        self.set_status(view.status_text());
        Ok(())
    }

    /// Writes the add/edit form's result to the database and selects the saved item.
    fn save_form(&mut self, data: FormData) -> Result<()> {
        let now = Utc::now();
        let id = match &data.editing {
            Some(id) => {
                // Load the stored item, overwrite the editable fields, save.
                let mut item = self
                    .db
                    .get_item(id)?
                    .ok_or_else(|| anyhow::anyhow!("that item no longer exists"))?;
                data.apply_to(&mut item);
                self.db.update_item(&mut item, now)?;
                self.set_status(format!("Saved \"{}\"", item.title));
                item.id
            }
            None => {
                let mut item = Item::new(data.kind, data.title.clone(), now);
                data.apply_to(&mut item);
                self.db.insert_item(&item)?;
                self.set_status(format!("Added \"{}\"", item.title));
                item.id
            }
        };
        self.refresh()?;
        self.select_id(&id);
        Ok(())
    }

    /// Completes the selected task. A repeating task gets a new instance with the next due
    /// date, which is then selected so you can see it appear. On an event, stops or resumes
    /// its daily reminders instead (see [`App::toggle_event_reminders`]).
    fn complete_selected(&mut self) -> Result<()> {
        let Some(item) = self.selected_item() else {
            return Ok(());
        };
        if item.kind == Kind::Event {
            // `clone()` because `item` borrows `self`, and the toggle needs `self` mutably.
            let event = item.clone();
            return self.toggle_event_reminders(&event);
        }
        let (id, title) = (item.id.clone(), item.title.clone());
        let next = self.db.complete_task(&id, local_now(), Utc::now())?;
        self.refresh()?;
        match next {
            Some(next) => {
                let mut due = next
                    .date
                    .map(|d| d.format("%a %b %d").to_string())
                    .unwrap_or_default();
                if let Some(time) = next.due_time {
                    due.push(' ');
                    due.push_str(&zerohour_core::clock::format_time(time, self.time_format));
                }
                self.select_id(&next.id);
                self.set_status(format!("Done: \"{title}\". Next one due {due} · u undo"));
            }
            None => self.set_status(format!("Done: \"{title}\" · u undo")),
        }
        // Set after the message: `set_status` clears any older offer.
        self.undo_offer = Some(UndoOffer::Complete { id, title });
        Ok(())
    }

    /// The `u` key: takes back the Done or delete the status line offered (`offer`, moved out
    /// of [`App::undo_offer`] by the key handler), through core's `undo_complete` /
    /// `undo_delete`, and selects the item again. Core refuses once the change has synced
    /// (sync would bring it back) or the item changed since; the status line says so and
    /// nothing changes.
    fn undo(&mut self, offer: Option<UndoOffer>) -> Result<()> {
        let Some(offer) = offer else {
            self.set_status("Nothing to undo");
            return Ok(());
        };
        // Pattern matching on the offer gives each case's fields by name.
        let (outcome, id, done) = match offer {
            UndoOffer::Delete { id, title } => (
                self.db.undo_delete(&id, Utc::now())?,
                id,
                format!("Restored \"{title}\""),
            ),
            UndoOffer::Complete { id, title } => (
                self.db.undo_complete(&id, Utc::now())?,
                id,
                format!("Reopened \"{title}\""),
            ),
        };
        self.refresh()?;
        match outcome {
            UndoOutcome::Undone => {
                self.select_id(&id);
                self.set_status(done);
            }
            UndoOutcome::AlreadySynced => self.set_status("Already synced: can't undo"),
            UndoOutcome::ChangedSince => self.set_status("Changed since: nothing to undo"),
        }
        Ok(())
    }

    /// `Space` on an event: stops its daily reminders for the current range (the running
    /// one, or the next one: "skip this year"), or resumes them if they were stopped. An
    /// event without an end date has no daily reminders, so the status line says how to set
    /// them up.
    ///
    /// On the last day of a repeating event's range the status line also offers "keep or
    /// remove": keeping needs nothing (next year's range comes by itself), and `d` removes it.
    fn toggle_event_reminders(&mut self, event: &Item) -> Result<()> {
        let today = self.today;
        // `let ... else`: only an event with a range goes on; otherwise explain and stop.
        let Some(range) = event_range(event, today) else {
            self.set_status(
                "Events count down on their own. For daily reminders, give it an end date (e).",
            );
            return Ok(());
        };
        let title = &event.title;
        if reminders_stopped(event, today) {
            self.db.resume_event_reminders(&event.id, Utc::now())?;
            self.set_status(format!("Daily reminders back on for \"{title}\""));
        } else {
            self.db.stop_event_reminders(&event.id, today, Utc::now())?;
            // What "until" means depends on the repeat: a one-off event has no next time.
            let until = if event.repeat.is_repeating() {
                // The range after this one: the one current the day after this one ends.
                let next = event_range(event, add_days(range.end, 1))
                    .map(|next| next.start.format("%b %d %Y").to_string());
                format!("until next time ({})", next.unwrap_or_default())
            } else {
                "(it doesn't repeat)".to_string()
            };
            let mut text = format!("Stopped daily reminders for \"{title}\" {until}. Space: undo");
            if today == range.end && event.repeat.is_repeating() {
                // The last day of the range: the "keep or remove?" moment.
                text.push_str(" · keep it, or d to remove it");
            }
            self.set_status(text);
        }
        let id = event.id.clone();
        self.refresh()?;
        self.select_id(&id);
        Ok(())
    }

    /// Opens the sync settings popup and asks the worker where passwords are stored.
    #[cfg(feature = "sync")]
    fn open_sync_settings(&mut self) {
        if self.sync.db_path.is_none() {
            self.set_status("Sync is off in demo mode, so sample data never reaches your server.");
            return;
        }
        self.overlay = Overlay::SyncSettings(SyncForm::new(&self.sync.settings));
        self.sync.test_result = None;
        let settings = self.sync.settings.clone();
        self.sync.start(Job::Probe, settings);
    }

    /// The `r` key: start a sync now (in the background), or say why not.
    #[cfg(feature = "sync")]
    fn sync_now(&mut self) {
        if self.sync.db_path.is_none() {
            self.set_status("Sync is off in demo mode, so sample data never reaches your server.");
        } else if !self.sync.settings.enabled {
            self.set_status("Sync is switched off. Press c to set it up.");
        } else if self.sync.busy() {
            self.set_status("Already syncing…");
        } else {
            let settings = self.sync.settings.clone();
            self.sync.start(Job::Sync, settings);
            self.announce_sync = true;
            self.set_status("Syncing…");
        }
    }

    /// Acts on what the user did in the sync settings popup.
    #[cfg(feature = "sync")]
    fn sync_form_outcome(&mut self, outcome: SyncFormOutcome) -> Result<()> {
        match outcome {
            SyncFormOutcome::Continue => {}
            SyncFormOutcome::Close => self.overlay = Overlay::None,
            SyncFormOutcome::Save { settings, password } => {
                if self.sync.busy() {
                    self.sync_form_message(
                        "A sync job is still running; try again in a moment.",
                        true,
                    );
                    return Ok(());
                }
                settings.save(&self.db)?;
                self.sync.settings_changed(settings.clone(), &self.db)?;
                if !settings.enabled {
                    // Switching off also clears the header indicator (`SyncUi::visible`).
                    self.sync_form_message(
                        "Saved. Sync is off: this device stays local-only.",
                        false,
                    );
                }
                if password.is_some() || settings.enabled {
                    if settings.enabled {
                        self.sync_form_message("Saved. Syncing…", false);
                        self.announce_sync = true;
                    }
                    let then_sync = settings.enabled;
                    self.sync.start(
                        Job::Save {
                            password,
                            then_sync,
                        },
                        settings,
                    );
                }
            }
            SyncFormOutcome::Test { settings, password } => {
                self.sync.test_result = None;
                if !self.sync.start(Job::Test { password }, settings) {
                    self.sync_form_message(
                        "A sync job is still running; try again in a moment.",
                        true,
                    );
                } else {
                    self.sync_form_message("Testing…", false);
                }
            }
            SyncFormOutcome::Reset => {
                if self.sync.busy() {
                    self.sync_form_message("A sync is running; reset when it's done.", true);
                    return Ok(());
                }
                self.db.clear_sync_state()?;
                self.sync.synced_docs = 0;
                self.sync_form_message(
                    "Sync state reset. Your data is untouched; the next sync re-checks everything.",
                    false,
                );
            }
        }
        Ok(())
    }

    /// Shows a message inside the sync settings popup, if it's open.
    #[cfg(feature = "sync")]
    fn sync_form_message(&mut self, text: &str, is_error: bool) {
        if let Overlay::SyncSettings(form) = &mut self.overlay {
            form.message = Some((text.to_string(), is_error));
        }
    }

    /// Reads results from the background sync worker and reacts to them.
    #[cfg(feature = "sync")]
    fn poll_sync(&mut self) -> Result<()> {
        for message in self.sync.poll() {
            match message {
                WorkerMsg::Synced(Ok(report)) => {
                    // Other devices' changes are in the file now; show them.
                    self.refresh()?;
                    self.sync.synced_docs = self.db.synced_doc_count()?;
                    let skew = report.clock_skew_secs.map(|s| {
                        format!(
                            " ⚠ This clock is {} min off the server's; fix it so the newest edit wins.",
                            (s.abs() + 59) / 60
                        )
                    });
                    if self.announce_sync || skew.is_some() {
                        self.set_status(format!(
                            "Synced: {} in, {} out.{}",
                            report.pulled,
                            report.pushed,
                            skew.unwrap_or_default()
                        ));
                    }
                    if report.skipped_newer > 0 {
                        self.set_error(anyhow::anyhow!(
                            "{} synced item(s) need a newer zerohour; update this device.",
                            report.skipped_newer
                        ));
                    }
                    self.sync_form_message("Saved and synced.", false);
                    self.announce_sync = false;
                }
                WorkerMsg::Synced(Err(error)) => {
                    // Shown in the header too; the status line says why.
                    let text = format!("Sync: {error}");
                    self.sync_form_message(&text, !error.is_offline());
                    if error.is_offline() {
                        self.set_status(text);
                    } else {
                        self.set_error(anyhow::anyhow!(text));
                    }
                    self.announce_sync = false;
                }
                WorkerMsg::PasswordSaved => self.sync_form_message("Password saved.", false),
                WorkerMsg::Failed(text) => self.sync_form_message(&text, true),
                // The result itself is stored in `self.sync.test_result`, which the popup draws;
                // clear the "Testing…" message so it doesn't cover the result.
                WorkerMsg::Tested(_) => {
                    if let Overlay::SyncSettings(form) = &mut self.overlay {
                        form.message = None;
                    }
                }
                // Only updates `self.sync`, which the popup draws from directly.
                WorkerMsg::Storage { .. } => {}
            }
        }
        Ok(())
    }

    /// Changes and saves the icon mode.
    fn set_icon_mode(&mut self, mode: IconMode) -> Result<()> {
        self.icon_mode = mode;
        self.db
            .set_setting(settings_keys::ICON_MODE, mode.as_str())?;
        Ok(())
    }

    /// The display settings the add/edit form needs.
    fn form_prefs(&self) -> FormPrefs {
        FormPrefs {
            week_start: self.week_start,
            time_format: self.time_format,
        }
    }

    /// Total rows on the main screen (tasks + events).
    pub fn row_count(&self) -> usize {
        self.tasks.len() + self.events.len()
    }

    /// The item under the selection, if there are any rows.
    pub fn selected_item(&self) -> Option<&Item> {
        if self.selected < self.tasks.len() {
            self.tasks.get(self.selected)
        } else {
            self.events
                .get(self.selected - self.tasks.len())
                .map(|row| &row.item)
        }
    }

    /// Moves the selection onto the item with this id (if it's visible).
    fn select_id(&mut self, id: &str) {
        let position = self.tasks.iter().position(|t| t.id == id).or_else(|| {
            self.events
                .iter()
                .position(|e| e.item.id == id)
                .map(|p| p + self.tasks.len())
        });
        if let Some(p) = position {
            self.selected = p;
        }
        self.clamp_selection();
    }

    /// Keeps `selected` within the list (e.g. after the last row was deleted).
    fn clamp_selection(&mut self) {
        self.selected = self.selected.min(self.row_count().saturating_sub(1));
    }

    /// Shows a normal status message. `impl Into<String>` accepts both `&str` and `String`.
    /// A new message also ends any offer to undo (only the message on screen can offer one).
    fn set_status(&mut self, text: impl Into<String>) {
        self.undo_offer = None;
        self.status = Some(Status {
            text: text.into(),
            is_error: false,
        });
    }

    /// Shows an error as a status message. `{:#}` prints the error with its causes.
    fn set_error(&mut self, error: impl Into<anyhow::Error>) {
        self.undo_offer = None;
        self.status = Some(Status {
            text: format!("Error: {:#}", error.into()),
            is_error: true,
        });
    }
}

/// Today's date in the computer's local time zone.
pub fn local_today() -> NaiveDate {
    local_now().date()
}

/// The local date and time ("wall-clock" time, no time zone attached).
///
/// This is the ONE place the TUI asks the clock for the local time; everything in core
/// receives it as a parameter.
pub fn local_now() -> NaiveDateTime {
    Local::now().naive_local()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// An app on `today` with the yearly Dec 1–24 Advent of Cyber event selected (without its
    /// end date if `ranged` is false).
    fn app_with_advent(ranged: bool, today: NaiveDate) -> (App, String) {
        let db = Db::open_in_memory().unwrap();
        db.set_setting(settings_keys::ICON_MODE, "unicode").unwrap();
        let mut event = Item::new(Kind::Event, "Advent of Cyber", Utc::now());
        event.date = NaiveDate::from_ymd_opt(2026, 12, 1);
        event.end_date = NaiveDate::from_ymd_opt(2026, 12, 24).filter(|_| ranged);
        event.repeat = zerohour_core::model::RepeatRule::Yearly;
        db.insert_item(&event).unwrap();
        let mut app = App::new(db, false, None).unwrap();
        app.today = today;
        app.refresh().unwrap();
        app.select_id(&event.id);
        (app, event.id)
    }

    /// The status line's text (empty if there is none).
    fn status(app: &App) -> String {
        app.status
            .as_ref()
            .map(|s| s.text.clone())
            .unwrap_or_default()
    }

    #[test]
    fn notes_view_defaults_to_off_and_round_trips() {
        assert_eq!(NotesView::parse(None), NotesView::Off);
        assert_eq!(NotesView::parse(Some("garbage")), NotesView::Off);
        for view in [NotesView::Off, NotesView::Inline, NotesView::Detail] {
            assert_eq!(NotesView::parse(Some(view.as_str())), view);
            assert_eq!(view.next().next().next(), view, "three presses go around");
            assert_eq!(view.next().previous(), view, "up undoes down");
        }
    }

    #[test]
    fn capital_n_cycles_the_notes_view_and_saves_it() {
        let dec10 = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        let (mut app, _) = app_with_advent(true, dec10);
        assert_eq!(app.notes_view, NotesView::Off);
        for expected in [NotesView::Inline, NotesView::Detail, NotesView::Off] {
            app.handle_key(press(KeyCode::Char('N')));
            assert_eq!(app.notes_view, expected);
            // Saved at once, so the next start opens in the same view.
            let saved = app.db.get_setting(settings_keys::NOTES_VIEW).unwrap();
            assert_eq!(saved.as_deref(), Some(expected.as_str()));
            assert!(status(&app).starts_with(&format!("Notes: {}", expected.as_str())));
        }
    }

    /// An app with `view` saved and the Notes view popup open.
    fn app_with_notes_picker(view: NotesView) -> App {
        let dec10 = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        let (mut app, _) = app_with_advent(true, dec10);
        app.save_notes_view(view).unwrap();
        app.handle_key(press(KeyCode::Char('V')));
        app
    }

    /// The notes view saved in the app's database, as text.
    fn saved_notes_view(app: &App) -> String {
        app.db
            .get_setting(settings_keys::NOTES_VIEW)
            .unwrap()
            .unwrap_or_default()
    }

    #[test]
    fn capital_v_opens_the_notes_popup_on_the_current_view() {
        for view in NotesView::ALL {
            let app = app_with_notes_picker(view);
            // `matches!` checks the shape of a value; the `if` adds a condition on its parts.
            assert!(matches!(
                app.overlay,
                Overlay::NotesPicker { selected, original } if selected == view && original == view
            ));
        }
    }

    #[test]
    fn the_notes_popup_does_not_open_on_the_stats_screen() {
        let dec10 = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        let (mut app, _) = app_with_advent(true, dec10);
        app.handle_key(press(KeyCode::Char('s')));
        app.handle_key(press(KeyCode::Char('V')));
        assert!(matches!(app.overlay, Overlay::None));
    }

    #[test]
    fn moving_in_the_notes_popup_previews_and_enter_saves() {
        let mut app = app_with_notes_picker(NotesView::Off);
        // Down twice, then a third time around to the top, then up around to the bottom.
        for (key, expected) in [
            (KeyCode::Down, NotesView::Inline),
            (KeyCode::Char('j'), NotesView::Detail),
            (KeyCode::Down, NotesView::Off),
            (KeyCode::Up, NotesView::Detail),
            (KeyCode::Char('k'), NotesView::Inline),
        ] {
            app.handle_key(press(key));
            assert_eq!(app.notes_view, expected);
            assert_eq!(saved_notes_view(&app), "off", "a preview isn't saved");
        }
        app.handle_key(press(KeyCode::Enter));
        assert!(matches!(app.overlay, Overlay::None));
        assert_eq!(app.notes_view, NotesView::Inline);
        assert_eq!(saved_notes_view(&app), "inline");
        assert_eq!(status(&app), NotesView::Inline.status_text());
    }

    #[test]
    fn cancelling_the_notes_popup_restores_the_view() {
        for key in [KeyCode::Esc, KeyCode::Char('q'), KeyCode::Char('V')] {
            let mut app = app_with_notes_picker(NotesView::Inline);
            app.handle_key(press(KeyCode::Down));
            assert_eq!(app.notes_view, NotesView::Detail);
            app.handle_key(press(key));
            assert!(matches!(app.overlay, Overlay::None));
            assert_eq!(app.notes_view, NotesView::Inline);
            assert_eq!(saved_notes_view(&app), "inline");
            assert_eq!(status(&app), "", "cancelling says nothing");
        }
    }

    #[test]
    fn letters_in_the_notes_popup_pick_a_view_at_once() {
        for (letter, expected) in [
            ('o', NotesView::Off),
            ('i', NotesView::Inline),
            ('d', NotesView::Detail),
        ] {
            // Whatever the view was before.
            for before in NotesView::ALL {
                let mut app = app_with_notes_picker(before);
                app.handle_key(press(KeyCode::Char(letter)));
                assert!(matches!(app.overlay, Overlay::None));
                assert_eq!(app.notes_view, expected);
                assert_eq!(saved_notes_view(&app), expected.as_str());
                assert_eq!(status(&app), expected.status_text());
            }
        }
    }

    #[test]
    fn other_keys_do_nothing_in_the_notes_popup() {
        let mut app = app_with_notes_picker(NotesView::Off);
        // `N` cycles only while the popup is closed; `x` must not reach the list behind it.
        for key in ['N', 'x'] {
            app.handle_key(press(KeyCode::Char(key)));
            assert!(matches!(app.overlay, Overlay::NotesPicker { .. }));
            assert_eq!(app.notes_view, NotesView::Off);
        }
    }

    #[test]
    fn space_on_an_event_stops_then_resumes_its_daily_reminders() {
        let dec10 = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        let (mut app, id) = app_with_advent(true, dec10);
        app.handle_key(press(KeyCode::Char(' ')));
        let stopped = app.db.get_item(&id).unwrap().unwrap();
        assert_eq!(
            stopped.reminders_stopped_for,
            NaiveDate::from_ymd_opt(2026, 12, 1)
        );
        assert_eq!(
            status(&app),
            "Stopped daily reminders for \"Advent of Cyber\" until next time (Dec 01 2027). \
             Space: undo"
        );
        // Still selected, so a second Space undoes it.
        app.handle_key(press(KeyCode::Char('x')));
        assert_eq!(
            app.db.get_item(&id).unwrap().unwrap().reminders_stopped_for,
            None
        );
        assert_eq!(
            status(&app),
            "Daily reminders back on for \"Advent of Cyber\""
        );
    }

    #[test]
    fn on_the_last_day_space_also_offers_keep_or_remove() {
        let dec24 = NaiveDate::from_ymd_opt(2026, 12, 24).unwrap();
        let (mut app, id) = app_with_advent(true, dec24);
        app.handle_key(press(KeyCode::Char(' ')));
        assert!(status(&app).ends_with("· keep it, or d to remove it"));
        // `d` is the existing delete, with its confirmation.
        app.handle_key(press(KeyCode::Char('d')));
        assert!(matches!(app.overlay, Overlay::ConfirmDelete { .. }));
        app.handle_key(press(KeyCode::Char('y')));
        assert!(app.db.get_item(&id).unwrap().unwrap().deleted);
    }

    #[test]
    fn space_on_an_event_without_an_end_date_explains_how() {
        let dec10 = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        let (mut app, id) = app_with_advent(false, dec10);
        app.handle_key(press(KeyCode::Char(' ')));
        assert_eq!(
            status(&app),
            "Events count down on their own. For daily reminders, give it an end date (e)."
        );
        let item = app.db.get_item(&id).unwrap().unwrap();
        assert_eq!(item.reminders_stopped_for, None, "nothing written");
    }

    /// `n` opens the Reminders popup, and each change is in the database straight away,
    /// without a separate "save".
    #[test]
    fn the_reminders_popup_saves_each_change_at_once() {
        let db = Db::open_in_memory().unwrap();
        // Skip the first-run icon question so keys reach the main screen.
        db.set_setting(settings_keys::ICON_MODE, "unicode").unwrap();
        let mut app = App::new(db, false, None).unwrap();
        app.handle_key(press(KeyCode::Char('n')));
        assert!(matches!(app.overlay, Overlay::Reminders(_)));
        app.handle_key(press(KeyCode::Char(' '))); // Reminders on
        app.handle_key(press(KeyCode::Down));
        app.handle_key(press(KeyCode::Right)); // Early: 5 min
        let saved = ReminderSettings::load(&app.db).unwrap();
        assert!(saved.enabled);
        assert_eq!(saved.lead_minutes, 5);
        app.handle_key(press(KeyCode::Esc));
        assert!(matches!(app.overlay, Overlay::None));
        assert!(ReminderSettings::load(&app.db).unwrap().enabled);
    }

    // ---- u: undo the last Done or delete ----------------------------------------------

    /// An app with one weekly task ("water plants", due today) selected.
    fn app_with_weekly_task() -> (App, String) {
        let db = Db::open_in_memory().unwrap();
        db.set_setting(settings_keys::ICON_MODE, "unicode").unwrap();
        let mut task = Item::new(Kind::Task, "water plants", Utc::now());
        task.date = Some(local_today());
        task.repeat = zerohour_core::model::RepeatRule::Weekly;
        db.insert_item(&task).unwrap();
        let mut app = App::new(db, false, None).unwrap();
        app.refresh().unwrap();
        app.select_id(&task.id);
        (app, task.id)
    }

    #[test]
    fn u_undoes_a_done_including_the_next_instance_and_the_log() {
        let (mut app, id) = app_with_weekly_task();
        app.handle_key(press(KeyCode::Char(' ')));
        assert!(status(&app).ends_with(" · u undo"), "{}", status(&app));
        assert_eq!(app.db.list_completions().unwrap().len(), 1);
        assert_eq!(
            app.db.list_items().unwrap().len(),
            2,
            "task and next instance"
        );

        app.handle_key(press(KeyCode::Char('u')));
        assert_eq!(status(&app), "Reopened \"water plants\"");
        assert!(app.db.list_completions().unwrap().is_empty());
        let items = app.db.list_items().unwrap();
        assert_eq!(items.len(), 1);
        assert!(!items[0].is_completed());
        assert_eq!(app.selected_item().map(|i| i.id.clone()), Some(id));
    }

    #[test]
    fn u_undoes_a_delete() {
        let (mut app, id) = app_with_weekly_task();
        app.handle_key(press(KeyCode::Char('d')));
        app.handle_key(press(KeyCode::Char('y')));
        assert_eq!(status(&app), "Deleted \"water plants\" · u undo");
        assert!(app.tasks.is_empty());

        app.handle_key(press(KeyCode::Char('u')));
        assert_eq!(status(&app), "Restored \"water plants\"");
        assert!(!app.db.get_item(&id).unwrap().unwrap().deleted);
        assert_eq!(app.tasks.len(), 1);
    }

    #[test]
    fn the_offer_ends_with_the_next_key() {
        let (mut app, _) = app_with_weekly_task();
        app.handle_key(press(KeyCode::Char(' ')));
        app.handle_key(press(KeyCode::Char('j'))); // any other action
        app.handle_key(press(KeyCode::Char('u')));
        assert_eq!(status(&app), "Nothing to undo");
        assert_eq!(app.db.list_completions().unwrap().len(), 1, "still done");
    }

    #[test]
    fn u_with_nothing_done_says_so() {
        let (mut app, _) = app_with_weekly_task();
        app.handle_key(press(KeyCode::Char('u')));
        assert_eq!(status(&app), "Nothing to undo");
    }
}

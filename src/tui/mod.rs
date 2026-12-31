//! Local terminal history browser and project management interface.
mod customize;
mod l10n;
mod preferences;
mod setup;
#[cfg(test)]
mod tests;
mod view;
#[cfg(windows)]
mod windows;

use crate::{
    Result, WhyChangedError, platform,
    storage::{HistoryRow, Storage, StoredExecution},
};
use crossterm::{
    cursor::{Hide, Show},
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use customize::{Draft, Field, Picker, Settings, language_at};
use l10n::Locale;
use preferences::{Preferences, Theme};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::{
    io::{self, IsTerminal},
    sync::atomic::Ordering,
    time::Duration,
};

#[cfg(unix)]
#[derive(Default)]
struct SignalHandlers(Vec<signal_hook::SigId>);

#[cfg(unix)]
impl Drop for SignalHandlers {
    fn drop(&mut self) {
        for id in self.0.drain(..) {
            signal_hook::low_level::unregister(id);
        }
    }
}

struct Screen;
impl Drop for Screen {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), Show, LeaveAlternateScreen);
        let _ = terminal::disable_raw_mode();
    }
}

pub(super) fn run() -> Result<i32> {
    if !io::stdin().is_terminal()
        || !io::stdout().is_terminal()
        || std::env::var_os("TERM").is_some_and(|term| term == "dumb")
    {
        return Err(WhyChangedError::Message(
            Locale::default().text("terminal_required").into(),
        ));
    }
    #[cfg(unix)]
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    #[cfg(unix)]
    let mut handlers = SignalHandlers::default();
    #[cfg(unix)]
    for signal in [libc::SIGINT, libc::SIGHUP, libc::SIGTERM, libc::SIGQUIT] {
        handlers
            .0
            .push(signal_hook::flag::register(signal, stop.clone())?);
    }
    #[cfg(windows)]
    let _console = windows::Console::capture()?;
    #[cfg(windows)]
    let stop = &windows::INTERRUPTED;
    #[cfg(not(any(unix, windows)))]
    let stop = std::sync::atomic::AtomicBool::new(false);
    terminal::enable_raw_mode()?;
    // Scope guard also runs during unwinding and partial setup failures.
    let _screen = Screen;
    execute!(io::stdout(), EnterAlternateScreen, Hide)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let data_dir = platform::data_dir().ok();
    let preference = data_dir
        .as_ref()
        .map(|dir| dir.join("tui-preferences.json"));
    let prefs = data_dir
        .as_ref()
        .map(|dir| {
            Preferences::load(
                &dir.join("tui-preferences.json"),
                &dir.join("tui-language"),
                &dir.join("tui-beta"),
            )
        })
        .unwrap_or_default();
    let choice = prefs.locale();
    let mut app = App {
        preference,
        locale: choice.unwrap_or_else(Locale::system),
        theme: prefs.theme(),
        language_choice: Locale::all()
            .position(|locale| Some(locale) == choice)
            .map_or(0, |i| i + 1),
        ..App::default()
    };
    if !prefs.has_beta_acknowledgement() {
        let mut setup = setup::Setup::new(app.customization());
        loop {
            let mut usable = false;
            terminal.draw(|frame| {
                usable = view::draw_setup(frame, &mut setup);
            })?;
            if stop.load(Ordering::Relaxed) {
                return Ok(130);
            }
            if !event::poll(Duration::from_millis(200))? {
                continue;
            }
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Release {
                    continue;
                }
                if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                    return Ok(130);
                }
                if stop.load(Ordering::Relaxed) {
                    return Ok(130);
                }
                match setup.key(key.code, usable, &mut app) {
                    setup::Action::Exit => return Ok(0),
                    setup::Action::Done => break,
                    setup::Action::Wait => {}
                }
            }
        }
    }
    terminal.draw(|frame| frame.render_widget(app.locale.text("loading"), frame.area()))?;
    app.reload();
    loop {
        terminal.draw(|frame| view::draw(frame, &mut app))?;
        loop {
            if stop.load(Ordering::Relaxed) {
                return Ok(130);
            }
            if event::poll(Duration::from_millis(200))? {
                break;
            }
        }
        match event::read()? {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                    return Ok(130);
                }
                if !app.key(key.code) {
                    return Ok(0);
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum BetaAction {
    Wait,
    Exit,
    Accept,
}

fn beta_key(key: KeyCode, usable: bool, continue_selected: &mut bool) -> BetaAction {
    match key {
        KeyCode::Esc => BetaAction::Exit,
        KeyCode::Enter if usable && !*continue_selected => BetaAction::Exit,
        KeyCode::Enter if usable => BetaAction::Accept,
        KeyCode::Left
        | KeyCode::Right
        | KeyCode::Up
        | KeyCode::Down
        | KeyCode::Tab
        | KeyCode::BackTab
        | KeyCode::Char('j' | 'k')
            if usable =>
        {
            *continue_selected = !*continue_selected;
            BetaAction::Wait
        }
        _ => BetaAction::Wait,
    }
}

fn beta_accepted(path: &std::path::Path) -> bool {
    std::fs::read(path).is_ok_and(|value| value == b"accepted-v1\n")
}

#[cfg(test)]
fn save_beta_acceptance(path: &std::path::Path) -> io::Result<()> {
    use std::io::Write;
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    platform::secure_dir(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(b"accepted-v1\n")?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Page {
    #[default]
    Overview,
    History,
    Timeline,
    Projects,
    Snapshot,
    Compare,
    Help,
    Language,
    Theme,
    SaveError,
    Settings,
    ProjectConfirm,
    ProjectError,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProjectAction {
    Deinit,
    Forget,
}

#[derive(Clone, Debug)]
struct PendingProjectAction {
    action: ProjectAction,
    id: String,
    root: std::path::PathBuf,
    confirmation: String,
}

#[derive(Default)]
struct App {
    db: Option<Storage>,
    projects: Vec<(String, String)>,
    project: usize,
    rows: Vec<HistoryRow>,
    visible: Vec<usize>,
    selected: usize,
    project_cursor: usize,
    page: Page,
    previous: Page,
    help_from: Page,
    help_scroll: usize,
    query: String,
    editing: bool,
    failures: bool,
    pinned: Option<i64>,
    detail: Option<StoredExecution>,
    baseline: Option<StoredExecution>,
    message: String,
    history_unavailable: bool,
    scroll: usize,
    height: usize,
    too_small: bool,
    passed: usize,
    peak: u64,
    theme: Theme,
    theme_saved: Theme,
    theme_cursor: usize,
    theme_from: Page,
    save_from: Page,
    dirty_language: bool,
    dirty_theme: bool,
    locale: Locale,
    preference: Option<std::path::PathBuf>,
    language_choice: usize,
    language_cursor: usize,
    language_from: Page,
    settings: Settings,
    settings_from: Page,
    pending_project_action: Option<PendingProjectAction>,
    project_error: String,
}

impl App {
    fn save_preferences(&mut self) -> io::Result<()> {
        let draft = self.customization();
        self.persist_customization(draft, false, false)?;
        self.dirty_language = false;
        self.dirty_theme = false;
        Ok(())
    }

    fn customization(&self) -> Draft {
        Draft {
            language: self.language_choice,
            theme: self.theme,
        }
    }

    fn apply_customization(&mut self, draft: Draft) {
        self.language_choice = draft.language;
        self.locale = draft.locale();
        self.theme = draft.theme;
    }

    fn persist_customization(
        &self,
        draft: Draft,
        save_both: bool,
        acknowledge_beta: bool,
    ) -> io::Result<()> {
        let path = self
            .preference
            .as_deref()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let _lock = Preferences::lock(path)?;
        let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let mut prefs = Preferences::load(path, &dir.join("tui-language"), &dir.join("tui-beta"));
        let write_all = save_both || (!self.dirty_language && !self.dirty_theme);
        if write_all || self.dirty_language {
            prefs.language = language_at(draft.language).map(|l| l.language().code.to_owned());
        }
        if write_all || self.dirty_theme {
            prefs.theme = Some(serde_json::Value::String(
                draft.theme.name().to_ascii_lowercase(),
            ));
        }
        if acknowledge_beta {
            prefs.acknowledge_beta();
        }
        prefs.save(path)
    }
    fn save_or_prompt(&mut self, return_page: Page) {
        if self.save_preferences().is_err() {
            self.save_from = return_page;
            self.page = Page::SaveError;
        } else {
            self.page = return_page;
        }
    }
    fn reload(&mut self) -> bool {
        let cursor = self.project_cursor;
        let cursor_id = self.projects.get(cursor).map(|project| project.0.clone());
        let dir = self
            .db
            .as_ref()
            .map(|db| db.data_dir().to_owned())
            .or_else(|| platform::data_dir().ok());
        let refreshed = self.reload_from(dir.map_or_else(
            || {
                Err(WhyChangedError::Message(
                    "history directory unavailable".into(),
                ))
            },
            |dir| Storage::browse(&dir),
        ));
        if refreshed {
            self.project_cursor = cursor_id
                .and_then(|id| self.projects.iter().position(|project| project.0 == id))
                .unwrap_or_else(|| cursor.min(self.projects.len().saturating_sub(1)));
        }
        refreshed
    }

    fn reload_from(&mut self, db: Result<Option<Storage>>) -> bool {
        let id = self.projects.get(self.project).map(|p| p.0.clone());
        let mut fresh = Self {
            theme: self.theme,
            dirty_language: self.dirty_language,
            dirty_theme: self.dirty_theme,
            locale: self.locale,
            preference: self.preference.clone(),
            language_choice: self.language_choice,
            ..Self::default()
        };
        if db.and_then(|db| fresh.load(db, id)).is_err() {
            // Keep a usable previous view on refresh. On first open, the
            // project list can still be used even if one history is corrupt.
            if self.db.is_none() && fresh.db.is_some() {
                fresh.page = Page::Projects;
                *self = fresh;
            }
            self.history_unavailable = true;
            self.message = self.locale.text("read_error").into();
            return false;
        }
        fresh.restore_context(self);
        *self = fresh;
        true
    }

    fn restore_context(&mut self, previous: &Self) {
        let Some((id, _)) = self.projects.get(self.project) else {
            return;
        };
        if previous
            .projects
            .get(previous.project)
            .is_none_or(|p| &p.0 != id)
        {
            return;
        }
        self.page = match previous.page {
            Page::History | Page::Overview | Page::Timeline => previous.page,
            _ => previous.previous,
        };
        self.query.clone_from(&previous.query);
        self.failures = previous.failures;
        self.filter();
        if let Some(run) = previous.current() {
            self.selected = self
                .visible
                .iter()
                .position(|&i| self.rows[i].id == run.id)
                .unwrap_or(0);
        }
        self.pinned = previous
            .pinned
            .filter(|id| self.rows.iter().any(|r| r.id == *id));
        if previous.pinned != self.pinned {
            self.message = self.locale.text("pin_cleared").into();
        }
    }

    fn load(&mut self, db: Option<Storage>, id: Option<String>) -> Result<()> {
        let Some(db) = db else {
            return Ok(());
        };
        self.projects = db.history_projects()?;
        self.db = Some(db);
        if !self.projects.is_empty() {
            let index = self
                .projects
                .iter()
                .position(|p| Some(&p.0) == id.as_ref())
                .unwrap_or(0);
            self.select_project(index)?;
        }
        Ok(())
    }

    fn select_project(&mut self, index: usize) -> Result<()> {
        self.rows = self
            .db
            .as_ref()
            .unwrap()
            .history_rows(&self.projects[index].0)?;
        self.project = index;
        self.page = Page::Overview;
        self.pinned = None;
        self.detail = None;
        self.baseline = None;
        self.clear_filter();
        Ok(())
    }

    fn clear_filter(&mut self) {
        self.query.clear();
        self.failures = false;
        self.filter();
    }

    fn filter(&mut self) {
        let q = self.query.to_lowercase();
        self.visible = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                (!self.failures || r.exit != Some(0))
                    && (q.is_empty()
                        || r.command.to_lowercase().contains(&q)
                        || format!("#{}", r.id).contains(&q))
            })
            .map(|(i, _)| i)
            .collect();
        // Recompute aggregates only when the visible set changes, not on
        // every cursor movement or resize.
        self.passed = 0;
        self.peak = 1;
        for &i in &self.visible {
            self.passed += usize::from(self.rows[i].exit == Some(0));
            self.peak = self.peak.max(self.rows[i].duration);
        }
        self.selected = 0;
    }

    fn current(&self) -> Option<&HistoryRow> {
        self.visible.get(self.selected).map(|&i| &self.rows[i])
    }

    fn selected_project_root(&self) -> Option<(&str, &str)> {
        self.projects
            .get(self.project_cursor)
            .map(|(id, root)| (id.as_str(), root.as_str()))
    }

    fn begin_project_action(&mut self, action: ProjectAction) {
        let Some((id, root)) = self.selected_project_root() else {
            self.message = self.locale.text("project_missing").into();
            return;
        };
        let id = id.to_owned();
        let root = std::path::PathBuf::from(root);
        let Ok(canonical) = root.canonicalize() else {
            self.message = self.locale.text("project_stale").into();
            return;
        };
        self.scroll = 0;
        self.project_error.clear();
        self.pending_project_action = Some(PendingProjectAction {
            action,
            id,
            root: canonical,
            confirmation: String::new(),
        });
        self.page = Page::ProjectConfirm;
    }

    fn complete_project_action(&mut self) {
        let Some(pending) = self.pending_project_action.take() else {
            self.page = Page::Projects;
            return;
        };
        let target = self.projects.get(self.project_cursor);
        if !target.is_some_and(|(id, root)| {
            id == &pending.id && std::path::Path::new(root) == pending.root
        }) {
            self.message = self.locale.text("project_stale").into();
            self.page = Page::Projects;
            return;
        }
        let result = match pending.action {
            ProjectAction::Deinit => (|| {
                let project = crate::project::forget_exact_root(&pending.root)?;
                if project.id != pending.id {
                    return Err(WhyChangedError::Message("stale project selection".into()));
                }
                crate::project::remove_local_setup(&project.root).map(|_| ())
            })(),
            ProjectAction::Forget => (|| {
                let project = crate::project::forget_exact_root(&pending.root)?;
                if project.id != pending.id {
                    return Err(WhyChangedError::Message("stale project selection".into()));
                }
                let data_dir = self
                    .db
                    .as_ref()
                    .ok_or_else(|| WhyChangedError::Message("history unavailable".into()))?
                    .data_dir()
                    .to_owned();
                let mut db = Storage::open_history(&data_dir)?;
                db.forget_project(&project)
            })(),
        };
        match result {
            Ok(()) => {
                let message = match pending.action {
                    ProjectAction::Deinit => "project_deinitialized",
                    ProjectAction::Forget => "project_forgotten",
                };
                let return_page = self.previous;
                let refreshed = self.reload();
                self.previous = return_page;
                self.page = Page::Projects;
                self.message = self
                    .locale
                    .text(if refreshed {
                        message
                    } else {
                        "project_refresh_error"
                    })
                    .into();
            }
            Err(error) => self.show_project_error(error),
        }
    }

    fn toggle_project_tracking(&mut self) {
        let Some((id, root)) = self.selected_project_root() else {
            self.message = self.locale.text("project_missing").into();
            return;
        };
        let root = std::path::PathBuf::from(root);
        let result = (|| {
            let project = crate::project::forget_exact_root(&root)?;
            if project.id != id {
                return Err(WhyChangedError::Message("stale project selection".into()));
            }
            let enabled = !crate::project::automatic_enabled(&project.root);
            if enabled {
                let discovered = crate::project::discover(&project.root).map_err(|_| {
                    WhyChangedError::Message(
                        self.locale.text("project_error_not_initialized").into(),
                    )
                })?;
                if discovered.id != project.id || discovered.root != project.root {
                    return Err(WhyChangedError::Message(
                        self.locale.text("project_stale").into(),
                    ));
                }
                crate::project::tracking_commands(&project.root)?;
            }
            crate::project::set_automatic(&project.root, enabled)?;
            Ok(enabled)
        })();
        match result {
            Ok(true) => self.message = self.locale.text("tracking_enabled").into(),
            Ok(false) => self.message = self.locale.text("tracking_disabled").into(),
            Err(error) => self.show_project_error(error),
        }
    }

    fn show_project_error(&mut self, error: impl std::fmt::Display) {
        self.previous = Page::Projects;
        self.project_error = crate::diagnostics::sanitize_text(&error.to_string());
        self.message.clear();
        self.page = Page::ProjectError;
    }

    fn inspect(&mut self, compare: bool) -> Result<()> {
        let Some(row) = self.current() else {
            return Ok(());
        };
        let project = &self.projects[self.project].0;
        let db = self.db.as_ref().unwrap();
        let Some(run) = db.execution_by_id(project, row.id)? else {
            self.message = self.locale.text("run_missing").into();
            return Ok(());
        };
        self.baseline = if !compare {
            None
        } else if let Some(id) = self.pinned {
            if id == row.id {
                self.message = self.locale.text("pin_same").into();
                return Ok(());
            }
            let Some(baseline) = db.execution_by_id(project, id)? else {
                self.message = self.locale.text("run_missing").into();
                return Ok(());
            };
            Some(baseline)
        } else {
            db.baseline_for(&run.execution, project)?
        };
        if compare && self.baseline.is_none() {
            self.message = self.locale.text("baseline_missing").into();
            return Ok(());
        }
        self.detail = Some(run);
        if self.page != Page::Snapshot {
            self.previous = self.page
        }
        self.page = if compare {
            Page::Compare
        } else {
            Page::Snapshot
        };
        self.scroll = 0;
        Ok(())
    }

    fn settings_key(&mut self, key: KeyCode) {
        use KeyCode::*;
        if let Some(picker) = &mut self.settings.picker {
            match key {
                Esc => self.settings.picker = None,
                Enter => {
                    picker.select(&mut self.settings.draft);
                    self.settings.picker = None;
                }
                _ => picker.navigate(key, self.height),
            }
            return;
        }

        match key {
            Esc => self.page = self.settings_from,
            Enter => match self.settings.cursor {
                0 | 1 => {
                    let field = if self.settings.cursor == 0 {
                        Field::Language
                    } else {
                        Field::Theme
                    };
                    self.settings.picker = Some(Picker::new(field, self.settings.draft));
                }
                2 => {
                    let draft = self.settings.draft;
                    match self.persist_customization(draft, true, false) {
                        Ok(()) => {
                            self.apply_customization(draft);
                            self.dirty_language = false;
                            self.dirty_theme = false;
                            self.page = self.settings_from;
                        }
                        Err(_) => self.settings.save_failed = true,
                    }
                }
                3 => self.page = self.settings_from,
                _ => self.settings.draft = Draft::default(),
            },
            _ => self.settings.cursor = move_cursor(key, self.settings.cursor, self.height).min(4),
        }
    }

    fn key(&mut self, key: KeyCode) -> bool {
        use KeyCode::*;
        use Page::*;
        if self.page == ProjectConfirm {
            if self.too_small && key != Esc {
                return true;
            }
            match key {
                Esc => {
                    self.pending_project_action = None;
                    self.page = Projects;
                    self.message = self.locale.text("project_cancelled").into();
                }
                Enter => {
                    let matches = self.pending_project_action.as_ref().is_some_and(|pending| {
                        let expected = match pending.action {
                            ProjectAction::Deinit => "deinit",
                            ProjectAction::Forget => "forget",
                        };
                        pending.confirmation == expected
                    });
                    if matches {
                        self.complete_project_action();
                    }
                }
                Backspace => {
                    if let Some(pending) = &mut self.pending_project_action {
                        pending.confirmation.pop();
                    }
                }
                Up | Char('k') => self.scroll = self.scroll.saturating_sub(1),
                Down | Char('j') => self.scroll = self.scroll.saturating_add(1),
                PageUp => self.scroll = self.scroll.saturating_sub(self.height.max(1)),
                PageDown => self.scroll = self.scroll.saturating_add(self.height.max(1)),
                Home => self.scroll = 0,
                End => self.scroll = usize::MAX,
                Char(character) if character.is_ascii_alphanumeric() => {
                    if let Some(pending) = &mut self.pending_project_action
                        && pending.confirmation.len() < 16
                    {
                        pending.confirmation.push(character.to_ascii_lowercase());
                    }
                }
                _ => {}
            }
            return true;
        }
        if self.too_small {
            if self.page == Settings && key == Esc {
                self.settings_key(key);
            } else if self.page == ProjectError && key == Esc {
                self.page = self.previous;
            }
            return key != Char('q');
        }
        if self.editing {
            match key {
                Esc => {
                    self.query.clear();
                    self.editing = false
                }
                Enter => self.editing = false,
                Backspace => {
                    self.query.pop();
                }
                Char(c) if !c.is_control() && self.query.len() < 128 => self.query.push(c),
                _ => return true,
            }
            self.filter();
            return true;
        }
        if self.db.is_some() {
            self.message.clear();
        }
        let list = matches!(self.page, Overview | History | Timeline);
        let step = self.height.max(1);
        match key {
            Char('q') => return false,
            _ if self.page == Settings => self.settings_key(key),
            Esc | Char('l' | 'L') if self.page == Language => self.page = self.language_from,
            Enter if self.page == Language => {
                let choice = language_at(self.language_cursor);
                self.locale = choice.unwrap_or_else(Locale::system);
                self.language_choice = self.language_cursor;
                self.message.clear();
                self.dirty_language = true;
                self.save_or_prompt(self.language_from);
            }
            _ if self.page == Language => {
                self.language_cursor =
                    move_cursor(key, self.language_cursor, step).min(Locale::all().len());
            }
            _ if self.page == SaveError => match key {
                Char('r') | Enter => self.save_or_prompt(self.save_from),
                Char('c') => {
                    self.dirty_language = false;
                    self.dirty_theme = false;
                    self.page = self.save_from;
                }
                Char('e') | Esc => return false,
                _ => {}
            },
            Char('l' | 'L') if self.page != Theme => {
                self.language_from = self.page;
                self.language_cursor = self.language_choice;
                self.page = Language;
            }
            Esc | Char('t') if self.page == Theme => {
                self.theme = self.theme_saved;
                self.page = self.theme_from;
            }
            Enter if self.page == Theme => {
                self.dirty_theme = true;
                self.save_or_prompt(self.theme_from);
            }
            _ if self.page == Theme => {
                self.theme_cursor = move_cursor(key, self.theme_cursor, step)
                    .min(preferences::Theme::ALL.len() - 1);
                self.theme = preferences::Theme::ALL[self.theme_cursor];
            }
            Char('t') => {
                self.theme_from = self.page;
                self.theme_saved = self.theme;
                self.theme_cursor = self.theme.index();
                self.page = Theme;
            }
            Char('s') => {
                self.settings_from = self.page;
                self.settings = customize::Settings {
                    draft: self.customization(),
                    ..Default::default()
                };
                self.page = Settings;
            }
            Esc | Char('?') if self.page == Help => self.page = self.help_from,
            _ if self.page == Help => {
                self.help_scroll = move_cursor(key, self.help_scroll, step);
            }
            Char('?') => {
                self.help_from = self.page;
                self.help_scroll = 0;
                self.page = Help;
            }
            Char('r') => {
                self.reload();
            }
            Esc if !list => {
                self.page = self.previous;
                self.detail = None;
                self.baseline = None;
                self.scroll = 0;
            }
            Esc => self.clear_filter(),
            Char('p') if list => {
                self.previous = self.page;
                self.project_cursor = self.project;
                self.page = Projects;
            }
            Enter if self.page == Projects && !self.projects.is_empty() => {
                if self.select_project(self.project_cursor).is_err() {
                    self.message = self.locale.text("read_error").into()
                }
            }
            Char('e') if self.page == Projects => self.toggle_project_tracking(),
            Char('d') if self.page == Projects => self.begin_project_action(ProjectAction::Deinit),
            Char('x') if self.page == Projects => self.begin_project_action(ProjectAction::Forget),
            Char('1'..='3') | Tab | BackTab | Left | Right if list => {
                let tabs = [Overview, History, Timeline];
                let i = tabs.iter().position(|&p| p == self.page).unwrap();
                self.page = tabs[match key {
                    Char(n) => n as usize - '1' as usize,
                    Left | BackTab => (i + 2) % 3,
                    _ => (i + 1) % 3,
                }];
            }
            Char('/') if list => {
                self.page = History;
                self.editing = true;
            }
            Char('f') if list => {
                self.failures = !self.failures;
                self.filter();
            }
            Char('b') if list => {
                let id = self.current().map(|r| r.id);
                self.pinned = if id == self.pinned { None } else { id };
            }
            Enter | Char('c') if list || self.page == Snapshot => {
                if self.inspect(key == Char('c')).is_err() {
                    self.message = self.locale.text("read_error").into()
                }
            }
            _ => {
                let (cursor, max) = if list && self.rows.is_empty() {
                    (&mut self.scroll, usize::MAX)
                } else if list {
                    (&mut self.selected, self.visible.len().saturating_sub(1))
                } else if self.page == Projects {
                    (
                        &mut self.project_cursor,
                        self.projects.len().saturating_sub(1),
                    )
                } else {
                    (&mut self.scroll, usize::MAX)
                };
                *cursor = move_cursor(key, *cursor, step).min(max);
            }
        }
        true
    }
}

fn move_cursor(key: KeyCode, index: usize, step: usize) -> usize {
    use KeyCode::*;
    match key {
        Up | Char('k') => index.saturating_sub(1),
        Down | Char('j') => index.saturating_add(1),
        PageUp => index.saturating_sub(step),
        PageDown => index.saturating_add(step),
        Home => 0,
        End => usize::MAX,
        _ => index,
    }
}

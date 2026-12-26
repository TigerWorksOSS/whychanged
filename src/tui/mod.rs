//! Read-only terminal history browser. No capture, shell or update paths.
mod l10n;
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
use l10n::Locale;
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
    let preference = l10n::preference_path().ok();
    let choice = preference.as_deref().and_then(l10n::load_preference);
    let mut app = App {
        preference,
        locale: choice.unwrap_or_else(Locale::system),
        language_choice: Locale::all()
            .position(|locale| Some(locale) == choice)
            .map_or(0, |i| i + 1),
        ..App::default()
    };
    let beta_path = platform::data_dir().ok().map(|dir| dir.join("tui-beta"));
    let mut save_failed = false;
    if !beta_path.as_deref().is_some_and(beta_accepted) {
        let mut continue_selected = false;
        loop {
            let mut usable = false;
            terminal.draw(|frame| {
                usable = view::draw_beta(frame, app.locale, continue_selected);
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
                match beta_key(key.code, usable, &mut continue_selected) {
                    BetaAction::Exit => return Ok(0),
                    BetaAction::Accept => {
                        save_failed = beta_path
                            .as_deref()
                            .is_none_or(|path| save_beta_acceptance(path).is_err());
                        break;
                    }
                    BetaAction::Wait => {}
                }
            }
        }
    }
    terminal.draw(|frame| frame.render_widget(app.locale.text("loading"), frame.area()))?;
    app.reload();
    if save_failed {
        app.message = app.locale.text("beta_save_error").into();
    }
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
    theme: usize,
    locale: Locale,
    preference: Option<std::path::PathBuf>,
    language_choice: usize,
    language_cursor: usize,
    language_from: Page,
}

impl App {
    fn reload(&mut self) {
        self.reload_from(platform::data_dir().and_then(|dir| Storage::browse(&dir)));
    }

    fn reload_from(&mut self, db: Result<Option<Storage>>) {
        let id = self.projects.get(self.project).map(|p| p.0.clone());
        let mut fresh = Self {
            theme: self.theme,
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
            return;
        }
        fresh.restore_context(self);
        *self = fresh;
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

    fn key(&mut self, key: KeyCode) -> bool {
        use KeyCode::*;
        use Page::*;
        if self.too_small {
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
            Esc | Char('l' | 'L') if self.page == Language => self.page = self.language_from,
            Enter if self.page == Language => {
                let choice = self
                    .language_cursor
                    .checked_sub(1)
                    .and_then(|i| Locale::all().nth(i));
                self.locale = choice.unwrap_or_else(Locale::system);
                self.language_choice = self.language_cursor;
                self.page = self.language_from;
                self.message.clear();
                if self
                    .preference
                    .as_deref()
                    .is_none_or(|path| l10n::save_preference(path, choice).is_err())
                {
                    self.message = self.locale.text("preference_error").into();
                }
            }
            _ if self.page == Language => {
                self.language_cursor =
                    move_cursor(key, self.language_cursor, step).min(Locale::all().len());
            }
            Char('l' | 'L') => {
                self.language_from = self.page;
                self.language_cursor = self.language_choice;
                self.page = Language;
            }
            Char('t') => {
                self.theme = (self.theme + 1) % 3;
                if self.db.is_some() {
                    self.message = if std::env::var_os("NO_COLOR").is_some() {
                        self.locale.text("no_color").into()
                    } else {
                        self.locale.format(
                            "theme",
                            &[(
                                "name",
                                self.locale.text(["dark", "light", "mono"][self.theme]),
                            )],
                        )
                    }
                }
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
            Char('r') => self.reload(),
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

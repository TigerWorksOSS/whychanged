//! Read-only terminal history browser. No capture, shell or update paths.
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
        return Err(WhyChangedError::Message("tui requires an interactive terminal on stdin and stdout. Use 'whychanged timeline --json' for scripts.".into()));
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
    let mut app = App::default();
    terminal.draw(|frame| frame.render_widget(" Reading local history…", frame.area()))?;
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
    scroll: usize,
    height: usize,
    too_small: bool,
    passed: usize,
    peak: u64,
    theme: usize,
}

// SQLite and serde errors can quote values from a malformed record. Only
// application-authored messages are suitable for display in the browser.
fn safe_error(error: &WhyChangedError) -> &str {
    match error {
        WhyChangedError::Message(message) => message,
        _ => "Cannot read local history. Press r to retry.",
    }
}

impl App {
    fn reload(&mut self) {
        self.reload_from(platform::data_dir().and_then(|dir| Storage::browse(&dir)));
    }

    fn reload_from(&mut self, db: Result<Option<Storage>>) {
        let id = self.projects.get(self.project).map(|p| p.0.clone());
        let mut fresh = Self {
            theme: self.theme,
            ..Self::default()
        };
        if let Err(e) = db.and_then(|db| fresh.load(db, id)) {
            // Keep a usable previous view on refresh. On first open, the
            // project list can still be used even if one history is corrupt.
            if self.db.is_none() && fresh.db.is_some() {
                fresh.page = Page::Projects;
                *self = fresh;
            }
            self.message = safe_error(&e).to_owned();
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
            self.message = "Pinned run no longer listed. Baseline cleared.".into();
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
        let missing = || WhyChangedError::Message("Run unavailable. Press r to refresh.".into());
        let run = db.execution_by_id(project, row.id)?.ok_or_else(missing)?;
        self.baseline = if !compare {
            None
        } else if let Some(id) = self.pinned {
            if id == row.id {
                self.message = "Select another run or press b to unpin.".into();
                return Ok(());
            }
            Some(db.execution_by_id(project, id)?.ok_or_else(missing)?)
        } else {
            db.baseline_for(&run.execution, project)?
        };
        if compare && self.baseline.is_none() {
            self.message =
                "No earlier success for this command here. Pin another run with b.".into();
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
            Char('t') => {
                self.theme = (self.theme + 1) % 3;
                if self.db.is_some() {
                    self.message = if std::env::var_os("NO_COLOR").is_some() {
                        "NO_COLOR · Monochrome".into()
                    } else {
                        format!("Theme: {}", ["Dark", "Light", "Monochrome"][self.theme])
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
                if let Err(e) = self.select_project(self.project_cursor) {
                    self.message = safe_error(&e).to_owned()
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
                if let Err(e) = self.inspect(key == Char('c')) {
                    self.message = safe_error(&e).to_owned()
                }
            }
            _ => {
                let (cursor, max) = if list {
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

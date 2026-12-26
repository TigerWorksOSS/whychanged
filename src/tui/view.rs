use super::{App, Page};
use crate::{
    comparison,
    diagnostics::{format_time, sanitize_text, shorten},
    snapshot::DiagnosticResult,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};

#[derive(Clone, Copy)]
struct Ink {
    accent: Color,
    pass: Color,
    fail: Color,
}
impl Ink {
    fn new(theme: usize) -> Self {
        use Color::*;
        let (accent, pass, fail) = match theme {
            _ if std::env::var_os("NO_COLOR").is_some() => (Reset, Reset, Reset),
            0 => (LightCyan, LightGreen, LightRed),
            1 => (Blue, Green, Red),
            _ => (Reset, Reset, Reset),
        };
        Self { accent, pass, fail }
    }
    fn title(self, text: impl Into<String>) -> Span<'static> {
        Span::raw(text.into()).fg(self.accent).bold()
    }
    fn outcome(self, ok: bool) -> Color {
        if ok { self.pass } else { self.fail }
    }
}

fn duration(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.2} s", ms as f64 / 1000.)
    }
}

fn selected(active: bool) -> Style {
    if active {
        Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
    } else {
        Style::default()
    }
}

fn item_window(cursor: usize, count: usize, height: usize) -> std::ops::Range<usize> {
    let start = cursor
        .saturating_sub(height / 2)
        .min(count.saturating_sub(height));
    start..(start + height).min(count)
}

pub(super) fn draw(frame: &mut Frame, app: &mut App) {
    use Page::*;
    let a = frame.area();
    let ink = Ink::new(app.theme);
    app.too_small = a.width < 36 || a.height < 10;
    if app.too_small {
        frame.render_widget(
            Paragraph::new("Resize to 36 × 10 or larger.  q quit").wrap(Wrap { trim: true }),
            a,
        );
        return;
    }
    let wide = a.width >= 76;
    let w = usize::from(a.width) - 4;
    let project = app
        .projects
        .get(app.project)
        .map(|p| p.1.as_str())
        .unwrap_or("No project");
    let name = std::path::Path::new(project)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(project);
    let mut header = vec![
        ink.title(" WhyChanged "),
        Span::raw(" /  "),
        Span::raw(shorten(name, w.saturating_sub(if wide { 31 } else { 13 }))).bold(),
    ];
    if wide {
        header.push(Span::raw("    LOCAL · READ ONLY"))
    }
    frame.render_widget(Line::from(header), a);
    let mut nav = vec![Span::raw(" ")];
    for (page, title, compact) in [
        (Overview, "1 Overview", "1 Home"),
        (History, "2 History", "2 Runs"),
        (Timeline, "3 Timeline", "3 Time"),
        (Projects, "p Projects", "p Pick"),
    ] {
        nav.push(Span::styled(
            format!(" {} ", if wide { title } else { compact }),
            selected(app.page == page),
        ));
    }
    frame.render_widget(Line::from(nav), Rect::new(0, 1, a.width, 1));
    let title = match app.page {
        Projects => " Project folders ".to_owned(),
        Snapshot => " Recorded snapshot ".into(),
        Compare => " What changed? ".into(),
        Help => " Keyboard guide ".into(),
        _ if app.editing || !app.query.is_empty() => {
            format!(" / {}{} ", app.query, if app.editing { "▏" } else { "" })
        }
        _ if app.failures => " Failed runs ".into(),
        Overview => " Recent activity ".into(),
        History => " Command history ".into(),
        Timeline => " Run duration · newest first ".into(),
    };
    let area = Rect::new(1, 2, a.width - 2, a.height - 4);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(ink.accent))
        .title(ink.title(title));
    let body = block.inner(area);
    frame.render_widget(block, area);
    app.height = body.height as usize;
    let mut lines = Vec::new();
    let mut status = String::new();
    let foot = match app.page {
        Help => {
            for (key, desc) in [
                ("1 2 3 / Tab", "Overview, history, timeline"),
                ("p / Enter", "Choose project"),
                ("↑ ↓ / k j", "Select or scroll"),
                ("PgUp PgDn", "Move one page"),
                ("Home End", "First or last"),
                ("/", "Find command or #ID"),
                ("f", "Toggle failures only"),
                ("Enter", "Inspect snapshot"),
                ("b", "Pin / clear baseline"),
                ("c", "Compare to pin or last matching success"),
                ("r", "Reload local history"),
                ("t", "Dark / light / mono"),
                ("Esc", "Back or clear filters"),
                ("? / q", "Help / quit"),
            ] {
                lines.push(Line::from(vec![
                    ink.title(format!(" {key:<12}")),
                    Span::raw(desc),
                ]))
            }
            if let Some(db) = &app.db {
                lines.push(Line::raw(format!(
                    " Data: {}",
                    sanitize_text(&db.data_dir().to_string_lossy())
                )))
            }
            "↑↓ scroll   Esc back   q quit"
        }
        Projects => {
            for i in item_window(app.project_cursor, app.projects.len(), app.height) {
                lines.push(
                    Line::raw(format!(
                        " {} {}",
                        if i == app.project { "●" } else { " " },
                        path_tail(&app.projects[i].1, w - 4)
                    ))
                    .style(selected(i == app.project_cursor)),
                )
            }
            if lines.is_empty() {
                lines.push(Line::raw(" No projects recorded."))
            }
            "↑↓ choose   Enter open   Esc back"
        }
        Snapshot | Compare => {
            details(app, ink, w, &mut lines);
            if app.page == Snapshot {
                "↑↓ scroll   c compare   Esc back"
            } else {
                "↑↓ scroll   Esc back   ? help"
            }
        }
        _ => {
            let count = app.visible.len();
            if app.db.is_none() && !app.message.is_empty() {
                lines.push(Line::raw(" History unavailable. Press r to retry."));
            } else if app.rows.is_empty() {
                lines.push(Line::raw(" No recorded runs here."));
                lines.push(Line::raw(
                    " Track a command with the CLI, then refresh with r.",
                ));
                lines.push(ink.title(" whychanged run -- cargo test").into());
            } else if count == 0 {
                lines.push(Line::raw(" No matches. Esc clears filters."));
            } else {
                let passed = app.passed;
                if app.page == Overview && app.height >= 6 {
                    lines.push(Line::from(vec![
                        ink.title(format!(" {count} runs ")),
                        Span::raw(format!(" {passed} passed ")).fg(ink.pass),
                        Span::raw(format!(" {} failed", count - passed)).fg(ink.fail),
                    ]));
                    let mut chart = vec![Span::raw(" Latest  ")];
                    for &i in app.visible.iter().take(w.saturating_sub(10)) {
                        let ok = app.rows[i].exit == Some(0);
                        chart.push(Span::raw(if ok { "▪" } else { "×" }).fg(ink.outcome(ok)));
                    }
                    lines.push(Line::from(chart));
                    lines.push(Line::raw(""));
                }
                if wide && app.height - lines.len() >= 3 {
                    let scale = if app.page == Timeline {
                        "Relative time  "
                    } else {
                        ""
                    };
                    lines.push(
                        ink.title(format!(
                            "  Run    State Started (UTC)          Duration  {scale}Command"
                        ))
                        .into(),
                    );
                }
                app.height -= lines.len();
                let peak = app.peak;
                for pos in item_window(app.selected, count, app.height) {
                    let r = &app.rows[app.visible[pos]];
                    let ok = r.exit == Some(0);
                    let mark = if Some(r.id) == app.pinned {
                        "◆"
                    } else if pos == app.selected {
                        "›"
                    } else {
                        " "
                    };
                    let mut row = vec![
                        Span::raw(format!("{mark} #{:<5} ", r.id)),
                        Span::raw(if ok { "PASS " } else { "FAIL " })
                            .fg(ink.outcome(ok))
                            .bold(),
                    ];
                    if wide {
                        row.push(Span::raw(format!(
                            " {}  ",
                            format_time(r.started).trim_end_matches(" UTC")
                        )));
                    }
                    row.push(Span::raw(format!("{:>9}  ", duration(r.duration))));
                    if app.page == Timeline {
                        let size = if wide {
                            14
                        } else if w >= 40 {
                            4
                        } else {
                            1
                        };
                        let bars =
                            ((r.duration as f64 / peak as f64) * size as f64).ceil() as usize;
                        row.push(
                            Span::raw(format!("{:<size$} ", "━".repeat(bars.max(1))))
                                .fg(ink.outcome(ok)),
                        )
                    }
                    row.push(Span::raw(sanitize_text(&r.command)).bold());
                    let mut line = Line::from(row);
                    if pos == app.selected {
                        line.push_span(" ".repeat(w.saturating_sub(line.width())));
                        line = line.style(selected(true));
                    }
                    lines.push(line)
                }
            }
            status = format!(
                "{} / {count}{}{}{}",
                if count > 0 { app.selected + 1 } else { 0 },
                if app.failures { " · Failed only" } else { "" },
                app.pinned
                    .map(|id| format!(" · Pin #{id}"))
                    .unwrap_or_default(),
                if app.rows.len() == 10000 {
                    " · Latest 10,000"
                } else if wide {
                    " · UTC"
                } else {
                    ""
                }
            );
            if app.editing {
                "Enter apply   Esc clear"
            } else if wide {
                "↑↓ move  Enter inspect  / find  f failed  b pin  c compare  ? help  q quit"
            } else {
                "↑↓  Enter view  / find  ? help  q"
            }
        }
    };
    let mut paragraph = Paragraph::new(lines);
    if matches!(app.page, Snapshot | Compare | Help)
        || app.visible.is_empty() && app.page != Projects
    {
        paragraph = paragraph.wrap(Wrap { trim: false });
        let total = paragraph.line_count(body.width);
        let scroll = if app.page == Help {
            &mut app.help_scroll
        } else {
            &mut app.scroll
        };
        *scroll = (*scroll)
            .min(total.saturating_sub(app.height))
            .min(u16::MAX as usize);
        if total > app.height {
            status = format!("Lines {}–{} of {total}", *scroll + 1, *scroll + app.height);
            paragraph = paragraph.scroll((*scroll as u16, 0));
        }
    }
    frame.render_widget(paragraph, body);
    let info = if app.message.is_empty() {
        Span::raw(status)
    } else {
        Span::raw(app.message.clone()).fg(ink.fail)
    };
    frame.render_widget(Line::from(info), Rect::new(2, a.height - 2, a.width - 3, 1));
    frame.render_widget(
        Line::from(ink.title(foot)),
        Rect::new(2, a.height - 1, a.width - 3, 1),
    );
}

fn directory(value: &str) -> String {
    format!("Directory  {}", if value.is_empty() { "." } else { value })
}

fn exit_label(code: Option<i32>) -> String {
    code.map(|n| format!("Exit {n}"))
        .unwrap_or_else(|| "Interrupted".into())
}

fn path_tail(path: &str, width: usize) -> String {
    let safe = sanitize_text(path);
    let span = Span::raw(safe.as_str());
    let mut columns = span.width();
    if columns <= width {
        return safe;
    }
    let ellipsis = "…";
    let Some(budget) = width.checked_sub(Span::raw(ellipsis).width()) else {
        return String::new();
    };
    // Drop whole graphemes so combining marks stay attached to their base.
    let mut start = 0;
    for glyph in span.styled_graphemes(Style::default()) {
        if columns <= budget {
            break;
        }
        columns = columns.saturating_sub(Span::raw(glyph.symbol).width());
        start += glyph.symbol.len();
    }
    format!("{ellipsis}{}", &safe[start..])
}

fn pair(lines: &mut Vec<Line<'static>>, ink: Ink, w: usize, left: String, right: String) {
    let left = sanitize_text(&left);
    let right = sanitize_text(&right);
    let width = (w - 5) / 2;
    let used = Span::raw(&left).width();
    if w >= 76 && used <= width && Span::raw(&right).width() <= width {
        lines.push(Line::from(vec![
            Span::raw(format!(" {left}{}", " ".repeat(width - used))),
            ink.title(" │ "),
            Span::raw(right),
        ]));
    } else {
        lines.push(Line::raw(format!(" - {left}")));
        lines.push(Line::raw(format!(" + {right}")));
    }
}

fn details(app: &App, ink: Ink, w: usize, lines: &mut Vec<Line<'static>>) {
    let Some(run) = &app.detail else { return };
    let s = &run.snapshot.state;
    let e = &run.execution;
    if let Some(old) = &app.baseline {
        let a = &old.execution;
        let before = &old.snapshot.state;
        let changes = comparison::compare(before, s);
        lines.push(
            ink.title(format!(
                " #{} → #{}   {} recorded changes",
                a.id,
                e.id,
                changes.len()
            ))
            .into(),
        );
        lines.push(Line::raw(if app.pinned.is_some() {
            " Pinned pair · Check command and directory"
        } else {
            " Earlier success · Same command and directory"
        }));
        if comparison::environment_fingerprint_formats_differ(before, s) {
            lines.push(Line::raw(" Environment fingerprint formats differ.").fg(ink.fail));
        }
        if comparison::git_content_coverage_incomplete(before, s) {
            lines.push(Line::raw(" Git content coverage is incomplete.").fg(ink.fail));
        }
        pair(
            lines,
            ink,
            w,
            format!("Before  #{}  {}", a.id, a.command_label),
            format!("After   #{}  {}", e.id, e.command_label),
        );
        pair(
            lines,
            ink,
            w,
            format_time(a.started_at),
            format_time(e.started_at),
        );
        pair(
            lines,
            ink,
            w,
            format!("{} · {}", exit_label(a.exit_code), duration(a.duration_ms)),
            format!("{} · {}", exit_label(e.exit_code), duration(e.duration_ms)),
        );
        pair(
            lines,
            ink,
            w,
            directory(&before.working_directory),
            directory(&s.working_directory),
        );
        if changes.is_empty() {
            lines.push(Line::raw(
                " No recorded changes. Untracked inputs may still differ.",
            ))
        }
        for c in changes {
            lines.push(Line::raw(""));
            lines.push(
                ink.title(format!(" {}  /  {}", c.category, sanitize_text(&c.item)))
                    .into(),
            );
            let l = c.before.as_deref().unwrap_or("not recorded");
            let r = c.after.as_deref().unwrap_or("not recorded");
            pair(lines, ink, w, l.to_owned(), r.to_owned());
            if let Some(comparison::ChangeDetails::RuntimeResolution { before, after }) = c.details
            {
                let path = |exe: Option<comparison::Executable>| match exe {
                    Some(e) if e.truncated => format!("{} [truncated]", e.path),
                    Some(e) => e.path,
                    None => "not recorded".to_owned(),
                };
                // pair escapes terminal controls and stacks paths that do not fit.
                pair(lines, ink, w, path(before), path(after));
            }
            let hint = match c.category.as_str() {
                "environment" => "Check where this variable is set. Values stay hidden.",
                "dependency/configuration" => "Check tracked files and dependency resolution.",
                "runtime" => "Check tool versions and executable search order.",
                "git" => "Review the revision and local edits.",
                _ => "Check platform-specific behavior.",
            };
            lines.push(Line::raw(format!(" {hint}")));
        }
        lines.push(Line::raw(
            " Only tracked inputs are compared. Differences may be unrelated.",
        ));
        return;
    }
    lines.push(
        ink.title(format!(" #{}  {}", e.id, sanitize_text(&e.command_label)))
            .into(),
    );
    lines.push(Line::raw(format!(
        " {} · {} · {}",
        format_time(e.started_at),
        duration(e.duration_ms),
        exit_label(e.exit_code)
    )));
    lines.push(Line::raw(format!(
        " {} / {}   {}",
        sanitize_text(&s.os),
        sanitize_text(&s.architecture),
        sanitize_text(&directory(&s.working_directory))
    )));
    lines.push(ink.title(" Git").into());
    lines.push(Line::raw(match &s.git {
        Some(g) => format!(
            " {} · {} · {}",
            sanitize_text(g.branch.as_deref().unwrap_or("detached")),
            shorten(g.commit.as_deref().unwrap_or("no commit"), 12),
            if g.clean { "clean" } else { "modified" }
        ),
        None => " Unavailable".into(),
    }));
    lines.push(ink.title(" Runtimes").into());
    if s.runtimes.is_empty() {
        lines.push(Line::raw(" No versions recorded"))
    }
    for (k, r) in &s.runtimes {
        lines.push(Line::raw(format!(
            " {}  {}",
            sanitize_text(k),
            shorten(&r.version, 256)
        )));
        lines.push(Line::raw(format!("   {}", sanitize_text(&r.executable))));
    }
    for (probe, result) in &s.runtime_diagnostics {
        let value = match result {
            DiagnosticResult::Unavailable => "unavailable".into(),
            DiagnosticResult::Incomplete => "incomplete".into(),
            DiagnosticResult::Version { version } => sanitize_text(version),
            DiagnosticResult::Modules { php, zend } => {
                format!("{} PHP, {} Zend modules", php.len(), zend.len())
            }
            DiagnosticResult::Ini {
                loaded,
                scanned_files,
                ..
            } => format!("loaded: {loaded}, {scanned_files} files"),
        };
        lines.push(Line::raw(format!(" {}  {value}", probe.name())));
    }
    for (label, map) in [
        ("Dependencies & configuration", &s.files),
        ("Environment · fingerprints only", &s.environment),
    ] {
        lines.push(ink.title(format!(" {label}  ({})", map.len())).into());
        if map.is_empty() {
            lines.push(Line::raw(" None recorded"))
        }
        for k in map.keys() {
            lines.push(Line::raw(format!(" • {}", sanitize_text(k))))
        }
    }
}

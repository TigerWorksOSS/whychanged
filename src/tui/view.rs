use super::{App, Draft, Field, Page, Picker, ProjectAction, l10n::Locale, preferences::Theme};
use crate::{
    comparison,
    diagnostics::{format_time, sanitize_text},
    snapshot::DiagnosticResult,
};
use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};

#[derive(Clone, Copy)]
struct Ink {
    accent: Color,
    pass: Color,
    fail: Color,
    base: Style,
}
impl Ink {
    fn new(theme: Theme) -> Self {
        let truecolor = std::env::var("COLORTERM")
            .is_ok_and(|v| v.eq_ignore_ascii_case("truecolor") || v.eq_ignore_ascii_case("24bit"));
        Self::with_capabilities(theme, truecolor, std::env::var_os("NO_COLOR").is_some())
    }
    fn with_capabilities(theme: Theme, truecolor: bool, no_color: bool) -> Self {
        use Color::*;
        let (accent, pass, fail) = if no_color || theme == Theme::Monochrome {
            (Reset, Reset, Reset)
        } else {
            match (theme, truecolor) {
                (Theme::Default, _) => (LightCyan, LightGreen, LightRed),
                (Theme::Light, true) => (Rgb(49, 94, 145), Rgb(38, 115, 68), Rgb(180, 35, 50)),
                (Theme::Light, false) => (Blue, Green, Red),
                (Theme::Nord, true) => (Rgb(136, 192, 208), Rgb(163, 190, 140), Rgb(239, 145, 151)),
                (Theme::Dracula, true) => {
                    (Rgb(189, 147, 249), Rgb(80, 250, 123), Rgb(255, 121, 121))
                }
                (Theme::Nord, false) => (LightCyan, LightGreen, LightRed),
                (Theme::Dracula, false) => (LightMagenta, LightGreen, LightRed),
                (Theme::Monochrome, _) => (Reset, Reset, Reset),
            }
        };
        let base = if no_color || matches!(theme, Theme::Default | Theme::Monochrome) {
            Style::default()
        } else {
            let (fg, bg) = match (theme, truecolor) {
                (Theme::Light, true) => (Rgb(36, 41, 47), Rgb(240, 242, 245)),
                (Theme::Light, false) => (Black, White),
                (Theme::Nord, true) => (Rgb(236, 239, 244), Rgb(46, 52, 64)),
                (Theme::Dracula, true) => (Rgb(248, 248, 242), Rgb(40, 42, 54)),
                _ => (White, Black),
            };
            Style::default().fg(fg).bg(bg)
        };
        Self {
            accent,
            pass,
            fail,
            base,
        }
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

pub(super) fn draw_setup(frame: &mut Frame, setup: &mut super::setup::Setup) -> bool {
    use super::setup::Step;

    let area = frame.area();
    let draft = setup.draft;
    let locale = draft.locale();
    let t = |key| locale.text(key);
    let picker = match &setup.step {
        Step::Pick(picker) => Some(picker),
        _ => None,
    };
    let ink = Ink::new(preview_theme(draft, picker));
    if area.width < 36 || area.height < 10 {
        customization_frame(
            frame,
            locale,
            ink,
            t("setup_welcome"),
            vec![Line::raw(t("resize"))],
            false,
            "Esc / q",
        );
        return false;
    }

    match &setup.step {
        Step::Welcome => {
            let height = area.height - 3;
            let disclosure = Paragraph::new(vec![
                Line::raw(t("beta_notice")),
                Line::raw(t("beta_report")),
                Line::raw("https://github.com/TigerWorksOSS/whychanged/issues"),
            ])
            .wrap(Wrap { trim: true });
            let overflow = disclosure
                .line_count(area.width)
                .saturating_sub(usize::from(height));
            setup.disclosure_scroll = setup.disclosure_scroll.min(overflow as u16);
            let keys = if overflow > 0 {
                "←→ / Tab  Enter  Esc  PgUp PgDn"
            } else {
                "←→ / Tab   Enter   Esc"
            };
            let title = format!("{}  /  {}", t("setup_welcome"), t("beta_badge"));
            customization_frame(frame, locale, ink, &title, Vec::new(), false, keys);
            frame.render_widget(
                disclosure.scroll((setup.disclosure_scroll, 0)),
                Rect::new(area.x, area.y + 1, area.width, height),
            );
            let budget = usize::from(area.width / 2).saturating_sub(3);
            let choices = Line::from(vec![
                Span::styled(
                    format!(" {} ", clip(t("beta_continue"), budget)),
                    selected(setup.continue_selected),
                ),
                Span::raw("  "),
                Span::styled(
                    format!(" {} ", clip(t("beta_exit"), budget)),
                    selected(!setup.continue_selected),
                ),
            ]);
            frame.render_widget(
                choices,
                Rect::new(area.x, area.y + area.height - 2, area.width, 1),
            );
        }
        Step::Pick(picker) => {
            let theme = matches!(picker.field, Field::Theme);
            setup.picker_height = usize::from(area.height) - 2 - usize::from(theme);
            let mut lines = picker_lines(locale, picker, draft, setup.picker_height);
            if theme {
                lines.push(preview(locale, ink));
            }
            let title = t(if theme {
                "theme_title"
            } else {
                "language_title"
            });
            customization_frame(
                frame,
                locale,
                ink,
                title,
                lines,
                false,
                t("setup_picker_keys"),
            );
        }
        Step::Confirm => {
            let mut lines: Vec<_> = customization_summary(locale, draft)
                .into_iter()
                .map(Line::raw)
                .collect();
            lines.push(preview(locale, ink));
            customization_frame(
                frame,
                locale,
                ink,
                t("setup_confirm"),
                lines,
                setup.save_failed,
                t(if setup.save_failed {
                    "setup_save_failed_keys"
                } else {
                    "setup_confirm_keys"
                }),
            );
        }
    }
    true
}

fn picker_lines(
    locale: Locale,
    picker: &Picker,
    draft: Draft,
    height: usize,
) -> Vec<Line<'static>> {
    let (options, chosen) = match picker.field {
        Field::Language => (
            std::iter::once(locale.text("system_language").to_owned())
                .chain(Locale::all().map(|locale| {
                    let language = locale.language();
                    format!("{}  {}", language.name, language.code)
                }))
                .collect::<Vec<_>>(),
            draft.language,
        ),
        Field::Theme => (
            Theme::ALL.iter().map(|theme| theme.name().into()).collect(),
            draft.theme.index(),
        ),
    };
    let window = item_window(picker.cursor, options.len(), height);
    options
        .into_iter()
        .enumerate()
        .skip(window.start)
        .take(window.len())
        .map(|(i, name)| {
            let marker = if i == chosen { "●" } else { " " };
            Line::raw(format!(" {marker} {name}")).style(selected(i == picker.cursor))
        })
        .collect()
}

fn customization_summary(locale: Locale, draft: Draft) -> [String; 2] {
    let language = super::language_at(draft.language)
        .map_or_else(|| locale.text("system_language"), |l| l.language().name);
    [
        format!("{}  {language}", locale.text("language_title").trim()),
        format!(
            "{}  {}",
            locale.text("theme_title").trim(),
            draft.theme.name()
        ),
    ]
}

fn preview(locale: Locale, ink: Ink) -> Line<'static> {
    Line::from(vec![
        Span::styled(" › ", selected(true)),
        Span::raw(format!("  ✓ {}  ", locale.text("pass"))).fg(ink.pass),
        Span::raw(format!("× {}", locale.text("fail"))).fg(ink.fail),
    ])
}

fn preview_theme(draft: Draft, picker: Option<&Picker>) -> Theme {
    match picker {
        Some(picker) if matches!(picker.field, Field::Theme) => Theme::ALL[picker.cursor],
        _ => draft.theme,
    }
}

fn customization_frame(
    frame: &mut Frame,
    locale: Locale,
    ink: Ink,
    title: &str,
    lines: Vec<Line<'static>>,
    error: bool,
    keys: &str,
) {
    let area = frame.area();
    frame.render_widget(Block::default().style(ink.base), area);
    if area.height == 0 {
        return;
    }
    let alignment = if locale.language().rtl {
        Alignment::Right
    } else {
        Alignment::Left
    };
    let row = |y| Rect::new(area.x, area.y + y, area.width, 1);
    frame.render_widget(Line::from(ink.title(title)).alignment(alignment), row(0));
    let footer_height = if error { 2 } else { 1 };
    let status_height = u16::from(error);
    frame.render_widget(
        Paragraph::new(lines).alignment(alignment),
        Rect::new(
            area.x,
            area.y + 1,
            area.width,
            area.height
                .saturating_sub(1 + status_height + footer_height),
        ),
    );
    if error && area.height >= 3 {
        frame.render_widget(
            Line::styled(
                locale.text("save_error_title").trim(),
                Style::default().fg(ink.fail),
            )
            .alignment(alignment),
            row(area.height - footer_height - 1),
        );
    }
    let keys_area = Rect::new(
        area.x,
        area.y + area.height.saturating_sub(footer_height),
        area.width,
        footer_height,
    );
    frame.render_widget(
        Paragraph::new(keys)
            .alignment(alignment)
            .wrap(Wrap { trim: true }),
        keys_area,
    );
}

fn draw_settings(frame: &mut Frame, app: &mut App) {
    let settings = &app.settings;
    let draft = settings.draft;
    let locale = draft.locale();
    let t = |key| locale.text(key);
    let ink = Ink::new(preview_theme(draft, settings.picker.as_ref()));
    let height = usize::from(frame.area().height);
    let (title, lines) = if let Some(picker) = &settings.picker {
        let theme_picker = matches!(picker.field, Field::Theme);
        let title = t(if theme_picker {
            "theme_title"
        } else {
            "language_title"
        });
        app.height = height.saturating_sub(3 + usize::from(theme_picker));
        let mut lines = picker_lines(locale, picker, draft, app.height);
        if theme_picker {
            lines.push(preview(locale, ink));
        }
        (title, lines)
    } else {
        let [language, theme] = customization_summary(locale, draft);
        let mut lines: Vec<_> = [
            language,
            theme,
            t("settings_save").into(),
            t("settings_cancel").into(),
            t("settings_reset").into(),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, label)| {
            Line::raw(format!(
                " {} {label}",
                if i == settings.cursor { "›" } else { " " }
            ))
            .style(selected(i == settings.cursor))
        })
        .collect();
        lines.push(preview(locale, ink));
        (t("settings_title"), lines)
    };
    customization_frame(
        frame,
        locale,
        ink,
        title,
        lines,
        settings.save_failed && settings.picker.is_none(),
        "↑↓ / j k   Enter   Esc",
    );
}

pub(super) fn draw(frame: &mut Frame, app: &mut App) {
    draw_with_ink(frame, app, Ink::new(app.theme));
}

fn draw_with_ink(frame: &mut Frame, app: &mut App, ink: Ink) {
    use Page::*;
    let a = frame.area();
    frame.render_widget(Block::default().style(ink.base), a);
    let t = |key| app.locale.text(key);
    let f = |key: &str, args: &[(&str, &str)]| app.locale.format(key, args);
    app.too_small = a.width < 36 || a.height < 10;
    if app.page == Settings && !app.too_small {
        draw_settings(frame, app);
        return;
    }
    if app.too_small {
        frame.render_widget(Paragraph::new(t("resize")).wrap(Wrap { trim: true }), a);
        return;
    }
    let wide = a.width >= 76;
    let w = usize::from(a.width) - 4;
    let project = app.projects.get(app.project).map(|p| {
        let path = std::path::Path::new(&p.1);
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&p.1)
    });
    let project = project.map_or_else(
        || {
            t(if app.history_unavailable {
                "no_project"
            } else {
                "no_history_yet"
            })
            .to_owned()
        },
        sanitize_text,
    );
    let remaining = w.saturating_sub(19);
    frame.render_widget(
        Line::from(vec![
            ink.title(" WhyChanged "),
            ink.title(format!("{} ", t("beta_badge"))),
            Span::raw(" /  "),
            Span::raw(clip(&project, remaining)).bold(),
        ]),
        a,
    );

    let alignment = if app.locale.language().rtl {
        Alignment::Right
    } else {
        Alignment::Left
    };
    let tabs = [
        (Overview, "1", "nav_overview"),
        (History, "2", "nav_history"),
        (Timeline, "3", "nav_timeline"),
        (Projects, "p", "nav_projects"),
    ];
    let nav_width: usize = tabs
        .iter()
        .map(|(_, _, title)| Span::raw(t(title)).width() + 4)
        .sum();
    let nav_height = if nav_width > usize::from(a.width) {
        2
    } else {
        1
    };
    let tabs_per_line = tabs.len() / usize::from(nav_height);
    let tab_budget = if nav_height == 1 {
        usize::from(a.width)
    } else {
        usize::from(a.width) / tabs_per_line
    };
    for (i, chunk) in tabs.chunks(tabs_per_line).enumerate() {
        let mut nav = Vec::new();
        for &(page, key, title) in chunk {
            nav.push(Span::styled(
                format!(" {key} {} ", clip(t(title), tab_budget - 4)),
                selected(app.page == page),
            ));
        }
        frame.render_widget(
            Line::from(nav).alignment(alignment),
            Rect::new(0, 1 + i as u16, a.width, 1),
        );
    }
    let title = match app.page {
        Projects => t("title_projects").to_owned(),
        Snapshot => t("title_snapshot").into(),
        Compare => t("title_compare").into(),
        Help => t("title_help").into(),
        Language => t("language_title").into(),
        Theme => t("theme_title").into(),
        SaveError => t("save_error_title").into(),
        ProjectConfirm => t("project_confirm_title").into(),
        ProjectError => t("project_action_error").into(),
        Settings => unreachable!(),
        _ if app.editing || !app.query.is_empty() => {
            format!(" / {}{} ", app.query, if app.editing { "▏" } else { "" })
        }
        _ if app.failures => t("title_failed").into(),
        Overview => t("title_overview").into(),
        History => t("title_history").into(),
        Timeline => t("title_timeline").into(),
    };
    let foot_height = if a.height >= 12 { 2 } else { 1 };
    let top = 1 + nav_height;
    let status_height = if !app.message.is_empty() { 2 } else { 1 };
    let area = Rect::new(
        1,
        top,
        a.width - 2,
        a.height - top - status_height - foot_height,
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(ink.accent))
        .title(ink.title(clip(&title, w)));
    let body = block.inner(area);
    frame.render_widget(block, area);
    app.height = body.height as usize;
    let empty_history = matches!(app.page, Overview | History | Timeline)
        && app.rows.is_empty()
        && !app.history_unavailable;
    let mut lines = Vec::new();
    let mut status = String::new();
    let foot = match app.page {
        Help => {
            for (key, desc) in [
                ("s", t("settings_title")),
                ("1 2 3 / Tab", t("help_tabs")),
                ("p / Enter", t("help_projects")),
                ("e", t("help_tracking")),
                ("d", t("help_deinit")),
                ("x", t("help_forget")),
                ("↑ ↓ / k j", t("help_select")),
                ("PgUp PgDn", t("help_page")),
                ("Home End", t("help_ends")),
                ("/", t("help_find")),
                ("f", t("help_failed")),
                ("Enter", t("help_snapshot")),
                ("b", t("help_pin")),
                ("c", t("help_compare")),
                ("r", t("help_reload")),
                ("t", t("help_choose_theme")),
                ("Esc", t("help_back")),
                ("l", t("help_language")),
                ("? / q", t("help_quit")),
            ] {
                lines.push(Line::from(vec![
                    ink.title(format!(" {key:<12}")),
                    Span::raw(desc),
                ]))
            }
            if let Some(db) = &app.db {
                lines.push(Line::raw(f(
                    "data_path",
                    &[("path", &sanitize_text(&db.data_dir().to_string_lossy()))],
                )))
            }
            t("foot_help")
        }
        Language => {
            lines = picker_lines(
                app.locale,
                &Picker {
                    field: Field::Language,
                    cursor: app.language_cursor,
                },
                app.customization(),
                app.height,
            );
            t("foot_language")
        }
        Theme => {
            lines = picker_lines(
                app.locale,
                &Picker {
                    field: Field::Theme,
                    cursor: app.theme_cursor,
                },
                Draft {
                    theme: app.theme_saved,
                    ..app.customization()
                },
                app.height,
            );
            t("theme_picker_hint")
        }
        SaveError => {
            lines.push(Line::raw(t("save_error_choices")));
            t("save_error_hint")
        }
        Projects => {
            for i in item_window(app.project_cursor, app.projects.len(), app.height) {
                let enabled =
                    crate::project::automatic_enabled(std::path::Path::new(&app.projects[i].1));
                lines.push(
                    Line::raw(format!(
                        " {} [{}] {}",
                        if i == app.project { "●" } else { " " },
                        t(if enabled {
                            "tracking_on"
                        } else {
                            "tracking_off"
                        }),
                        path_tail(&app.projects[i].1, w.saturating_sub(14))
                    ))
                    .style(selected(i == app.project_cursor)),
                )
            }
            if lines.is_empty() {
                lines.push(Line::raw(t("no_projects")))
            }
            t("foot_projects")
        }
        ProjectError => {
            lines.push(Line::raw(t("project_error_summary")));
            lines.push(Line::raw(t("project_error_cause")));
            lines.push(Line::raw(app.project_error.clone()));
            t("foot_project_error")
        }
        ProjectConfirm => {
            if let Some(pending) = &app.pending_project_action {
                let root = sanitize_text(&pending.root.to_string_lossy());
                let (question, word) = match pending.action {
                    ProjectAction::Deinit => ("confirm_deinit", "deinit"),
                    ProjectAction::Forget => ("confirm_forget", "forget"),
                };
                lines.push(Line::raw(f("project_root", &[("root", &root)])));
                lines.push(Line::raw(t(question)));
                lines.push(Line::raw(format!(
                    "{} {}",
                    t("type_to_confirm"),
                    pending.confirmation
                )));
                lines.push(Line::raw(f("confirmation_word", &[("word", word)])));
            }
            t("foot_project_confirm")
        }
        Snapshot | Compare => {
            details(app, ink, w, &mut lines);
            if app.page == Snapshot {
                t("foot_snapshot")
            } else {
                t("foot_compare")
            }
        }
        _ => {
            let count = app.visible.len();
            if app.rows.is_empty() && app.history_unavailable {
                lines.push(Line::raw(t("history_unavailable")));
            } else if empty_history {
                lines.push(ink.title(t("no_history_yet")).into());
                if app.height >= 4 {
                    lines.push(Line::raw(t("empty_history_instruction")));
                }
                lines.push(ink.title("whychanged run -- cargo test").into());
                lines.push(Line::raw(t("empty_history_refresh")));
            } else if count == 0 {
                lines.push(Line::raw(t("no_matches")));
            } else {
                let passed = app.passed;
                if app.page == Overview && app.height >= 6 {
                    let summary = Line::from(vec![
                        ink.title(f("count_runs", &[("count", &count.to_string())])),
                        Span::raw(f("count_passed", &[("count", &passed.to_string())]))
                            .fg(ink.pass),
                        Span::raw(f(
                            "count_failed",
                            &[("count", &(count - passed).to_string())],
                        ))
                        .fg(ink.fail),
                    ]);
                    if summary.width() <= w {
                        lines.push(summary);
                    } else {
                        lines.extend(summary.spans.into_iter().map(Line::from));
                    }
                    if lines.len() + 2 < app.height {
                        let latest = Span::raw(t("latest"));
                        let capacity = w.saturating_sub(latest.width());
                        let mut chart = vec![latest];
                        for &i in app.visible.iter().take(capacity) {
                            let ok = app.rows[i].exit == Some(0);
                            chart.push(Span::raw(if ok { "▪" } else { "×" }).fg(ink.outcome(ok)));
                        }
                        lines.push(Line::from(chart));
                        lines.push(Line::raw(""));
                    }
                }
                let state_width = if wide { 10 } else { 5 };
                let bar_width = if wide {
                    14
                } else if w >= 40 {
                    4
                } else {
                    1
                };
                if wide && app.height - lines.len() >= 3 {
                    let mut columns = vec![
                        field(t("column_run"), 9),
                        field(t("column_state"), state_width + 1),
                        field(t("column_started"), 23),
                        field(t("column_duration"), 11),
                    ];
                    if app.page == Timeline {
                        columns.push(field(t("column_relative"), bar_width + 1));
                    }
                    columns.push(Span::raw(t("column_command")));
                    lines.push(Line::from(columns).style(Style::default().fg(ink.accent).bold()));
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
                    let id = if wide {
                        format!("{mark} #{:<5} ", r.id)
                    } else {
                        format!("{mark} #{} ", r.id)
                    };
                    let mut row = vec![
                        Span::raw(id),
                        field(
                            if Span::raw(t(if ok { "pass" } else { "fail" })).width() <= state_width
                            {
                                t(if ok { "pass" } else { "fail" })
                            } else if ok {
                                "✓"
                            } else {
                                "×"
                            },
                            state_width + 1,
                        )
                        .fg(ink.outcome(ok))
                        .bold(),
                    ];
                    if wide {
                        row.push(Span::raw(format!(
                            " {}  ",
                            format_time(r.started).trim_end_matches(" UTC")
                        )));
                    }
                    let elapsed = duration(r.duration);
                    row.push(Span::raw(if wide {
                        format!("{elapsed:>9}  ")
                    } else {
                        format!("{elapsed}  ")
                    }));
                    if app.page == Timeline {
                        let bars =
                            ((r.duration as f64 / peak as f64) * bar_width as f64).ceil() as usize;
                        row.push(
                            field(&"━".repeat(bars.max(1)), bar_width + 1).fg(ink.outcome(ok)),
                        );
                    }
                    let used: usize = row.iter().map(Span::width).sum();
                    row.push(
                        Span::raw(clip(&sanitize_text(&r.command), w.saturating_sub(used))).bold(),
                    );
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
                app.pinned
                    .map(|id| f("pin_status", &[("id", &id.to_string())]))
                    .unwrap_or_default(),
                if app.failures { t("failed_only") } else { "" },
                if app.rows.len() == 10000 {
                    t("latest_limit")
                } else if wide {
                    " · UTC"
                } else {
                    ""
                }
            );
            if app.editing {
                t("foot_search")
            } else if wide {
                t("foot_wide")
            } else {
                t("foot_compact")
            }
        }
    };
    let mut paragraph = Paragraph::new(lines).alignment(if empty_history {
        Alignment::Center
    } else {
        alignment
    });
    let wrap_body = match app.page {
        Snapshot | Compare | Help | SaveError | ProjectConfirm | ProjectError => true,
        Projects => app.projects.is_empty(),
        Language | Theme => false,
        _ => app.visible.is_empty(),
    };
    if wrap_body {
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
            status = f(
                "line_status",
                &[
                    ("first", &(*scroll + 1).to_string()),
                    ("last", &(*scroll + app.height).to_string()),
                    ("total", &total.to_string()),
                ],
            );
            paragraph = paragraph.scroll((*scroll as u16, 0));
        }
    }
    let body = if empty_history {
        let height = paragraph.line_count(body.width).min(body.height as usize) as u16;
        Rect::new(
            body.x,
            body.y + (body.height - height) / 2,
            body.width,
            height,
        )
    } else {
        body
    };
    frame.render_widget(paragraph, body);
    let info = if app.message.is_empty() {
        Span::raw(status)
    } else {
        Span::raw(app.message.clone()).fg(ink.fail)
    };
    let foot_width = a.width - 3;
    let footer = if matches!(app.page, Overview | History | Timeline) && !app.editing {
        format!(
            "s {}   {}   t {}   {foot}",
            t("settings_title"),
            t("language_hint"),
            t("theme_hint")
        )
    } else {
        foot.into()
    };
    frame.render_widget(
        Paragraph::new(Line::from(info))
            .alignment(alignment)
            .wrap(Wrap { trim: true }),
        Rect::new(
            2,
            a.height - foot_height - status_height,
            foot_width,
            status_height,
        ),
    );
    let wrapped = |text| {
        Paragraph::new(Line::from(ink.title(text)))
            .alignment(alignment)
            .wrap(Wrap { trim: true })
    };
    let mut footer = wrapped(footer);
    if footer.line_count(foot_width) > usize::from(foot_height) {
        // Keep every active shortcut visible when space is at a premium.
        let keys = match app.page {
            Help => "↑↓  Esc  q",
            Language | Theme => "↑↓  Enter  Esc",
            Projects => "↑↓ Enter  e/d/x manage  ? help",
            ProjectConfirm => "type word  Enter  Esc",
            ProjectError => "↑↓ scroll  Esc back",
            SaveError => "r  c  e",
            Snapshot => "↑↓  c  Esc",
            Compare => "↑↓  Esc  ?",
            _ if app.editing => "Enter  Esc",
            _ => "s  l  t  ↑↓  Enter  /  f  b  c  ?  q",
        };
        footer = if matches!(app.page, Overview | History | Timeline) && !app.editing {
            let rest = "  l t  ↑↓ Enter / ? q";
            let budget = usize::from(foot_width).saturating_sub(2 + Span::raw(rest).width());
            wrapped(format!("s {}{rest}", clip(t("settings_title"), budget)))
        } else {
            wrapped(keys.into())
        };
    }
    frame.render_widget(
        footer,
        Rect::new(2, a.height - foot_height, foot_width, foot_height),
    );
}

fn directory(locale: super::l10n::Locale, value: &str) -> String {
    locale.format(
        "directory",
        &[("path", if value.is_empty() { "." } else { value })],
    )
}

fn exit_label(locale: super::l10n::Locale, code: Option<i32>) -> String {
    let t = |key| locale.text(key);
    code.map(|n| locale.format("exit_code", &[("code", &n.to_string())]))
        .unwrap_or_else(|| t("interrupted").into())
}

fn field(text: &str, width: usize) -> Span<'static> {
    let mut span = clip(text, width - 1);
    span.push_str(&" ".repeat(width - Span::raw(&span).width()));
    Span::raw(span)
}

pub(super) fn clip(text: &str, width: usize) -> String {
    let span = Span::raw(text);
    if span.width() <= width {
        return text.into();
    }
    if width == 0 {
        return String::new();
    }
    let mut used = 0;
    let mut result = String::new();
    for grapheme in span.styled_graphemes(Style::default()) {
        used += Span::raw(grapheme.symbol).width();
        if used >= width {
            break;
        }
        result.push_str(grapheme.symbol);
    }
    result.push('…');
    result
}

pub(super) fn path_tail(path: &str, width: usize) -> String {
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

fn category(app: &App, category: &str) -> &'static str {
    app.locale.text(match category {
        "environment" => "category_environment",
        "dependency/configuration" => "category_dependency",
        "runtime" => "category_runtime",
        "git" => "category_git",
        _ => "category_platform",
    })
}

fn details(app: &App, ink: Ink, w: usize, lines: &mut Vec<Line<'static>>) {
    let Some(run) = &app.detail else { return };
    let t = |key| app.locale.text(key);
    let f = |key: &str, args: &[(&str, &str)]| app.locale.format(key, args);
    let s = &run.snapshot.state;
    let e = &run.execution;
    if let Some(old) = &app.baseline {
        let a = &old.execution;
        let before = &old.snapshot.state;
        let changes = comparison::compare_with_text(before, s, |key, _, args| f(key, args));
        lines.push(
            ink.title(f(
                "changes",
                &[
                    ("before", &a.id.to_string()),
                    ("after", &e.id.to_string()),
                    ("count", &changes.len().to_string()),
                ],
            ))
            .into(),
        );
        lines.push(Line::raw(if app.pinned.is_some() {
            t("pair_pinned")
        } else {
            t("pair_success")
        }));
        if comparison::environment_fingerprint_formats_differ(before, s) {
            lines.push(Line::raw(t("fingerprints_differ")).fg(ink.fail));
        }
        if comparison::git_content_coverage_incomplete(before, s) {
            lines.push(Line::raw(t("coverage_incomplete")).fg(ink.fail));
        }
        pair(
            lines,
            ink,
            w,
            f(
                "before",
                &[("id", &a.id.to_string()), ("command", &a.command_label)],
            ),
            f(
                "after",
                &[("id", &e.id.to_string()), ("command", &e.command_label)],
            ),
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
            format!(
                "{} · {}",
                exit_label(app.locale, a.exit_code),
                duration(a.duration_ms)
            ),
            format!(
                "{} · {}",
                exit_label(app.locale, e.exit_code),
                duration(e.duration_ms)
            ),
        );
        pair(
            lines,
            ink,
            w,
            directory(app.locale, &before.working_directory),
            directory(app.locale, &s.working_directory),
        );
        if changes.is_empty() {
            lines.push(Line::raw(t("no_changes")))
        }
        for c in changes {
            lines.push(Line::raw(""));
            lines.push(
                ink.title(format!(
                    " {}  /  {}",
                    category(app, &c.category),
                    sanitize_text(&c.item)
                ))
                .into(),
            );
            let l = c.before.as_deref().unwrap_or(t("not_recorded"));
            let r = c.after.as_deref().unwrap_or(t("not_recorded"));
            pair(lines, ink, w, l.to_owned(), r.to_owned());
            if let Some(comparison::ChangeDetails::RuntimeResolution { before, after }) = c.details
            {
                let path = |exe: Option<comparison::Executable>| match exe {
                    Some(e) if e.truncated => f("truncated", &[("path", &e.path)]),
                    Some(e) => e.path,
                    None => t("not_recorded").to_owned(),
                };
                // pair escapes terminal controls and stacks paths that do not fit.
                pair(lines, ink, w, path(before), path(after));
            }
            let hint = match c.category.as_str() {
                "environment" => t("hint_environment"),
                "dependency/configuration" => t("hint_dependency"),
                "runtime" => t("hint_runtime"),
                "git" => t("hint_git"),
                _ => t("hint_platform"),
            };
            lines.push(Line::raw(format!(" {hint}")));
        }
        lines.push(Line::raw(t("tracked_only")));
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
        exit_label(app.locale, e.exit_code)
    )));
    lines.push(Line::raw(format!(
        " {} / {}   {}",
        sanitize_text(&s.os),
        sanitize_text(&s.architecture),
        sanitize_text(&directory(app.locale, &s.working_directory))
    )));
    lines.push(ink.title(" Git").into());
    lines.push(Line::raw(match &s.git {
        Some(g) => format!(
            " {} · {} · {}",
            sanitize_text(g.branch.as_deref().unwrap_or(t("detached"))),
            g.commit.as_deref().map_or_else(
                || t("no_commit").to_owned(),
                |commit| clip(&sanitize_text(commit), 12)
            ),
            if g.clean { t("clean") } else { t("modified") }
        ),
        None => format!(" {}", t("unavailable")),
    }));
    lines.push(ink.title(t("runtimes")).into());
    if s.runtimes.is_empty() {
        lines.push(Line::raw(t("no_versions")))
    }
    for (k, r) in &s.runtimes {
        lines.push(Line::raw(format!(
            " {}  {}",
            sanitize_text(k),
            clip(&sanitize_text(&r.version), 256)
        )));
        lines.push(Line::raw(format!("   {}", sanitize_text(&r.executable))));
    }
    for (probe, result) in &s.runtime_diagnostics {
        let value = match result {
            DiagnosticResult::Unavailable => t("unavailable").into(),
            DiagnosticResult::Incomplete => t("incomplete").into(),
            DiagnosticResult::Version { version } => sanitize_text(version),
            DiagnosticResult::Modules { php, zend } => f(
                "modules",
                &[
                    ("php", &php.len().to_string()),
                    ("zend", &zend.len().to_string()),
                ],
            ),
            DiagnosticResult::Ini {
                loaded,
                scanned_files,
                ..
            } => f(
                "ini",
                &[
                    ("loaded", &loaded.to_string()),
                    ("count", &scanned_files.to_string()),
                ],
            ),
        };
        lines.push(Line::raw(format!(" {}  {value}", probe.name())));
    }
    for (label, map) in [
        (t("dependencies"), &s.files),
        (t("environment"), &s.environment),
    ] {
        lines.push(ink.title(format!(" {label}  ({})", map.len())).into());
        if map.is_empty() {
            lines.push(Line::raw(t("none_recorded")))
        }
        for k in map.keys() {
            lines.push(Line::raw(format!(" • {}", sanitize_text(k))))
        }
    }
}

#[cfg(test)]
mod palette_tests {
    use super::*;
    #[test]
    fn light_palette_uses_requested_colors_and_ansi_fallback() {
        let rgb = Ink::with_capabilities(Theme::Light, true, false);
        assert_eq!(
            rgb.base,
            Style::default()
                .fg(Color::Rgb(36, 41, 47))
                .bg(Color::Rgb(240, 242, 245))
        );
        assert_eq!(
            (rgb.accent, rgb.pass, rgb.fail),
            (
                Color::Rgb(49, 94, 145),
                Color::Rgb(38, 115, 68),
                Color::Rgb(180, 35, 50)
            )
        );
        let ansi = Ink::with_capabilities(Theme::Light, false, false);
        assert_eq!(
            ansi.base,
            Style::default().fg(Color::Black).bg(Color::White)
        );
        assert_eq!(
            (ansi.accent, ansi.pass, ansi.fail),
            (Color::Blue, Color::Green, Color::Red)
        );
    }

    #[test]
    fn themed_frames_cover_all_screens_and_capabilities() {
        use ratatui::{Terminal, backend::TestBackend};
        for theme in [Theme::Light, Theme::Nord, Theme::Dracula] {
            for truecolor in [false, true] {
                let ink = Ink::with_capabilities(theme, truecolor, false);
                for page in [
                    Page::Overview,
                    Page::Theme,
                    Page::SaveError,
                    Page::Compare,
                    Page::Help,
                ] {
                    let mut app = App {
                        theme,
                        page,
                        ..App::default()
                    };
                    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
                    terminal
                        .draw(|frame| draw_with_ink(frame, &mut app, ink))
                        .unwrap();
                    let buffer = terminal.backend().buffer();
                    assert!(
                        buffer
                            .content
                            .iter()
                            .all(|cell| Some(cell.bg) == ink.base.bg),
                        "{theme:?}"
                    );
                    assert!(buffer.content.iter().any(|cell| cell.fg == ink.accent));
                    if matches!(page, Page::Overview | Page::Theme) {
                        let symbol = if page == Page::Overview { "1" } else { "●" };
                        let cell = buffer
                            .content
                            .iter()
                            .find(|cell| cell.symbol() == symbol)
                            .unwrap();
                        assert!(cell.modifier.contains(Modifier::REVERSED));
                    }
                }
            }
        }
        for theme in Theme::ALL {
            let ink = Ink::with_capabilities(theme, true, true);
            assert_eq!(ink.base, Style::default());
        }
        assert_eq!(
            Ink::with_capabilities(Theme::Default, true, false).base,
            Style::default()
        );
        assert_eq!(
            Ink::with_capabilities(Theme::Monochrome, false, false).base,
            Style::default()
        );
    }

    #[test]
    fn capabilities_and_monochrome_preserve_non_color_selection() {
        let rgb = Ink::with_capabilities(Theme::Nord, true, false);
        let ansi = Ink::with_capabilities(Theme::Nord, false, false);
        assert!(matches!(rgb.accent, Color::Rgb(..)));
        assert_eq!(ansi.accent, Color::LightCyan);
        for theme in Theme::ALL {
            let no_color = Ink::with_capabilities(theme, true, true);
            assert_eq!(
                (no_color.accent, no_color.pass, no_color.fail),
                (Color::Reset, Color::Reset, Color::Reset)
            );
        }
        let mono = Ink::with_capabilities(Theme::Monochrome, true, false);
        assert_eq!(mono.outcome(true), Color::Reset);
        assert!(selected(true).add_modifier.contains(Modifier::REVERSED));
    }
}

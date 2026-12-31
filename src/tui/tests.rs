use super::*;
use crossterm::event::KeyCode::*;
use ratatui::backend::TestBackend;

fn render(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| view::draw(frame, app)).unwrap();
    terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}

fn contains_rendered_text(screen: &str, expected: &str) -> bool {
    let compact = |text: &str| {
        text.chars()
            .filter(|character| !character.is_whitespace())
            .collect::<String>()
    };
    compact(screen).contains(&compact(expected))
}

fn sample() -> App {
    let mut app = App::default();
    for (id, cmd, exit) in [(3, "cargo", 1), (2, "npm", 0), (1, "cargo", 0)] {
        app.rows.push(HistoryRow {
            id,
            command: cmd.into(),
            started: 42,
            duration: 0,
            exit: Some(exit),
        });
    }
    app.filter();
    app
}

#[test]
fn project_actions_require_typed_confirmation_and_cancellation_is_inert() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("synthetic-project");
    std::fs::create_dir(&root).unwrap();
    let project = crate::project::initialize(&root).unwrap();
    let marker = root.join(".whychanged/project");
    let mut app = App::default();
    app.projects
        .push((project.id, root.to_string_lossy().into_owned()));
    app.key(Char('p'));
    app.key(Char('x'));
    let prompt = render(&mut app, 100, 20);
    assert!(contains_rendered_text(
        &prompt,
        &project.root.to_string_lossy()
    ));
    assert!(prompt.contains("forget"));
    app.key(Esc);
    assert!(app.page == Page::Projects);
    assert!(marker.exists());
    assert!(app.message.contains("Cancelled"));

    app.key(Char('d'));
    for character in "deini".chars() {
        app.key(Char(character));
    }
    app.key(Enter);
    assert!(marker.exists(), "incomplete confirmation must not deinit");
    app.key(Esc);

    app.key(Char('d'));
    for character in "deinit".chars() {
        app.key(Char(character));
    }
    app.too_small = true;
    app.key(Enter);
    assert!(
        marker.exists(),
        "hidden confirmation must not execute while too small"
    );
    app.too_small = false;
    app.key(Esc);
    assert!(app.page == Page::Projects);
    assert!(marker.exists(), "cancellation must remain inert");
}

#[test]
fn tracking_toggle_and_deinit_apply_only_to_the_selected_temporary_project() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("selected-project");
    std::fs::create_dir(&root).unwrap();
    let project = crate::project::initialize(&root).unwrap();
    let marker = root.join(".whychanged/project");
    let mut app = App::default();
    app.projects.push((
        project.id.clone(),
        project.root.to_string_lossy().into_owned(),
    ));
    app.page = Page::History;
    app.key(Char('p'));

    app.key(Char('e'));
    assert!(crate::project::automatic_enabled(&root));
    app.key(Char('e'));
    assert!(!crate::project::automatic_enabled(&root));

    app.key(Char('d'));
    for character in "deinit".chars() {
        app.key(Char(character));
    }
    app.key(Enter);
    assert!(!marker.exists());
    assert!(app.page == Page::Projects);
    app.key(Esc);
    assert!(app.page == Page::History);
}

#[test]
fn deinit_uses_the_confirmed_child_root_even_if_a_git_parent_appears() {
    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().join("parent");
    let child = parent.join("child");
    std::fs::create_dir_all(&child).unwrap();
    let project = crate::project::initialize(&child).unwrap();
    let parent_marker = parent.join(".whychanged");
    std::fs::create_dir_all(&parent_marker).unwrap();
    std::fs::write(parent.join(".git"), "gitdir: synthetic\n").unwrap();
    std::fs::write(parent_marker.join("project"), "parent project\n").unwrap();
    std::fs::write(parent_marker.join("commands"), "cargo\n").unwrap();
    let mut app = App::default();
    app.projects
        .push((project.id, project.root.to_string_lossy().into_owned()));
    app.page = Page::Projects;
    app.key(Char('d'));
    for character in "deinit".chars() {
        app.key(Char(character));
    }
    app.key(Enter);
    assert!(!child.join(".whychanged/project").exists());
    assert_eq!(
        std::fs::read_to_string(parent_marker.join("project")).unwrap(),
        "parent project
"
    );
    assert_eq!(
        std::fs::read_to_string(parent_marker.join("commands")).unwrap(),
        "cargo
"
    );
}

#[test]
fn tracking_enable_checks_discovery_and_command_configuration_but_disable_still_works() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("tracking-target");
    std::fs::create_dir(&root).unwrap();
    let project = crate::project::initialize(&root).unwrap();
    let commands = root.join(".whychanged/commands");
    std::fs::write(&commands, "not a command\n").unwrap();
    let mut app = App::default();
    app.projects
        .push((project.id.clone(), root.to_string_lossy().into_owned()));
    app.page = Page::Projects;
    app.key(Char('e'));
    assert!(!crate::project::automatic_enabled(&root));
    assert!(app.page == Page::ProjectError);
    app.key(Esc);
    std::fs::write(&commands, "cargo\n").unwrap();
    app.key(Char('e'));
    assert!(crate::project::automatic_enabled(&root));
    std::fs::write(&commands, "not a command\n").unwrap();
    app.key(Char('e'));
    assert!(!crate::project::automatic_enabled(&root));

    crate::project::remove_local_setup(&project.root).unwrap();
    app.key(Char('e'));
    assert!(app.page == Page::ProjectError);
    assert!(!crate::project::automatic_enabled(&root));
}

#[test]
fn project_confirmation_can_scroll_to_the_word_on_a_small_terminal() {
    let temp = tempfile::tempdir().unwrap();
    let mut root = temp.path().to_path_buf();
    for index in 0..8 {
        root.push(format!("long-project-directory-{index}"));
    }
    std::fs::create_dir_all(&root).unwrap();
    let project = crate::project::initialize(&root).unwrap();
    let mut app = App::default();
    app.projects
        .push((project.id, root.to_string_lossy().into_owned()));
    app.page = Page::Projects;
    app.key(Char('x'));
    let first = render(&mut app, 36, 10);
    assert!(first.contains("Project root"));
    assert!(!first.contains("to continue"));
    app.key(End);
    let last = render(&mut app, 36, 10);
    assert!(last.contains("to continue"));
    assert!(last.contains("forget"));
}

#[test]
fn forget_removes_only_the_selected_temporary_project_and_restores_projects_view() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("forget-target");
    std::fs::create_dir(&root).unwrap();
    let project = crate::project::initialize(&root).unwrap();
    let other = temp.path().join("other-project");
    std::fs::create_dir(&other).unwrap();
    let other_project = crate::project::initialize(&other).unwrap();
    let data = temp.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let connection = rusqlite::Connection::open(data.join("whychanged.sqlite3")).unwrap();
    connection
        .pragma_update(None, "user_version", crate::storage::SCHEMA_VERSION)
        .unwrap();
    connection.execute_batch(
        "CREATE TABLE projects (project_id TEXT PRIMARY KEY, root_path TEXT NOT NULL, created_at INTEGER NOT NULL);
         CREATE TABLE snapshots (id INTEGER PRIMARY KEY, project_id TEXT NOT NULL, content_fingerprint TEXT NOT NULL, payload TEXT NOT NULL, captured_at INTEGER NOT NULL);
         CREATE TABLE executions (id INTEGER PRIMARY KEY, project_id TEXT NOT NULL, snapshot_id INTEGER NOT NULL, command_key TEXT NOT NULL, command_label TEXT NOT NULL, cwd_key TEXT NOT NULL, started_at INTEGER NOT NULL, duration_ms INTEGER NOT NULL, exit_code INTEGER, annotation TEXT, shell_pending_id TEXT);
         CREATE TABLE forgotten_projects (project_id TEXT PRIMARY KEY, generation INTEGER NOT NULL);",
    ).unwrap();
    for (id, root) in [
        (&project.id, &project.root),
        (&other_project.id, &other_project.root),
    ] {
        connection
            .execute(
                "INSERT INTO projects VALUES (?1, ?2, 1)",
                rusqlite::params![id, root.to_string_lossy()],
            )
            .unwrap();
    }
    connection
        .execute(
            "INSERT INTO snapshots VALUES (1, ?1, 'fp', '{}', 1)",
            [&project.id],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO snapshots VALUES (2, ?1, 'fp2', '{}', 1)",
            [&other_project.id],
        )
        .unwrap();
    connection.execute("INSERT INTO executions VALUES (1, ?1, 1, 'key', 'cargo test', 'cwd', 1, 10, 0, NULL, NULL)", [&project.id]).unwrap();
    connection.execute("INSERT INTO executions VALUES (2, ?1, 2, 'key2', 'npm test', 'cwd', 1, 20, 0, NULL, NULL)", [&other_project.id]).unwrap();
    drop(connection);

    let mut app = App::default();
    app.reload_from(Storage::browse(&data));
    app.key(Char('p'));
    app.key(Down);
    app.key(Char('x'));
    for character in "forget".chars() {
        app.key(Char(character));
    }
    app.key(Enter);
    assert!(app.page == Page::Projects);
    assert!(app.message.contains("removed"), "{}", app.message);
    assert!(!root.join(".whychanged/project").exists());
    assert!(other.join(".whychanged/project").exists());
    let refreshed = Storage::browse(&data).unwrap().unwrap();
    assert_eq!(refreshed.history_projects().unwrap().len(), 1);
    assert_eq!(refreshed.history_projects().unwrap()[0].0, other_project.id);
}

#[test]
fn forget_database_failure_keeps_files_and_project_navigation() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("database-failure-target");
    std::fs::create_dir(&root).unwrap();
    let project = crate::project::initialize(&root).unwrap();
    let data = temp.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let connection = rusqlite::Connection::open(data.join("whychanged.sqlite3")).unwrap();
    connection
        .pragma_update(None, "user_version", crate::storage::SCHEMA_VERSION)
        .unwrap();
    connection.execute_batch(
        "CREATE TABLE projects (project_id TEXT PRIMARY KEY, root_path TEXT NOT NULL, created_at INTEGER NOT NULL);
         CREATE TABLE executions (id INTEGER, project_id TEXT, command_label TEXT, started_at INTEGER, duration_ms INTEGER, exit_code INTEGER);",
    ).unwrap();
    connection
        .execute(
            "INSERT INTO projects VALUES (?1, ?2, 1)",
            rusqlite::params![project.id, project.root.to_string_lossy()],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO executions VALUES (1, ?1, 'cargo test', 1, 10, 0)",
            [&project.id],
        )
        .unwrap();
    drop(connection);

    let mut app = App::default();
    app.reload_from(Storage::browse(&data));
    app.key(Char('p'));
    app.key(Char('x'));
    for character in "forget".chars() {
        app.key(Char(character));
    }
    app.key(Enter);
    assert!(app.page == Page::ProjectError);
    assert!(app.project_error.contains("forgotten_projects"));
    app.key(Esc);
    assert!(app.page == Page::Projects);
    assert!(root.join(".whychanged/project").exists());
    let check = rusqlite::Connection::open(data.join("whychanged.sqlite3")).unwrap();
    assert_eq!(
        check
            .query_row("SELECT count(*) FROM executions", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(app.projects[app.project_cursor].0, project.id);
}

#[test]
fn project_actions_reject_stale_roots_and_keep_project_navigation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let project = crate::project::initialize(&root).unwrap();
    let mut app = App::default();
    app.projects
        .push((project.id, root.to_string_lossy().into_owned()));
    app.key(Char('p'));
    app.key(Char('e'));
    assert!(crate::project::automatic_enabled(&root));

    app.key(Char('d'));
    assert!(app.page == Page::ProjectConfirm);
    app.projects[0].1 = dir.path().join("missing").to_string_lossy().into_owned();
    for character in "deinit".chars() {
        app.key(Char(character));
    }
    app.key(Enter);
    assert!(app.page == Page::Projects);
    assert!(app.message.contains("changed"));
    assert!(root.join(".whychanged/project").exists());
}

#[test]
fn project_actions_are_localized_and_render_with_every_theme() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("demo-project");
    std::fs::create_dir(&root).unwrap();
    let mut app = App::default();
    app.projects
        .push(("one".into(), root.to_string_lossy().into_owned()));
    app.key(Char('p'));
    for theme in Theme::ALL {
        app.theme = theme;
        let screen = render(&mut app, 100, 20);
        assert!(screen.contains("tracking"));
        app.key(Char('x'));
        let screen = render(&mut app, 100, 20);
        assert!(screen.contains("Project root"));
        app.key(Esc);
    }
    assert!(app.locale.text("help_forget").contains("forget"));
    assert!(app.locale.text("foot_projects").contains("tracking"));
    let narrow = render(&mut app, 36, 10);
    assert!(narrow.contains("manage"));
    app.key(Char('x'));
    assert!(render(&mut app, 36, 10).contains("type word"));
}

#[test]
fn filters_and_pins_survive_tab_navigation() {
    let mut app = sample();
    for key in [
        End,
        Char('b'),
        Char('/'),
        Char('C'),
        Char('A'),
        Enter,
        Char('f'),
        Tab,
    ] {
        app.key(key);
    }
    assert!(app.page == Page::Timeline);
    assert_eq!(app.visible, [0]);
    assert_eq!(app.pinned, Some(1));
    app.key(Esc);
    assert_eq!(app.visible.len(), 3);
    for key in [Char('/'), Char('#'), Char('2'), Enter] {
        app.key(key);
    }
    assert_eq!(app.current().unwrap().id, 2);
    app.key(Char('/'));
    app.key(Char('q'));
    assert!(render(&mut app, 80, 24).contains("No matches"));
    app.key(Esc);
    assert!(!app.key(Char('q')));
}

#[test]
fn resizing_scrolls_help_and_keeps_selection_in_view() {
    let mut app = sample();
    app.key(End);
    assert!(render(&mut app, 20, 5).contains("Resize"));
    assert!(render(&mut app, 36, 10).contains("#1"));
    app.key(Char('?'));
    app.key(End);
    assert!(render(&mut app, 42, 10).contains("quit"));
    app.key(Esc);
    assert_eq!(app.current().unwrap().id, 1);
    assert!(render(&mut app, 100, 30).contains("2 passed"));
    assert!(render(&mut App::default(), 60, 15).contains("No history yet"));
}

#[test]
fn comparison_redacts_values_and_stacks_when_narrow() {
    let snapshot = |id, secret: &str| {
        serde_json::from_value(serde_json::json!({
        "execution":{"id":id,"snapshot_id":id,"command_key":"private","command_label":"npm\u{1b}[2J","cwd_key":"private","started_at":0,"duration_ms":1,"exit_code":0},
        "snapshot":{"id":id,"captured_at":0,"state":{"os":"macos","architecture":"arm","project_root":"test","working_directory":"","runtimes":{"node":{"version":"20","executable":if id==1 {"/old/node"}else{"/new/node\x1b"}}},"environment":{"NODE_ENV":secret},"files":{"package.json":secret},"git":null}}
    })).unwrap()
    };
    let mut app = App {
        page: Page::Compare,
        baseline: Some(snapshot(1, "private-one")),
        detail: Some(snapshot(2, "private-two")),
        ..App::default()
    };
    for width in [54, 110] {
        let text = render(&mut app, width, 40);
        assert!(text.contains("NODE_ENV") && text.contains("package.json"));
        assert!(!text.contains("private") && !text.contains('\x1b'));
        assert!(text.contains("/old/node") && text.contains("/new/node"));
        assert_eq!(text.contains("- Before"), width < 80);
    }
    app.page = Page::Snapshot;
    app.baseline = None;
    let text = render(&mut app, 80, 24);
    assert!(text.contains("Runtimes") && !text.contains("/old/node"));
    assert!(text.contains("NODE_ENV") && !text.contains("private"));
}

#[test]
fn malformed_snapshot_errors_do_not_echo_values() {
    let error = serde_json::from_str::<crate::snapshot::SnapshotState>(
        r#"{"environment":"private-canary"}"#,
    )
    .unwrap_err();
    assert!(error.to_string().contains("private-canary"));
    let db_error =
        rusqlite::Error::FromSqlConversionFailure(9, rusqlite::types::Type::Text, Box::new(error));
    let mut app = App::default();
    app.reload_from(Err(db_error.into()));
    assert_eq!(app.message, app.locale.text("read_error"));
    assert!(!app.message.contains("private-canary"));
}

#[test]
fn stored_control_sequences_are_inert_in_list_rows() {
    let mut app = sample();
    app.rows[0].command = "npm\x1b]52;c;test\x07\x1b[2J\u{9b}31m".into();
    let text = render(&mut app, 160, 20);
    assert!(text.contains("npm\\u{001B}"));
    assert!(!text.chars().any(char::is_control));
}

#[test]
fn tiny_terminal_keeps_quit_available_during_search() {
    let mut app = sample();
    app.key(Char('/'));
    render(&mut app, 30, 7);
    app.key(Char('x'));
    assert!(app.query.is_empty());
    assert!(!app.key(Char('q')));
}

#[test]
fn refresh_restores_ids_across_insertions_and_clears_missing_pins() {
    let mut old = sample();
    old.projects.push(("a".into(), "atlas".into()));
    for key in [Down, Char('b'), Char('/'), Char('c'), Enter, Char('f')] {
        old.key(key);
    }
    let mut fresh = sample();
    fresh.projects = old.projects.clone();
    fresh.rows.insert(
        0,
        HistoryRow {
            id: 4,
            command: "cargo".into(),
            started: 43,
            duration: 1,
            exit: Some(1),
        },
    );
    fresh.restore_context(&old);
    assert_eq!(fresh.current().unwrap().id, 3);
    assert_eq!(fresh.pinned, Some(2));
    assert!(fresh.failures && fresh.query == "c" && fresh.page == Page::History);
    fresh.rows.retain(|r| r.id != 2);
    fresh.restore_context(&old);
    assert!(fresh.pinned.is_none() && fresh.message.contains("cleared"));
    let mut other = sample();
    other.projects.push(("b".into(), "other".into()));
    other.restore_context(&old);
    assert!(other.pinned.is_none() && other.query.is_empty() && !other.failures);
}

#[test]
fn broken_newest_project_keeps_healthy_history_accessible() {
    let dir = tempfile::tempdir().unwrap();
    let db = rusqlite::Connection::open(dir.path().join("whychanged.sqlite3")).unwrap();
    db.pragma_update(None, "user_version", crate::storage::SCHEMA_VERSION)
        .unwrap();
    db.execute_batch(
        "CREATE TABLE projects(project_id TEXT, root_path TEXT);
        CREATE TABLE executions(id INTEGER, project_id TEXT, command_label TEXT,
            started_at INTEGER, duration_ms INTEGER, exit_code INTEGER);
        INSERT INTO projects VALUES ('a','/older'),('b','/newest');
        INSERT INTO executions VALUES (1,'a','cargo',1,20,0),(2,'b','private-canary',2,-1,1);",
    )
    .unwrap();
    drop(db);
    let mut app = App::default();
    app.reload_from(Storage::browse(dir.path()));
    let screen = render(&mut app, 100, 20);
    assert!(screen.contains("Cannot read local history"));
    assert!(!screen.contains("private-canary"));
    app.key(Char('p'));
    let picker = render(&mut app, 100, 20);
    assert!(picker.contains("/newest") && picker.contains("/older"));
    app.key(Down);
    app.key(Enter);
    assert_eq!(app.current().unwrap().command, "cargo");
    assert!(app.message.is_empty());
}

#[test]
fn narrow_picker_preserves_distinct_wide_path_endings() {
    let mut app = App::default();
    for suffix in ["甲", "乙"] {
        app.projects.push((
            suffix.into(),
            format!("/開発環境/共有作業場所/利用者/試験用/案件{suffix}"),
        ));
    }
    app.key(Char('p'));
    for width in [36, 40, 44] {
        let screen = render(&mut app, width, 14);
        assert!(screen.contains('甲') && screen.contains('乙'), "{screen}");
        assert_eq!(screen.matches('…').count(), 2);
    }
}

#[test]
fn all_initial_locales_render_help_and_history_at_minimum_width() {
    for code in [
        "en", "th", "zh-CN", "zh-TW", "ja", "ko", "es", "fr", "de", "pt-BR", "ru", "vi", "id",
        "tr", "pl",
    ] {
        let mut app = sample();
        app.locale = Locale::resolve(code).unwrap();
        assert_eq!(app.locale.language().code, code);
        app.rows[0].command = "cargo test -- café-e\u{301}-案件".into();
        for width in [36, 60, 110] {
            let screen = render(&mut app, width, 16);
            assert!(screen.contains("cargo test"), "{code}: {screen}");
            assert!(screen.contains("l "), "{code}: {screen}");
        }
        app.key(Char('?'));
        let help = render(&mut app, 36, 10);
        assert!(help.contains("Tab") && help.contains("↑"), "{code}: {help}");
        app.key(End);
        assert!(render(&mut app, 36, 10).contains("? / q"));
    }
}

#[test]
fn language_shortcuts_work_without_interfering_with_search() {
    for shortcut in [Char('l'), Char('L')] {
        let mut app = sample();
        app.key(shortcut);
        assert!(app.page == Page::Language);
        app.key(shortcut);
        assert!(app.page == Page::Overview);

        app.key(Char('/'));
        app.key(shortcut);
        assert!(app.page == Page::History && app.editing);
        assert_eq!(app.query, if shortcut == Char('l') { "l" } else { "L" });
    }
}

#[test]
fn picker_switches_language_and_replaces_persisted_preference() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prefs/tui-preferences.json");
    let mut app = sample();
    app.preference = Some(path.clone());
    assert!(!path.exists());
    app.key(Char('L'));
    assert!(app.page == Page::Language);
    let thai = Locale::resolve("th-TH").unwrap();
    let index = Locale::all().position(|locale| locale == thai).unwrap() + 1;
    for _ in 0..index {
        app.key(Down);
    }
    assert!(render(&mut app, 36, 10).contains("ไทย"));
    app.key(Enter);
    assert!(app.page == Page::Overview);
    assert_eq!(app.locale, thai);
    assert_eq!(
        preferences::Preferences::load(
            &path,
            &dir.path().join("missing"),
            &dir.path().join("missing-beta")
        )
        .locale(),
        Some(thai)
    );

    app.reload_from(Ok(None));
    assert_eq!(app.locale, thai);
    app.key(Char('L'));
    app.key(Home);
    app.key(Esc);
    assert_eq!(
        preferences::Preferences::load(
            &path,
            &dir.path().join("missing"),
            &dir.path().join("missing-beta")
        )
        .locale(),
        Some(thai)
    );
    app.key(Char('L'));
    app.key(Home);
    app.key(Enter);
    assert_eq!(app.language_choice, 0);
    assert_eq!(
        preferences::Preferences::load(
            &path,
            &dir.path().join("missing"),
            &dir.path().join("missing-beta")
        )
        .locale(),
        None
    );
}

#[test]
fn resolves_posix_and_bcp47_tags() {
    for (input, expected) in [
        ("zh_HK.UTF-8", "zh-TW"),
        ("zh-Hans-TW", "zh-CN"),
        ("zh-hant-HK", "zh-TW"),
        ("zh_SG", "zh-CN"),
        ("pt_BR.UTF-8", "pt-BR"),
        ("es-MX", "es"),
        ("de_DE.UTF-8@euro", "de"),
        ("C.UTF-8", "en"),
        ("POSIX", "en"),
    ] {
        assert_eq!(Locale::resolve(input).unwrap().language().code, expected);
    }
    assert_eq!(Locale::resolve("zz-ZZ"), None);
    assert_eq!(
        Locale::resolve("zz-ZZ").unwrap_or_default(),
        Locale::default()
    );
}

#[test]
fn unicode_truncation_preserves_display_columns_and_clusters() {
    assert_eq!(view::clip("e\u{301}中Z", 3), "e\u{301}…");
    assert_eq!(view::clip("中A", 2), "…");
    assert_eq!(view::path_tail("/projects/e\u{301}甲", 4), "…e\u{301}甲");
    assert_eq!(view::clip("ก\u{0e49}中Z", 3), "ก\u{0e49}…");
}

#[test]
fn navigation_keeps_full_labels_at_the_single_row_threshold() {
    for width in [46, 47, 48] {
        let screen = render(&mut sample(), width, 16);
        for label in ["1 Overview", "2 History", "3 Timeline", "p Projects"] {
            assert!(screen.contains(label), "{width}: {screen}");
        }
    }
}

fn render_setup(setup: &mut setup::Setup, width: u16, height: u16) -> (bool, String) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let mut usable = false;
    terminal
        .draw(|frame| usable = view::draw_setup(frame, setup))
        .unwrap();
    let text = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    (usable, text)
}

#[test]
fn beta_confirmation_requires_explicit_selection_and_handles_resize() {
    use setup::{Action, Setup, Step};

    let mut app = App::default();
    let mut setup = Setup::new(app.customization());
    assert_eq!(setup.key(Enter, true, &mut app), Action::Exit);
    assert_eq!(setup.key(Tab, false, &mut app), Action::Wait);
    assert!(!setup.continue_selected);
    assert_eq!(setup.key(Esc, false, &mut app), Action::Exit);
    let (usable, text) = render_setup(&mut setup, 36, 10);
    assert!(usable);
    assert!(text.contains("Welcome") && text.contains("Exit"));
    let (_, text) = render_setup(&mut setup, 60, 14);
    assert!(text.contains("https://github.com/TigerWorksOSS/whychanged/issues"));
    assert_eq!(setup.key(Left, true, &mut app), Action::Wait);
    assert_eq!(setup.key(Enter, false, &mut app), Action::Wait);
    assert!(matches!(setup.step, Step::Welcome));
    assert_eq!(setup.key(Enter, true, &mut app), Action::Wait);
    assert!(matches!(setup.step, Step::Pick(_)));
    assert!(render(&mut App::default(), 80, 24).contains("BETA"));
}

#[test]
fn beta_acceptance_is_persistent_and_corruption_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data/tui-beta");
    assert!(!beta_accepted(&path));
    save_beta_acceptance(&path).unwrap();
    assert!(beta_accepted(&path));
    std::fs::write(&path, "accepted-v1 garbage").unwrap();
    assert!(!beta_accepted(&path));
    save_beta_acceptance(&path).unwrap();
    assert!(beta_accepted(&path));
    assert!(save_beta_acceptance(&dir.path().join("data")).is_err());
}

#[test]
fn missing_empty_and_populated_history_refresh_without_writes() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing");
    let mut app = App::default();
    app.reload_from(Storage::browse(&missing));
    let screen = render(&mut app, 80, 24);
    assert!(screen.contains("No history yet") && screen.contains("whychanged run -- cargo test"));
    assert!(screen.contains("Then press r to refresh") && !screen.contains("Cannot read"));
    assert!(!missing.exists());

    std::fs::create_dir(&missing).unwrap();
    let path = missing.join("whychanged.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.pragma_update(None, "user_version", crate::storage::SCHEMA_VERSION)
        .unwrap();
    db.execute_batch(
        "CREATE TABLE projects(project_id TEXT, root_path TEXT);
        CREATE TABLE executions(id INTEGER, project_id TEXT, command_label TEXT,
        started_at INTEGER, duration_ms INTEGER, exit_code INTEGER);",
    )
    .unwrap();
    let before = std::fs::read(&path).unwrap();
    app.reload_from(Storage::browse(&missing));
    assert!(render(&mut app, 80, 24).contains("No history yet"));
    assert!(app.message.is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), before);

    db.execute_batch(
        "INSERT INTO projects VALUES ('a','/project');
        INSERT INTO executions VALUES (1,'a','cargo test',1,20,0);",
    )
    .unwrap();
    app.reload_from(Storage::browse(&missing));
    let screen = render(&mut app, 80, 24);
    assert!(screen.contains("cargo test") && !screen.contains("No history yet"));
    assert!(app.message.is_empty());
}

#[test]
fn broken_database_and_incompatible_schema_remain_errors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("whychanged.sqlite3");
    for content in [&b"private-canary is not a database"[..], &b""[..]] {
        std::fs::write(&path, content).unwrap();
        let before = std::fs::read(&path).unwrap();
        let mut app = App::default();
        app.reload_from(Storage::browse(dir.path()));
        let screen = render(&mut app, 80, 24);
        assert!(
            screen.contains("History unavailable") && screen.contains("Cannot read local history")
        );
        assert!(!screen.contains("private-canary") && !screen.contains("No history yet"));
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(Storage::browse(dir.path()).is_err());
}

#[cfg(unix)]
#[test]
fn inaccessible_history_is_not_empty() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let restricted = dir.path().join("restricted");
    std::fs::create_dir(&restricted).unwrap();
    std::fs::set_permissions(&restricted, std::fs::Permissions::from_mode(0o000)).unwrap();
    let result = Storage::browse(&restricted);
    std::fs::set_permissions(&restricted, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut app = App::default();
    app.reload_from(result);
    let screen = render(&mut app, 80, 24);
    assert!(screen.contains("Cannot read local history"));
    assert!(!screen.contains("No history yet"));
}

#[test]
fn empty_history_remains_usable_at_minimum_size() {
    let mut app = App::default();
    let screen = render(&mut app, 36, 10);
    assert!(screen.contains("No history yet"));
    assert!(screen.contains("whychanged run -- cargo test"));
    assert!(screen.contains("Then press r to refresh"));
}

#[test]
fn failed_refresh_of_empty_database_shows_unavailable_until_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("whychanged.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.pragma_update(None, "user_version", crate::storage::SCHEMA_VERSION)
        .unwrap();
    db.execute_batch(
        "CREATE TABLE projects(project_id TEXT, root_path TEXT);
        CREATE TABLE executions(id INTEGER, project_id TEXT, command_label TEXT,
        started_at INTEGER, duration_ms INTEGER, exit_code INTEGER);",
    )
    .unwrap();
    let mut app = App::default();
    app.reload_from(Storage::browse(dir.path()));
    assert!(app.db.is_some() && app.rows.is_empty());
    app.reload_from(Err(std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "private-canary",
    )
    .into()));
    app.key(Down);
    let screen = render(&mut app, 80, 24);
    assert!(screen.contains("History unavailable"));
    assert!(!screen.contains("No matches") && !screen.contains("private-canary"));
    app.reload_from(Storage::browse(dir.path()));
    assert!(render(&mut app, 80, 24).contains("No history yet"));
    assert!(!app.history_unavailable);
}

#[test]
fn theme_picker_previews_cancels_and_persists() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prefs.json");
    let missing = dir.path().join("missing");
    let mut app = sample();
    app.preference = Some(path.clone());
    app.key(Char('t'));
    assert!(app.page == Page::Theme);
    app.key(Down);
    assert_eq!(app.theme, Theme::Light);
    assert!(render(&mut app, 36, 10).contains("Light"));
    app.key(Esc);
    assert_eq!(app.theme, Theme::Default);
    assert!(!path.exists());
    app.key(Char('t'));
    app.key(End);
    assert_eq!(app.theme, Theme::Monochrome);
    app.key(Enter);
    assert!(app.page == Page::Overview);
    assert_eq!(
        Preferences::load(&path, &missing, &missing).theme(),
        Theme::Monochrome
    );
    app.reload_from(Ok(None));
    assert_eq!(app.theme, Theme::Monochrome);
}

#[test]
fn preferences_migrate_and_survive_invalid_values() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prefs.json");
    let language = dir.path().join("tui-language");
    let beta = dir.path().join("tui-beta");
    std::fs::write(&language, "th\n").unwrap();
    std::fs::write(&beta, "accepted-v1\n").unwrap();
    let prefs = Preferences::load(&path, &language, &beta);
    assert_eq!(prefs.locale(), Locale::resolve("th"));
    assert!(prefs.beta_accepted);
    prefs.save(&path).unwrap();
    std::fs::write(&path, r#"{"language":"fr","theme":42}"#).unwrap();
    let prefs = Preferences::load(&path, &language, &beta);
    assert_eq!(prefs.locale(), Locale::resolve("fr"));
    assert_eq!(prefs.theme(), Theme::Default);
    std::fs::write(&path, "broken").unwrap();
    assert_eq!(
        Preferences::load(&path, &language, &beta).locale(),
        Locale::resolve("th")
    );
}

#[test]
fn preference_save_failure_allows_retry_continue_or_exit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("blocked");
    std::fs::create_dir(&path).unwrap();
    let mut app = sample();
    app.preference = Some(path.clone());
    app.key(Char('t'));
    app.key(Down);
    app.key(Enter);
    assert!(app.page == Page::SaveError);
    app.key(Char('r'));
    assert!(app.page == Page::SaveError);
    app.key(Char('c'));
    assert!(app.page == Page::Overview);
    assert_eq!(app.theme, Theme::Light);
    app.key(Char('t'));
    app.key(Enter);
    assert!(!app.key(Char('e')));
    std::fs::remove_dir(path).unwrap();
    app.key(Char('r'));
    assert!(app.page == Page::Overview);
}

#[test]
fn every_theme_renders_status_and_selection_at_small_size() {
    for theme in Theme::ALL {
        let mut app = sample();
        app.theme = theme;
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| view::draw(f, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
        assert!(text.contains("cargo") && text.contains("npm"));
        let marker = buffer
            .content
            .iter()
            .find(|cell| cell.symbol() == "›")
            .unwrap();
        assert!(marker.modifier.contains(ratatui::style::Modifier::REVERSED));
        assert!(render(&mut app, 36, 10).contains("cargo"));
        assert!(render(&mut app, 20, 5).contains("Resize"));
    }
}

#[test]
fn theme_shortcut_is_visible_in_footer_and_help() {
    let mut app = sample();
    assert!(render(&mut app, 100, 24).contains("t theme"));
    assert!(render(&mut app, 36, 10).contains("t  ↑↓"));
    app.key(Char('?'));
    assert!(render(&mut app, 100, 30).contains("Choose theme"));
}

#[test]
fn save_error_ignores_language_shortcut_and_preserves_return_page() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("blocked");
    std::fs::create_dir(&path).unwrap();
    let mut app = sample();
    app.preference = Some(path.clone());
    app.key(Char('t'));
    app.key(Enter);
    assert!(app.page == Page::SaveError);
    app.key(Char('l'));
    assert!(app.page == Page::SaveError);
    assert!(render(&mut app, 36, 10).contains("continue"));
    std::fs::remove_dir(path).unwrap();
    app.key(Char('r'));
    assert!(app.page == Page::Overview);
}

#[test]
fn language_shortcut_cannot_save_a_theme_preview() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prefs.json");
    let missing = dir.path().join("missing");
    let mut app = sample();
    app.preference = Some(path.clone());
    app.save_preferences().unwrap();
    app.key(Char('t'));
    app.key(Down);
    assert_eq!(app.theme, Theme::Light);
    for key in [Char('l'), Char('L')] {
        app.key(key);
        assert!(app.page == Page::Theme);
        assert_eq!(app.theme, Theme::Light);
    }
    app.key(Esc);
    assert_eq!(app.theme, Theme::Default);
    app.key(Char('l'));
    assert!(app.page == Page::Language);
    app.key(Enter);
    assert!(app.page == Page::Overview);
    assert_eq!(
        Preferences::load(&path, &missing, &missing).theme(),
        Theme::Default
    );
}

#[test]
fn concurrent_preference_saves_preserve_unrelated_and_future_fields() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prefs.json");
    let missing = dir.path().join("missing");
    std::fs::write(
        &path,
        r#"{"language":"fr","theme":"future-theme","beta_accepted":true,"onboarding":true}"#,
    )
    .unwrap();

    let mut session_lang = sample();
    session_lang.preference = Some(path.clone());
    let mut session_theme = sample();
    session_theme.preference = Some(path.clone());

    // Changing language preserves unknown future theme, beta_accepted, and extra fields.
    session_lang.key(Char('l'));
    let ja = Locale::resolve("ja").unwrap();
    let ja_index = Locale::all().position(|l| l == ja).unwrap() + 1;
    for _ in 0..ja_index {
        session_lang.key(Down);
    }
    session_lang.key(Enter);
    let after_lang = Preferences::load(&path, &missing, &missing);
    assert_eq!(after_lang.locale(), Some(ja));
    assert_eq!(
        after_lang.theme,
        Some(serde_json::Value::String("future-theme".into()))
    );
    assert!(after_lang.beta_accepted);
    assert_eq!(
        after_lang.extra.get("onboarding"),
        Some(&serde_json::Value::Bool(true))
    );

    // A second session changing theme does not overwrite the language saved by the first.
    session_theme.key(Char('t'));
    session_theme.key(Down);
    session_theme.key(Down);
    assert_eq!(session_theme.theme, Theme::Nord);
    session_theme.key(Enter);
    let after_theme = Preferences::load(&path, &missing, &missing);
    assert_eq!(after_theme.locale(), Some(ja));
    assert_eq!(after_theme.theme(), Theme::Nord);
    assert!(after_theme.beta_accepted);
    assert_eq!(
        after_theme.extra.get("onboarding"),
        Some(&serde_json::Value::Bool(true))
    );
}

#[test]
fn invalid_field_types_do_not_discard_other_preferences() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prefs.json");
    let missing = dir.path().join("missing");

    std::fs::write(
        &path,
        r#"{"language":123,"theme":"nord","beta_accepted":"yes","future":1}"#,
    )
    .unwrap();
    let prefs = Preferences::load(&path, &missing, &missing);
    assert_eq!(prefs.locale(), None);
    assert_eq!(prefs.theme(), Theme::Nord);
    assert!(!prefs.beta_accepted);
    assert_eq!(prefs.extra.get("future"), Some(&serde_json::json!(1)));
}

#[test]
fn settings_preview_cancel_save_and_reset_preserve_history_context() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tui-preferences.json");
    std::fs::write(&path, r#"{"beta_accepted":true,"future":1}"#).unwrap();
    let mut app = sample();
    app.preference = Some(path.clone());
    for key in [Char('2'), Char('/'), Char('c'), Enter, End, Char('b')] {
        app.key(key);
    }
    for key in [Char('s'), Char('j'), Enter, End] {
        app.key(key);
    }
    let screen = render(&mut app, 36, 10);
    assert!(screen.contains("Monochrome"));
    assert!(screen.contains("PASS") && screen.contains("FAIL"));
    assert_eq!(app.theme, Theme::Default);
    for key in [Esc, Esc] {
        app.key(key);
    }
    assert!(app.page == Page::History);
    assert_eq!(app.query, "c");
    assert_eq!(app.current().unwrap().id, 1);
    assert_eq!(app.pinned, Some(1));

    for key in [
        Char('s'),
        Enter,
        Down,
        Enter,
        Down,
        Enter,
        End,
        Enter,
        Down,
        Enter,
    ] {
        app.key(key);
    }
    assert!(app.page == Page::History);
    let missing = dir.path().join("missing");
    let prefs = Preferences::load(&path, &missing, &missing);
    assert_eq!(prefs.locale(), language_at(1));
    assert_eq!(prefs.theme(), Theme::Monochrome);
    assert!(prefs.beta_accepted);
    assert_eq!(prefs.extra.get("future"), Some(&serde_json::json!(1)));

    for key in [Char('s'), End, Enter] {
        app.key(key);
    }
    assert_eq!(app.settings.draft.language, 0);
    assert_eq!(app.settings.draft.theme, Theme::Default);
    assert_eq!(app.theme, Theme::Monochrome);
    for key in [Up, Up, Enter] {
        app.key(key);
    }
    let prefs = Preferences::load(&path, &missing, &missing);
    assert_eq!(prefs.locale(), None);
    assert_eq!(prefs.theme(), Theme::Default);
}

#[test]
fn settings_is_discoverable_and_failed_save_keeps_draft_for_retry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tui-preferences.json");
    std::fs::create_dir(&path).unwrap();
    let mut app = App {
        preference: Some(path.clone()),
        ..App::default()
    };
    assert!(render(&mut app, 36, 10).contains("s Settings"));
    for key in [Char('/'), Char('s'), Char('l'), Char('L')] {
        app.key(key);
    }
    assert_eq!(app.query, "slL");
    for key in [Esc, Char('?')] {
        app.key(key);
    }
    assert!(render(&mut app, 36, 10).contains("Settings"));
    for key in [Char('s'), Down, Enter, Down, Enter, Down, Enter] {
        app.key(key);
    }
    assert!(app.page == Page::Settings);
    assert!(app.settings.save_failed);
    assert_eq!(app.theme, Theme::Default);
    assert_eq!(app.settings.draft.theme, Theme::Light);
    std::fs::remove_dir(&path).unwrap();
    app.key(Enter);
    assert!(app.page == Page::Help);
    assert_eq!(app.theme, Theme::Light);
}

#[test]
fn settings_picker_scrolls_in_a_localized_small_terminal() {
    let locale = Locale::resolve("ja").unwrap();
    let mut app = App {
        language_choice: Locale::all().position(|item| item == locale).unwrap() + 1,
        locale,
        ..App::default()
    };
    for key in [Char('s'), Enter, End] {
        app.key(key);
    }
    let last = Locale::all().last().unwrap().language().code;
    assert!(render(&mut app, 36, 10).contains(last));
    assert!(render(&mut app, 35, 9).contains("36"));
    app.key(Esc);
    assert!(app.settings.picker.is_none());
    let screen = render(&mut app, 36, 10);
    assert!(contains_rendered_text(&screen, "設定"), "{screen:?}");
}

#[test]
fn setup_back_and_skip_leave_choices_staged_until_confirmation() {
    use setup::{Action, Setup, Step};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tui-preferences.json");
    let missing = dir.path().join("missing");
    let mut app = App {
        preference: Some(path.clone()),
        ..App::default()
    };
    let mut setup = Setup::new(app.customization());
    for key in [Tab, Enter, Down, Enter, End] {
        assert_eq!(setup.key(key, true, &mut app), Action::Wait);
    }
    let (usable, text) = render_setup(&mut setup, 36, 10);
    assert!(usable && text.contains("Monochrome") && text.contains("Skip"));
    assert_ne!(setup.draft.language, 0);
    assert_eq!(setup.draft.theme, Theme::Default);
    for key in [Esc, Esc] {
        assert_eq!(setup.key(key, false, &mut app), Action::Wait);
    }
    assert!(matches!(setup.step, Step::Welcome));
    assert_eq!(setup.key(Enter, true, &mut app), Action::Exit);
    assert!(!path.exists());

    let mut setup = Setup::new(app.customization());
    for key in [Tab, Enter, Char('s'), Char('s')] {
        assert_eq!(setup.key(key, true, &mut app), Action::Wait);
    }
    assert!(matches!(setup.step, Step::Confirm));
    assert!(!path.exists());
    let (usable, _) = render_setup(&mut setup, 35, 9);
    assert!(!usable);
    assert_eq!(setup.key(Enter, usable, &mut app), Action::Wait);
    assert!(!path.exists());
    let (usable, text) = render_setup(&mut setup, 36, 10);
    assert!(text.contains("Save") && text.contains("Back") && text.contains("Exit"));
    assert_eq!(setup.key(Enter, usable, &mut app), Action::Done);
    let prefs = Preferences::load(&path, &missing, &missing);
    assert!(prefs.has_beta_acknowledgement());
    assert_eq!(prefs.locale(), None);
    assert_eq!(prefs.theme(), Theme::Default);
}

#[test]
fn setup_failed_write_can_exit_or_retry_without_losing_choices_or_history() {
    use setup::{Action, Setup};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tui-preferences.json");
    let legacy_language = dir.path().join("tui-language");
    let legacy_beta = dir.path().join("tui-beta");
    let history = dir.path().join("whychanged.sqlite3");
    std::fs::write(&history, b"history fixture").unwrap();
    std::fs::write(&legacy_language, b"ja\n").unwrap();
    std::fs::write(&legacy_beta, b"accepted-v1 garbage").unwrap();
    std::fs::create_dir(&path).unwrap();
    let prefs = Preferences::load(&path, &legacy_language, &legacy_beta);
    assert!(!prefs.has_beta_acknowledgement());
    let mut app = App {
        preference: Some(path.clone()),
        language_choice: Locale::all()
            .position(|l| Some(l) == prefs.locale())
            .unwrap()
            + 1,
        locale: prefs.locale().unwrap(),
        ..App::default()
    };
    let mut setup = Setup::new(app.customization());
    for key in [Tab, Enter, Char('s'), End, Enter, Enter] {
        assert_eq!(setup.key(key, true, &mut app), Action::Wait);
    }

    assert!(setup.save_failed);
    assert_eq!(setup.draft.theme, Theme::Monochrome);
    assert_eq!(app.theme, Theme::Default);
    let screen = render_setup(&mut setup, 36, 10).1;
    assert!(
        contains_rendered_text(&screen, "設定を保存できませんでした"),
        "{screen:?}"
    );
    assert_eq!(setup.key(Char('q'), true, &mut app), Action::Exit);
    assert_eq!(std::fs::read(&history).unwrap(), b"history fixture");
    assert_eq!(std::fs::read(&legacy_language).unwrap(), b"ja\n");
    assert!(path.is_dir());

    std::fs::remove_dir(&path).unwrap();
    assert_eq!(setup.key(Enter, true, &mut app), Action::Done);
    let prefs = Preferences::load(&path, &legacy_language, &legacy_beta);
    assert!(prefs.has_beta_acknowledgement());
    assert_eq!(prefs.locale(), Locale::resolve("ja"));
    assert_eq!(prefs.theme(), Theme::Monochrome);
    assert_eq!(std::fs::read(&history).unwrap(), b"history fixture");
}

#[test]
fn setup_acknowledgement_supports_legacy_and_rejects_unknown_versions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tui-preferences.json");
    let language = dir.path().join("tui-language");
    let beta = dir.path().join("tui-beta");
    std::fs::write(
        &path,
        r#"{"language":"fr","theme":"nord","beta_acknowledgement":99}"#,
    )
    .unwrap();
    assert!(!Preferences::load(&path, &language, &beta).has_beta_acknowledgement());
    save_beta_acceptance(&beta).unwrap();
    let prefs = Preferences::load(&path, &language, &beta);
    assert!(prefs.has_beta_acknowledgement());
    assert_eq!(prefs.locale(), Locale::resolve("fr"));
    assert_eq!(prefs.theme(), Theme::Nord);
    std::fs::remove_file(&beta).unwrap();
    std::fs::write(&path, r#"{"beta_accepted":true}"#).unwrap();
    assert!(Preferences::load(&path, &language, &beta).has_beta_acknowledgement());
}

#[test]
fn session_only_theme_does_not_leak_into_first_language_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tui-preferences.json");
    std::fs::create_dir(&path).unwrap();
    let mut app = App {
        preference: Some(path.clone()),
        ..App::default()
    };
    for key in [Char('t'), Down, Enter, Char('c')] {
        app.key(key);
    }
    assert_eq!(app.theme, Theme::Light);
    std::fs::remove_dir(&path).unwrap();
    for key in [Char('l'), Down, Enter] {
        app.key(key);
    }
    let missing = dir.path().join("missing");
    let prefs = Preferences::load(&path, &missing, &missing);
    assert_eq!(prefs.theme(), Theme::Default);
    assert!(prefs.locale().is_some());
    assert_eq!(app.theme, Theme::Light);
}

#[test]
fn setup_save_failure_can_continue_for_session_without_acknowledging() {
    use setup::{Action, Setup, Step};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tui-preferences.json");
    let legacy_language = dir.path().join("tui-language");
    let legacy_beta = dir.path().join("tui-beta");
    let history = dir.path().join("whychanged.sqlite3");
    std::fs::write(&history, b"history fixture").unwrap();
    std::fs::write(&legacy_language, b"ja\n").unwrap();
    std::fs::write(&legacy_beta, b"accepted-v1 invalid").unwrap();
    std::fs::create_dir(&path).unwrap();

    let mut app = App {
        preference: Some(path.clone()),
        locale: Locale::resolve("ja").unwrap(),
        ..App::default()
    };
    let mut setup = Setup::new(app.customization());
    for key in [Tab, Enter, Char('s'), Char('s')] {
        assert_eq!(setup.key(key, true, &mut app), Action::Wait);
    }
    assert!(matches!(setup.step, Step::Confirm));
    setup.draft = Draft {
        language: Locale::all()
            .position(|locale| locale.language().code == "fr")
            .unwrap()
            + 1,
        theme: Theme::Nord,
    };

    assert_eq!(setup.key(Enter, true, &mut app), Action::Wait);
    assert!(setup.save_failed);
    let screen = render_setup(&mut setup, 36, 10).1;
    assert!(contains_rendered_text(
        &screen,
        "Préférences non enregistrées"
    ));
    assert!(contains_rendered_text(&screen, "Réessayer"));
    assert!(contains_rendered_text(&screen, "Utiliser pour la session"));

    assert_eq!(setup.key(Char('c'), true, &mut app), Action::Done);
    assert_eq!(app.theme, Theme::Nord);
    assert_eq!(app.locale, Locale::resolve("fr").unwrap());
    assert!(path.is_dir());
    assert_eq!(std::fs::read(&history).unwrap(), b"history fixture");

    let prefs = Preferences::load(&path, &legacy_language, &legacy_beta);
    assert!(!prefs.has_beta_acknowledgement());
    assert_eq!(prefs.locale(), Locale::resolve("ja"));
    assert_eq!(prefs.theme(), Theme::Default);
}

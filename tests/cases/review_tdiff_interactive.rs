use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui_core::backend::TestBackend;
use ratatui_core::terminal::Terminal;
use serde_json::{json, Value};
use soda_rs::review_display::project_captured_files;
use soda_rs::review_export::{ReviewMessageRole, ReviewTaskStatus};
use soda_rs::review_live_watch::{watch_review_path, ReviewLiveSession, REVIEW_WATCH_DEBOUNCE};
use soda_rs::review_tdiff_interactive::{
    action_requires_confirmation, apply_thread_command, build_action, command_for_key,
    format_live_status, poll_live_watch, render_app, review_terminal_layout, sigterm_outcome,
    thread_overlay_rows, with_terminal_session, ActionInput, FocusPane, InteractiveCommand,
    InteractiveRunOutcome, ReviewFileNavigation, ReviewSelection, ReviewThreadPanel,
    ReviewViewport, TdiffApp, TdiffModal, TdiffTheme, TerminalControl, TerminalLifecycle,
    TerminalSessionState,
};
use soda_ui_contract::VisualRow;
use uuid::Uuid;

struct TempSodaRepo {
    base: std::path::PathBuf,
    root: std::path::PathBuf,
}

impl TempSodaRepo {
    fn new(initial_files: &[(&str, &str)]) -> Self {
        let base = std::env::temp_dir().join(format!("soda-tdiff-tui-{}", Uuid::new_v4()));
        let root = base.join("repo");
        let home = base.join("home");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("empty.gitconfig"), "").unwrap();

        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repo = git2::Repository::init_opts(&root, &options).unwrap();
        {
            let mut config = repo.config().unwrap();
            config.set_str("user.name", "Tdiff Test").unwrap();
            config
                .set_str("user.email", "tdiff@example.invalid")
                .unwrap();
            config.set_bool("core.autocrlf", false).unwrap();
        }
        for (rel, content) in initial_files {
            let full = root.join(rel);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(full, content).unwrap();
        }
        {
            let mut index = repo.index().unwrap();
            index
                .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
                .unwrap();
            let tree_id = index.write_tree().unwrap();
            let tree = repo.find_tree(tree_id).unwrap();
            let sig = git2::Signature::new(
                "Tdiff Test",
                "tdiff@example.invalid",
                &git2::Time::new(1_700_000_000, 0),
            )
            .unwrap();
            repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
                .unwrap();
        }
        let (code, stdout, stderr) =
            crate::support::native_cli::run_in_process_cli(&root, &home, ["init"]);
        assert_eq!(code, 0, "sd init failed: {stdout}\n{stderr}");
        Self { base, root }
    }

    fn write(&self, rel: &str, content: &str) {
        let full = self.root.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(full, content).unwrap();
    }
}

impl Drop for TempSodaRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

#[test]
fn maps_navigation_reload_exit_and_action_keys() {
    for (code, expected) in [
        (KeyCode::Char('j'), InteractiveCommand::Next),
        (KeyCode::Char('k'), InteractiveCommand::Previous),
        (KeyCode::Char('q'), InteractiveCommand::Exit),
        (KeyCode::Esc, InteractiveCommand::Exit),
        (KeyCode::Char('u'), InteractiveCommand::Reload),
        (KeyCode::Char('a'), InteractiveCommand::Assign),
        (KeyCode::Char('c'), InteractiveCommand::Chunk),
        (KeyCode::Char('r'), InteractiveCommand::Revert),
        (KeyCode::Char('R'), InteractiveCommand::RevertChangelist),
        (KeyCode::Char('s'), InteractiveCommand::SubmitChangelist),
        (KeyCode::Char('o'), InteractiveCommand::ResolveTakeReference),
        (KeyCode::Char('x'), InteractiveCommand::ResolveTakeChunk),
        (KeyCode::Char('t'), InteractiveCommand::ThreadOverlay),
        (KeyCode::Char('n'), InteractiveCommand::ThreadCompose),
        (KeyCode::Char('m'), InteractiveCommand::ThreadReply),
        (KeyCode::Char('y'), InteractiveCommand::ThreadResolve),
        (KeyCode::Char('d'), InteractiveCommand::ThreadAbandon),
    ] {
        assert_eq!(
            command_for_key(KeyEvent::new(code, KeyModifiers::NONE)),
            Some(expected)
        );
    }
    assert_eq!(
        command_for_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        Some(InteractiveCommand::Exit)
    );
}

#[test]
fn maps_content_scrolling_and_live_toggle_keys() {
    for (code, expected) in [
        (KeyCode::Down, InteractiveCommand::ScrollDown),
        (KeyCode::Up, InteractiveCommand::ScrollUp),
        (KeyCode::PageDown, InteractiveCommand::PageDown),
        (KeyCode::PageUp, InteractiveCommand::PageUp),
        (KeyCode::Home, InteractiveCommand::ScrollTop),
        (KeyCode::End, InteractiveCommand::ScrollBottom),
        (KeyCode::Char('L'), InteractiveCommand::ToggleLive),
    ] {
        assert_eq!(
            command_for_key(KeyEvent::new(code, KeyModifiers::NONE)),
            Some(expected)
        );
    }
}

#[test]
fn maps_hierarchy_and_file_search_keys() {
    for (code, expected) in [
        (KeyCode::Char('/'), InteractiveCommand::SearchFiles),
        (KeyCode::Char('['), InteractiveCommand::CollapseDirectory),
        (KeyCode::Char(']'), InteractiveCommand::ExpandDirectory),
    ] {
        assert_eq!(
            command_for_key(KeyEvent::new(code, KeyModifiers::NONE)),
            Some(expected)
        );
    }
}

#[test]
fn projects_nested_duplicate_changelist_files_with_rollups_and_filter_completeness() {
    let review_records = vec![
        json!({
            "kind": "file",
            "path": "src/a.rs",
            "cl": "default",
            "action": "edit",
            "additions": 2,
            "deletions": 1,
            "diff": ""
        }),
        json!({
            "kind": "file",
            "path": "src/a.rs",
            "cl": "review",
            "action": "edit",
            "stats": {"additions": 3, "deletions": 4},
            "diff": ""
        }),
        json!({
            "kind": "file",
            "path": "src/nested/b.rs",
            "cl": "default",
            "action": "add",
            "additions": 5,
            "deletions": 6,
            "diff": ""
        }),
        json!({
            "kind": "file",
            "path": "docs/readme.md",
            "cl": "default",
            "action": "edit",
            "additions": 1,
            "deletions": 0,
            "diff": ""
        }),
    ];
    let mut selection = ReviewSelection::default();
    selection.reconcile(&review_records).unwrap();
    let mut navigation = ReviewFileNavigation::default();

    let collapsed = navigation.project(&review_records, &selection, 20).unwrap();
    assert_eq!(collapsed.total, 4);
    assert_eq!(collapsed.visible, 4);
    assert_eq!(collapsed.completeness, "FILE 1/4");
    assert_eq!(collapsed.rows.len(), 2);
    assert!(collapsed.rows.iter().any(|row| {
        matches!(
            row,
            soda_rs::review_file_navigation::ReviewPathTreeFlatRow::Dir {
                path,
                additions,
                deletions,
                file_count,
                expanded: false,
                ..
            } if path == "src"
                && *additions == 10.0
                && *deletions == 11.0
                && *file_count == 3
        )
    }));

    navigation
        .set_query("review", &review_records, &mut selection)
        .unwrap();
    let filtered = navigation.project(&review_records, &selection, 20).unwrap();
    assert_eq!(filtered.total, 4);
    assert_eq!(filtered.visible, 1);
    assert_eq!(filtered.completeness, "FILE 3/4");
    assert!(filtered.rows.iter().any(|row| {
        matches!(
            row,
            soda_rs::review_file_navigation::ReviewPathTreeFlatRow::Dir {
                path,
                additions,
                deletions,
                file_count,
                expanded: true,
                ..
            } if path == "src"
                && *additions == 3.0
                && *deletions == 4.0
                && *file_count == 1
        )
    }));
    assert!(filtered.rows.iter().any(|row| {
        matches!(
            row,
            soda_rs::review_file_navigation::ReviewPathTreeFlatRow::File {
                entry,
                additions,
                deletions,
                ..
            } if entry.path == "src/a.rs"
                && entry.cl == "review"
                && *additions == 3.0
                && *deletions == 4.0
        )
    }));
}

#[test]
fn navigates_files_while_the_tree_is_collapsed_or_filtered() {
    let review_records = records(&[
        ("src/a.rs", "default"),
        ("src/a.rs", "review"),
        ("src/nested/b.rs", "default"),
        ("docs/readme.md", "default"),
    ]);
    let mut selection = ReviewSelection::default();
    selection.reconcile(&review_records).unwrap();
    let mut navigation = ReviewFileNavigation::default();

    let collapsed = navigation.project(&review_records, &selection, 20).unwrap();
    assert_eq!(collapsed.rows.len(), 2);
    navigation
        .move_selection(&review_records, &mut selection, 1)
        .unwrap();
    assert_eq!(
        selection.selected(&review_records).unwrap().unwrap()["path"],
        "src/a.rs"
    );
    assert_eq!(
        selection.selected(&review_records).unwrap().unwrap()["cl"],
        "default"
    );

    navigation
        .set_query("src/a.rs", &review_records, &mut selection)
        .unwrap();
    navigation
        .move_selection(&review_records, &mut selection, 1)
        .unwrap();
    assert_eq!(
        selection.selected(&review_records).unwrap().unwrap()["path"],
        "src/a.rs"
    );
    assert_eq!(
        selection.selected(&review_records).unwrap().unwrap()["cl"],
        "review"
    );
}

#[test]
fn expands_and_collapses_the_selected_file_hierarchy_one_level_at_a_time() {
    let review_records = records(&[("src/nested/deeper/lib.rs", "default")]);
    let mut selection = ReviewSelection::default();
    selection.reconcile(&review_records).unwrap();
    let mut navigation = ReviewFileNavigation::default();

    assert_eq!(
        navigation
            .project(&review_records, &selection, 20)
            .unwrap()
            .rows
            .len(),
        1
    );
    assert!(navigation
        .expand_selected(&review_records, &selection)
        .unwrap());
    assert_eq!(
        navigation
            .project(&review_records, &selection, 20)
            .unwrap()
            .rows
            .len(),
        2
    );
    assert!(navigation
        .expand_selected(&review_records, &selection)
        .unwrap());
    assert_eq!(
        navigation
            .project(&review_records, &selection, 20)
            .unwrap()
            .rows
            .len(),
        3
    );
    assert!(navigation
        .collapse_selected(&review_records, &selection)
        .unwrap());
    assert_eq!(
        navigation
            .project(&review_records, &selection, 20)
            .unwrap()
            .rows
            .len(),
        2
    );
}

#[test]
fn derives_navigation_and_diff_viewports_from_terminal_size() {
    let wide = review_terminal_layout(90, 24, false);
    assert_eq!(
        wide.navigation_width + wide.separator_width + wide.diff_width,
        90
    );
    assert_eq!(wide.body_height + wide.chrome_height, 24);
    assert!(wide.navigation_width > 0);
    assert!(wide.diff_width > wide.navigation_width);

    let narrow = review_terminal_layout(17, 7, false);
    assert_eq!(
        narrow.navigation_width + narrow.separator_width + narrow.diff_width,
        17
    );
    assert_eq!(narrow.body_height + narrow.chrome_height, 7);

    let overlay = review_terminal_layout(90, 24, true);
    assert_eq!(overlay.navigation_width, wide.navigation_width);
    assert_eq!(overlay.diff_width, wide.diff_width);
    assert!(overlay.body_height < wide.body_height);
    assert_eq!(overlay.body_height + overlay.chrome_height, 24);
}

#[test]
fn thread_controls_mutate_offline_store_and_project_a_visible_panel() {
    let mut panel = ReviewThreadPanel::default();

    assert_eq!(
        apply_thread_command(
            &mut panel,
            InteractiveCommand::ThreadOverlay,
            Some("src/lib.rs"),
            None,
        )
        .unwrap(),
        "threads open"
    );
    let create_status = apply_thread_command(
        &mut panel,
        InteractiveCommand::ThreadCompose,
        Some("src/lib.rs"),
        Some("check this change"),
    )
    .unwrap();
    let task_id = panel.selected_task_id().unwrap().to_owned();
    assert_eq!(create_status, format!("note {task_id}"));

    assert_eq!(panel.threads().len(), 1);
    assert_eq!(
        panel.threads()[0].anchor,
        Some(json!({"file": "src/lib.rs", "line": 1}))
    );
    assert_eq!(
        panel.threads()[0].messages[0].role,
        ReviewMessageRole::Human
    );

    assert_eq!(
        apply_thread_command(
            &mut panel,
            InteractiveCommand::ThreadReply,
            Some("src/lib.rs"),
            Some("follow-up"),
        )
        .unwrap(),
        format!("reply {task_id}")
    );
    let rows = thread_overlay_rows(&panel, Some("src/lib.rs"), 80);
    assert!(rows.iter().any(|row| row.contains("THREADS src/lib.rs:1")));
    assert!(rows
        .iter()
        .any(|row| row.contains(&format!("> {task_id} active check this change"))));
    assert!(rows.iter().any(|row| row.contains("composer follow-up")));
    assert!(rows
        .iter()
        .any(|row| row.contains("n compose   m reply   y resolve   d abandon   t close")));

    assert_eq!(
        apply_thread_command(
            &mut panel,
            InteractiveCommand::ThreadResolve,
            Some("src/lib.rs"),
            Some("done"),
        )
        .unwrap(),
        format!("resolved {task_id}")
    );
    assert_eq!(panel.threads()[0].status, ReviewTaskStatus::Resolved);

    let second_status = apply_thread_command(
        &mut panel,
        InteractiveCommand::ThreadCompose,
        Some("src/lib.rs"),
        Some("obsolete concern"),
    )
    .unwrap();
    let second_id = panel.selected_task_id().unwrap().to_owned();
    assert_eq!(second_status, format!("note {second_id}"));
    assert_eq!(
        apply_thread_command(
            &mut panel,
            InteractiveCommand::ThreadAbandon,
            Some("src/lib.rs"),
            Some("not applicable"),
        )
        .unwrap(),
        format!("abandoned {second_id}")
    );
    assert_eq!(panel.threads()[1].status, ReviewTaskStatus::Abandoned);
}

#[test]
fn retains_and_clamps_scroll_across_refresh() {
    let mut viewport = ReviewViewport::default();
    viewport.apply(InteractiveCommand::ScrollDown, 3, 10);
    assert_eq!(viewport.offset(), 1);
    viewport.apply(InteractiveCommand::PageDown, 3, 10);
    assert_eq!(viewport.offset(), 4);
    viewport.apply(InteractiveCommand::ScrollBottom, 3, 10);
    assert_eq!(viewport.offset(), 7);

    viewport.reconcile(8, 3);
    assert_eq!(viewport.offset(), 5);
    viewport.reconcile(20, 3);
    assert_eq!(viewport.offset(), 5);

    viewport.apply(InteractiveCommand::PageUp, 3, 20);
    assert_eq!(viewport.offset(), 2);
    viewport.apply(InteractiveCommand::ScrollTop, 3, 20);
    assert_eq!(viewport.offset(), 0);
}

#[test]
fn formats_visible_live_on_off_stale_refreshing_and_error_states() {
    let mut live = ReviewLiveSession::new();
    assert_eq!(format_live_status(&live.snapshot()), "Live off");

    live.set_enabled(true);
    assert_eq!(format_live_status(&live.snapshot()), "Live on");

    live.mark_stale("workspace changed");
    assert_eq!(
        format_live_status(&live.snapshot()),
        "Live stale: workspace changed"
    );

    live.begin_refresh();
    assert_eq!(format_live_status(&live.snapshot()), "Live refreshing");

    live.end_refresh_error("watch failed");
    assert_eq!(
        format_live_status(&live.snapshot()),
        "Live error: watch failed"
    );

    live.set_enabled(false);
    assert_eq!(format_live_status(&live.snapshot()), "Live off");
}

#[test]
fn live_poll_observes_a_debounced_filesystem_change() {
    let directory = std::env::temp_dir().join(format!("soda-tdiff-live-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&directory).unwrap();
    let mut handle = watch_review_path(&directory).unwrap();
    fs::write(directory.join("changed.txt"), "changed").unwrap();

    let deadline = Instant::now() + REVIEW_WATCH_DEBOUNCE + Duration::from_secs(5);
    loop {
        if poll_live_watch(&handle).unwrap() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "interactive Live poll did not observe the filesystem change"
        );
    }

    handle.close().unwrap();
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn builds_all_review_app_actions_and_marks_destructive_commands() {
    let selected = json!({
        "kind": "file",
        "path": "src/lib.rs",
        "cl": "review",
        "action": "edit"
    });
    let input = ActionInput {
        changelist: Some("target".to_owned()),
        line: Some("17".to_owned()),
        reference: Some("incoming".to_owned()),
        chunk: Some("chunk-2".to_owned()),
    };
    let cases = [
        (
            InteractiveCommand::Assign,
            json!({"action": "assign", "files": ["src/lib.rs"], "cl": "target"}),
            false,
        ),
        (
            InteractiveCommand::Chunk,
            json!({"action": "chunk", "file": "src/lib.rs", "cl": "target", "line": 17}),
            false,
        ),
        (
            InteractiveCommand::Revert,
            json!({"action": "revert", "files": ["src/lib.rs"]}),
            true,
        ),
        (
            InteractiveCommand::RevertChangelist,
            json!({"action": "revertCl", "cl": "review"}),
            true,
        ),
        (
            InteractiveCommand::SubmitChangelist,
            json!({"action": "submitCl", "cl": "review"}),
            true,
        ),
        (
            InteractiveCommand::ResolveTakeReference,
            json!({"action": "resolveTakeRef", "path": "src/lib.rs", "ref": "incoming"}),
            true,
        ),
        (
            InteractiveCommand::ResolveTakeChunk,
            json!({
                "action": "resolveTakeChunk",
                "path": "src/lib.rs",
                "chunk": "chunk-2",
                "ref": "incoming"
            }),
            true,
        ),
    ];

    for (command, expected, destructive) in cases {
        assert_eq!(build_action(command, &selected, &input).unwrap(), expected);
        assert_eq!(action_requires_confirmation(command), destructive);
    }

    let decimal_prefix = ActionInput {
        changelist: Some("target".to_owned()),
        line: Some("17 trailing".to_owned()),
        ..ActionInput::default()
    };
    assert_eq!(
        build_action(InteractiveCommand::Chunk, &selected, &decimal_prefix).unwrap(),
        json!({"action": "chunk", "file": "src/lib.rs", "cl": "target", "line": 17})
    );
}

#[test]
fn retains_the_selected_file_when_records_reload_in_a_new_order() {
    let first = records(&[
        ("a.txt", "default"),
        ("a.txt", "review"),
        ("b.txt", "review"),
    ]);
    let mut selection = ReviewSelection::default();
    selection.move_by(&first, 1).unwrap();
    assert_eq!(
        selection.selected(&first).unwrap().unwrap()["path"],
        "a.txt"
    );
    assert_eq!(selection.selected(&first).unwrap().unwrap()["cl"], "review");

    let reloaded = records(&[
        ("b.txt", "review"),
        ("a.txt", "review"),
        ("a.txt", "default"),
    ]);
    selection.reconcile(&reloaded).unwrap();

    assert_eq!(selection.index(), 1);
    assert_eq!(
        selection.selected(&reloaded).unwrap().unwrap()["path"],
        "a.txt"
    );
    assert_eq!(
        selection.selected(&reloaded).unwrap().unwrap()["cl"],
        "review"
    );
}

#[test]
fn restores_the_terminal_when_interactive_work_fails() {
    #[derive(Default)]
    struct Terminal {
        entered: usize,
        exited: usize,
    }

    impl TerminalLifecycle for Terminal {
        fn enter(&mut self) -> Result<(), String> {
            self.entered += 1;
            Ok(())
        }

        fn exit(&mut self) -> Result<(), String> {
            self.exited += 1;
            Ok(())
        }
    }

    let mut terminal = Terminal::default();
    let error = with_terminal_session(&mut terminal, |_| -> Result<(), String> {
        Err("review failed".to_owned())
    })
    .unwrap_err();

    assert_eq!(error, "review failed");
    assert_eq!(terminal.entered, 1);
    assert_eq!(terminal.exited, 1);
}

#[test]
fn sigterm_tick_restores_the_terminal_and_returns_exit_143() {
    #[derive(Default)]
    struct Terminal {
        entered: usize,
        exited: usize,
    }

    impl TerminalLifecycle for Terminal {
        fn enter(&mut self) -> Result<(), String> {
            self.entered += 1;
            Ok(())
        }

        fn exit(&mut self) -> Result<(), String> {
            self.exited += 1;
            Ok(())
        }
    }

    let requested = AtomicBool::new(false);
    assert_eq!(sigterm_outcome(&requested), None);
    requested.store(true, Ordering::Relaxed);

    let mut terminal = Terminal::default();
    let outcome = with_terminal_session(&mut terminal, |_| {
        Ok(sigterm_outcome(&requested).expect("SIGTERM flag should stop the terminal loop"))
    })
    .unwrap();

    assert_eq!(outcome, InteractiveRunOutcome::Sigterm);
    assert_eq!(outcome.exit_code(), 143);
    assert_eq!(
        outcome.message(),
        Some("soda: terminal review interrupted by SIGTERM.")
    );
    assert_eq!(terminal.entered, 1);
    assert_eq!(terminal.exited, 1);
}

#[test]
fn partial_enter_restores_all_possible_state_and_failed_exit_can_retry() {
    #[derive(Default)]
    struct Control {
        calls: Vec<&'static str>,
        fail_hide: bool,
        fail_leave_once: bool,
    }

    impl TerminalControl for Control {
        fn enable_raw_mode(&mut self) -> Result<(), String> {
            self.calls.push("enable raw");
            Ok(())
        }

        fn disable_raw_mode(&mut self) -> Result<(), String> {
            self.calls.push("disable raw");
            Ok(())
        }

        fn enter_alternate_screen(&mut self) -> Result<(), String> {
            self.calls.push("enter alternate");
            Ok(())
        }

        fn leave_alternate_screen(&mut self) -> Result<(), String> {
            self.calls.push("leave alternate");
            if self.fail_leave_once {
                self.fail_leave_once = false;
                return Err("leave failed".to_owned());
            }
            Ok(())
        }

        fn hide_cursor(&mut self) -> Result<(), String> {
            self.calls.push("hide cursor");
            if self.fail_hide {
                return Err("hide failed".to_owned());
            }
            Ok(())
        }

        fn show_cursor(&mut self) -> Result<(), String> {
            self.calls.push("show cursor");
            Ok(())
        }

        fn clear_screen(&mut self) -> Result<(), String> {
            self.calls.push("clear screen");
            Ok(())
        }
    }

    let mut partial = TerminalSessionState::default();
    let mut partial_control = Control {
        fail_hide: true,
        ..Control::default()
    };
    assert_eq!(
        partial.enter(&mut partial_control).unwrap_err(),
        "hide failed"
    );
    assert!(!partial.is_active());
    assert_eq!(
        partial_control.calls,
        [
            "enable raw",
            "enter alternate",
            "hide cursor",
            "show cursor",
            "leave alternate",
            "disable raw"
        ]
    );

    let mut retry = TerminalSessionState::default();
    let mut retry_control = Control::default();
    retry.enter(&mut retry_control).unwrap();
    retry_control.fail_leave_once = true;
    assert_eq!(retry.exit(&mut retry_control).unwrap_err(), "leave failed");
    assert!(retry.is_active());
    retry.exit(&mut retry_control).unwrap();
    assert!(!retry.is_active());
    assert_eq!(
        retry_control
            .calls
            .iter()
            .filter(|call| **call == "leave alternate")
            .count(),
        2
    );
}

fn records(files: &[(&str, &str)]) -> Vec<Value> {
    files
        .iter()
        .map(|(path, cl)| {
            json!({
                "kind": "file",
                "path": path,
                "cl": cl,
                "action": "edit",
                "diff": ""
            })
        })
        .collect()
}

fn render_to_string(app: &mut TdiffApp, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|frame| render_app(frame, app)).unwrap();
    let buffer = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..height {
        for x in 0..width {
            out.push_str(buffer[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn send_key(app: &mut TdiffApp, code: KeyCode, modifiers: KeyModifiers) {
    let _ = app.handle_key(KeyEvent::new(code, modifiers));
}

fn send_text(app: &mut TdiffApp, text: &str) {
    for ch in text.chars() {
        send_key(app, KeyCode::Char(ch), KeyModifiers::NONE);
    }
}

fn captured_app_from_pairs(pairs: &[(&str, &str, &str)]) -> TdiffApp {
    let raw_records: Vec<Value> = pairs
        .iter()
        .map(|(path, old, new)| {
            json!({
                "kind": "file",
                "path": path,
                "cl": "default",
                "action": "edit",
                "type": "text",
                "oldContent": old,
                "newContent": new,
            })
        })
        .collect();
    let files = project_captured_files(&raw_records);
    TdiffApp::from_captured_files(files, "captured test".to_owned())
}

#[test]
fn tui_renders_split_unified_and_themes_with_test_backend() {
    let mut app = captured_app_from_pairs(&[
        (
            "src/alpha.rs",
            "fn greet() {\n    println!(\"old\");\n}\n",
            "fn greet() {\n    println!(\"new\");\n}\n",
        ),
        ("src/beta.rs", "const A: i32 = 1;\n", "const A: i32 = 2;\n"),
    ]);

    let initial = render_to_string(&mut app, 120, 32);
    assert!(initial.contains("sd tdiff"));
    assert!(initial.contains("[Split]"));
    assert!(initial.contains("src/alpha.rs"));
    assert!(initial.contains("alpha.rs"));
    assert!(initial.contains("beta.rs"));

    send_key(&mut app, KeyCode::Char('v'), KeyModifiers::NONE);
    assert!(!app.split);
    let unified = render_to_string(&mut app, 120, 32);
    assert!(unified.contains("[Unified]"));

    send_key(&mut app, KeyCode::Char('T'), KeyModifiers::SHIFT);
    assert_eq!(app.theme, TdiffTheme::Light);
    assert_eq!(app.status, "Theme: Light");

    assert_eq!(app.focus, FocusPane::Diff);
    send_key(&mut app, KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.focus, FocusPane::Files);
    send_key(&mut app, KeyCode::Char('\\'), KeyModifiers::NONE);
    assert!(!app.sidebar_visible);
    assert_eq!(app.focus, FocusPane::Diff);

    send_key(&mut app, KeyCode::Char('?'), KeyModifiers::NONE);
    assert!(matches!(app.modal, Some(TdiffModal::Help { .. })));
    let help = render_to_string(&mut app, 120, 32);
    assert!(help.contains("sd tdiff Keybindings"));
    send_key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(app.modal.is_none());
}

#[test]
fn tui_expands_folds_toggles_whitespace_and_finds_inside_collapsed_context() {
    let mut old_lines = Vec::new();
    let mut new_lines = Vec::new();
    for i in 1..=60 {
        if i == 2 {
            old_lines.push("    let alpha = 1;\n".to_owned());
            new_lines.push("    let alpha = 2;\n".to_owned());
        } else if i == 4 {
            old_lines.push("    let spaced = 1;\n".to_owned());
            new_lines.push("        let spaced = 1;\n".to_owned());
        } else if i == 45 {
            old_lines.push("\tlet hidden_needle = 42;\n".to_owned());
            new_lines.push("\tlet hidden_needle = 42;\n".to_owned());
        } else {
            let line = format!("let line_{i} = {i};\n");
            old_lines.push(line.clone());
            new_lines.push(line);
        }
    }

    let mut app =
        captured_app_from_pairs(&[("src/long.rs", &old_lines.concat(), &new_lines.concat())]);

    assert!(
        app.cache()
            .visual_rows
            .iter()
            .any(|row| matches!(row, VisualRow::Fold(_))),
        "long unchanged tail must fold in Changes mode"
    );
    let folded_frame = render_to_string(&mut app, 120, 30);
    assert!(folded_frame.contains("⋯"));

    send_key(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
    assert!(app.find.open);
    send_text(&mut app, "hidden_needle");
    send_key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(
        !app.find.matches.is_empty(),
        "find must match hidden_needle inside folded region"
    );
    let after_find = render_to_string(&mut app, 120, 30);
    assert!(after_find.contains("hidden_needle"));
    send_key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(!app.find.open);

    let before_ignore = app.cache().change_bands.len();
    send_key(&mut app, KeyCode::Char('W'), KeyModifiers::SHIFT);
    assert!(app.ignore_whitespace);
    assert!(app.cache().change_bands.len() <= before_ignore);

    send_key(&mut app, KeyCode::Char('w'), KeyModifiers::NONE);
    assert!(app.show_whitespace);
    send_key(&mut app, KeyCode::Char('A'), KeyModifiers::SHIFT);
    assert!(app.all_lines);
    let ws_frame = render_to_string(&mut app, 120, 30);
    assert!(ws_frame.contains('·'));
    assert!(ws_frame.contains("[All]"));
    assert!(ws_frame.contains("[IgnoreWS]"));
    assert!(ws_frame.contains("[ShowWS]"));
}

#[test]
fn tui_tracks_reviewed_state_and_offline_inline_notes_end_to_end() {
    let mut app = captured_app_from_pairs(&[(
        "src/lib.rs",
        "fn work() -> i32 {\n    1\n}\n",
        "fn work() -> i32 {\n    2\n}\n",
    )]);

    assert!(!app.is_selected_reviewed());
    send_key(&mut app, KeyCode::Char('V'), KeyModifiers::SHIFT);
    assert!(app.is_selected_reviewed());
    let reviewed_frame = render_to_string(&mut app, 120, 30);
    assert!(reviewed_frame.contains('✓'));

    send_key(&mut app, KeyCode::Char('n'), KeyModifiers::NONE);
    assert!(matches!(app.modal, Some(TdiffModal::NoteCompose { .. })));
    send_text(&mut app, "check return value");
    send_key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.modal.is_none());
    assert_eq!(app.selected_file_threads().len(), 1);

    let with_note = render_to_string(&mut app, 120, 32);
    assert!(with_note.contains("check return value"));
    assert!(with_note.contains("1 note(s)"));

    assert!(app.thread_drawer_open);
    let with_drawer = render_to_string(&mut app, 120, 32);
    assert!(with_drawer.contains("Notes"));
    send_key(&mut app, KeyCode::Char('t'), KeyModifiers::NONE);
    assert!(!app.thread_drawer_open);
    send_key(&mut app, KeyCode::Char('t'), KeyModifiers::NONE);
    assert!(app.thread_drawer_open);

    send_key(&mut app, KeyCode::Char('m'), KeyModifiers::NONE);
    assert!(matches!(app.modal, Some(TdiffModal::NoteReply { .. })));
    send_text(&mut app, "looks good");
    send_key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.selected_file_threads()[0].messages.len(), 2);

    send_key(&mut app, KeyCode::Char('y'), KeyModifiers::NONE);
    assert!(app.selected_file_threads()[0].resolved);
    send_key(&mut app, KeyCode::Char('Y'), KeyModifiers::SHIFT);
    assert!(app.status.contains("Unresolved notes: 0"));
}

#[test]
fn tui_handles_file_filter_mouse_clicks_and_zero_idle_redraw_contract() {
    let mut app = captured_app_from_pairs(&[
        ("src/one.rs", "a\n", "b\n"),
        ("docs/readme.md", "hello\n", "world\n"),
    ]);

    let _ = render_to_string(&mut app, 120, 30);
    app.clear_dirty();
    assert!(!app.is_dirty());
    assert!(!app.poll_watcher_once());
    assert!(!app.is_dirty());

    send_key(&mut app, KeyCode::Char('/'), KeyModifiers::NONE);
    assert!(app.filter_open);
    send_text(&mut app, "readme");
    send_key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(!app.filter_open);
    assert_eq!(
        app.selected_file().map(|file| file.path.as_str()),
        Some("docs/readme.md")
    );
    assert!(app.is_dirty());

    let _ = render_to_string(&mut app, 120, 30);
    app.clear_dirty();
    let changed = app.handle_mouse(MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: 60,
        row: 10,
        modifiers: KeyModifiers::NONE,
    });
    assert!(changed);
    assert!(app.is_dirty());

    assert_eq!(app.focus, FocusPane::Diff);
    let _ = app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 5,
        row: 4,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.focus, FocusPane::Files);
}

#[test]
fn tui_sidequest_section_selects_committed_and_working_files_from_origin() {
    let repo = TempSodaRepo::new(&[("committed.txt", "base\n")]);
    let home = repo.base.join("home");
    repo.write(
        ".sd/config.json",
        &json!({"version": 1, "profileDir": home.join(".sd")}).to_string(),
    );
    let started = soda_rs::sidequest_start::run(
        &["start".into(), "local".into(), "-s".into(), "off".into()],
        &repo.root,
        &home,
    )
    .unwrap();
    let child = std::path::Path::new(started[0]["path"].as_str().unwrap());
    fs::write(child.join("committed.txt"), "committed\n").unwrap();
    let (code, stdout, stderr) = crate::support::native_cli::run_in_process_cli(
        child,
        &home,
        ["submit", "committed.txt", "-d", "child commit"],
    );
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    fs::write(child.join("working.txt"), "uncommitted\n").unwrap();
    repo.write("origin.txt", "origin only\n");

    let mut app = TdiffApp::open(&[], &repo.root, None).unwrap();
    send_key(&mut app, KeyCode::Char('h'), KeyModifiers::NONE);
    let picker = render_to_string(&mut app, 80, 24);
    let mut rows = picker.lines();
    for text in [
        "WORKING CHANGES",
        "Working Set",
        "SIDEQUESTS",
        "Sidequest: local",
        "Committed + working changes (read-only)",
        "HISTORY",
        "initial",
    ] {
        assert!(
            rows.any(|row| row.contains(text)),
            "expected {text} in {picker}"
        );
    }
    send_key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    let short = render_to_string(&mut app, 80, 5);
    let narrow = render_to_string(&mut app, 48, 24);
    assert!(
        short.contains("Sidequest: local")
            && short.contains("Committed + working changes (read-only)")
            && narrow.contains("Committed + working changes (read-only)"),
        "short:\n{short}\nnarrow:\n{narrow}"
    );
    send_key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.source_label(), "Sidequest: local");
    assert!(!app.supports_actions());
    assert_eq!(app.files().len(), 2);
    for (path, content) in [
        ("committed.txt", "committed\n"),
        ("working.txt", "uncommitted\n"),
    ] {
        let index = app
            .files()
            .iter()
            .position(|file| file.path == path)
            .unwrap();
        app.select_file_index(index).unwrap();
        assert_eq!(app.selected_file().unwrap().new.text(), content);
    }
    send_key(&mut app, KeyCode::Char('h'), KeyModifiers::NONE);
    send_key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    assert!(render_to_string(&mut app, 80, 10).contains("initial"));
    send_key(&mut app, KeyCode::Up, KeyModifiers::NONE);
    send_key(&mut app, KeyCode::Up, KeyModifiers::NONE);
    send_key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.source_label(), "working set");
    assert_eq!(app.selected_file().unwrap().path, "origin.txt");
    assert!(app.supports_actions());
}

#[test]
fn tui_live_session_opens_source_picker_blame_and_actions_on_real_repo() {
    let repo = TempSodaRepo::new(&[("src/main.rs", "fn main() {\n    println!(\"v1\");\n}\n")]);
    repo.write("src/main.rs", "fn main() {\n    println!(\"v2\");\n}\n");

    let mut app = TdiffApp::open(&[], &repo.root, None).unwrap();
    assert!(app.supports_actions());
    assert_eq!(
        app.selected_file().map(|file| file.path.as_str()),
        Some("src/main.rs")
    );

    let frame = render_to_string(&mut app, 120, 32);
    assert!(frame.contains("src/main.rs"));
    assert!(frame.contains("working set"));

    send_key(&mut app, KeyCode::Char('h'), KeyModifiers::NONE);
    assert!(matches!(app.modal, Some(TdiffModal::SourcePicker { .. })));
    let picker = render_to_string(&mut app, 120, 32);
    assert!(picker.contains("Source"));
    assert!(picker.contains("WORKING CHANGES"));
    assert!(!picker.contains("SIDEQUESTS"));
    assert!(picker.contains("HISTORY"));
    send_key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(app.modal.is_none());

    send_key(&mut app, KeyCode::Char('b'), KeyModifiers::NONE);
    assert!(matches!(app.modal, Some(TdiffModal::Blame { .. })));
    let blame = render_to_string(&mut app, 120, 32);
    assert!(blame.contains("Blame"));
    send_key(&mut app, KeyCode::Esc, KeyModifiers::NONE);

    send_key(&mut app, KeyCode::Char('a'), KeyModifiers::NONE);
    assert!(matches!(app.modal, Some(TdiffModal::AssignPicker { .. })));
    let assign = render_to_string(&mut app, 120, 32);
    assert!(assign.contains("Assign"));
    send_key(&mut app, KeyCode::Esc, KeyModifiers::NONE);

    send_key(&mut app, KeyCode::Char('q'), KeyModifiers::NONE);
    assert!(app.should_exit);
}

#[test]
fn tui_sidebar_highlights_selected_file_and_tracks_navigation() {
    let mut app = captured_app_from_pairs(&[
        ("src/alpha.rs", "const A: i32 = 1;\n", "const A: i32 = 2;\n"),
        ("src/beta.rs", "const B: i32 = 1;\n", "const B: i32 = 2;\n"),
    ]);

    let first_frame = render_to_string(&mut app, 120, 24);
    let alpha_line_before = first_frame
        .lines()
        .find(|line| line.contains("alpha.rs") && !line.contains("src/alpha.rs"))
        .unwrap();
    let beta_line_before = first_frame
        .lines()
        .find(|line| line.contains("beta.rs") && !line.contains("src/beta.rs"))
        .unwrap();
    assert!(
        alpha_line_before.contains('▌'),
        "selected file row must show ▌ marker; got: {alpha_line_before}"
    );
    assert!(
        !beta_line_before.contains('▌'),
        "unselected file row must not show ▌ marker; got: {beta_line_before}"
    );

    send_key(&mut app, KeyCode::Char('j'), KeyModifiers::NONE);
    assert_eq!(
        app.selected_file().map(|file| file.path.as_str()),
        Some("src/beta.rs")
    );

    let backend = TestBackend::new(120, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|frame| render_app(frame, &mut app)).unwrap();
    let buffer = terminal.backend().buffer();
    let mut second_frame = String::new();
    let mut beta_y = None;
    let mut alpha_y = None;
    for y in 0..24u16 {
        let mut line = String::new();
        for x in 0..32u16 {
            line.push_str(buffer[(x, y)].symbol());
        }
        if line.contains("alpha.rs") {
            alpha_y = Some(y);
        }
        if line.contains("beta.rs") {
            beta_y = Some(y);
        }
        second_frame.push_str(&line);
        second_frame.push('\n');
    }

    let alpha_row = alpha_y.expect("alpha.rs visible in sidebar");
    let beta_row = beta_y.expect("beta.rs visible in sidebar");
    assert_ne!(
        buffer[(2, beta_row)].bg,
        buffer[(2, alpha_row)].bg,
        "selected beta.rs row must have distinct highlight background from unselected alpha.rs"
    );
    let beta_line_after = second_frame
        .lines()
        .find(|line| line.contains("beta.rs"))
        .unwrap();
    let alpha_line_after = second_frame
        .lines()
        .find(|line| line.contains("alpha.rs"))
        .unwrap();
    assert!(
        beta_line_after.contains('▌'),
        "selection marker must move to beta.rs after j; got: {beta_line_after}"
    );
    assert!(
        !alpha_line_after.contains('▌'),
        "selection marker must leave alpha.rs after j; got: {alpha_line_after}"
    );
}

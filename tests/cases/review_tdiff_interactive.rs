use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::{json, Value};
use soda_rs::review_live_watch::{watch_review_path, ReviewLiveSession, REVIEW_WATCH_DEBOUNCE};
use soda_rs::review_sessions::{
    create_review_session, review_session_dir, BoundReviewSession, CreateReviewSessionInput,
    ReviewSessionSurface,
};
use soda_rs::review_tdiff_interactive::{
    action_requires_confirmation, apply_pending_navigation,
    apply_pending_navigation_with_thread_panel, apply_thread_command, build_action,
    command_for_key, format_live_status, poll_live_watch, review_terminal_layout, sigterm_outcome,
    thread_overlay_rows, with_terminal_session, ActionInput, InteractiveCommand,
    InteractiveRunOutcome, ReviewFileNavigation, ReviewSelection, ReviewThreadPanel,
    ReviewViewport, TerminalControl, TerminalLifecycle, TerminalSessionState,
};
use soda_rs::task_journal::threads::{
    list_review_tasks, ListReviewTasksInput, ReviewMessageRole, ReviewTaskStatus,
};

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
fn thread_controls_mutate_the_bound_journal_and_project_a_visible_panel() {
    let workspace_dir = temp_directory("threads");
    let session_id = "tdiff-thread-ui";
    create_review_session(CreateReviewSessionInput::new(
        &workspace_dir,
        &workspace_dir,
        session_id,
        ReviewSessionSurface::Tdiff,
        &workspace_dir,
    ))
    .unwrap();
    let bound = BoundReviewSession {
        workspace_dir: workspace_dir.clone(),
        session_id: session_id.to_owned(),
        session_dir: review_session_dir(&workspace_dir, session_id),
    };
    let mut panel = ReviewThreadPanel::default();

    assert_eq!(
        apply_thread_command(
            &mut panel,
            InteractiveCommand::ThreadOverlay,
            Some(&bound),
            Some("src/lib.rs"),
            None,
        )
        .unwrap(),
        "threads open"
    );
    let create_status = apply_thread_command(
        &mut panel,
        InteractiveCommand::ThreadCompose,
        Some(&bound),
        Some("src/lib.rs"),
        Some("check this change"),
    )
    .unwrap();
    let task_id = panel.selected_task_id().unwrap().to_owned();
    assert_eq!(create_status, format!("note {task_id}"));

    let tasks = list_review_tasks(ListReviewTasksInput {
        workspace_dir: workspace_dir.clone(),
        session_id: session_id.to_owned(),
        state: None,
    })
    .unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(
        tasks[0].anchor,
        Some(json!({"file": "src/lib.rs", "line": 1}))
    );
    assert_eq!(tasks[0].messages[0].role, ReviewMessageRole::Human);

    assert_eq!(
        apply_thread_command(
            &mut panel,
            InteractiveCommand::ThreadReply,
            Some(&bound),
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
            Some(&bound),
            Some("src/lib.rs"),
            Some("done"),
        )
        .unwrap(),
        format!("resolved {task_id}")
    );
    let resolved = list_review_tasks(ListReviewTasksInput {
        workspace_dir: workspace_dir.clone(),
        session_id: session_id.to_owned(),
        state: None,
    })
    .unwrap();
    assert_eq!(resolved[0].status, ReviewTaskStatus::Resolved);

    let second_status = apply_thread_command(
        &mut panel,
        InteractiveCommand::ThreadCompose,
        Some(&bound),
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
            Some(&bound),
            Some("src/lib.rs"),
            Some("not applicable"),
        )
        .unwrap(),
        format!("abandoned {second_id}")
    );
    let final_tasks = list_review_tasks(ListReviewTasksInput {
        workspace_dir: workspace_dir.clone(),
        session_id: session_id.to_owned(),
        state: None,
    })
    .unwrap();
    assert_eq!(final_tasks[1].status, ReviewTaskStatus::Abandoned);

    fs::remove_dir_all(workspace_dir).unwrap();
}

#[test]
fn thread_mutations_fail_when_no_review_session_is_bound() {
    let expected = "soda: review notes are unavailable until a soda workspace session binds.";
    for command in [
        InteractiveCommand::ThreadCompose,
        InteractiveCommand::ThreadReply,
        InteractiveCommand::ThreadResolve,
        InteractiveCommand::ThreadAbandon,
    ] {
        assert_eq!(
            apply_thread_command(
                &mut ReviewThreadPanel::default(),
                command,
                None,
                Some("src/lib.rs"),
                Some("message"),
            )
            .unwrap_err(),
            expected
        );
    }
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
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory =
        std::env::temp_dir().join(format!("soda-tdiff-live-{}-{unique}", std::process::id()));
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
fn applies_pending_file_and_line_navigation_and_acknowledges_it() {
    let directory = temp_directory("navigation-applied");
    write_navigation_command(
        &directory,
        json!({
            "schemaVersion": 1,
            "type": "navigate",
            "id": "nav-line",
            "ts": "2026-09-30T01:00:00.000Z",
            "status": "accepted",
            "target": {
                "file": "src/b.rs",
                "line": 12
            }
        }),
    );
    let review_records = vec![
        json!({
            "kind": "file",
            "path": "src/a.rs",
            "cl": "default",
            "action": "edit",
            "diff": "@@ -1 +1 @@\n-old\n+new"
        }),
        json!({
            "kind": "file",
            "path": "src/b.rs",
            "cl": "default",
            "action": "edit",
            "diff": "@@ -10,3 +10,3 @@\n context\n-old\n+new\n tail"
        }),
    ];
    let mut selection = ReviewSelection::default();
    let mut viewport = ReviewViewport::default();
    let mut thread_panel = ReviewThreadPanel::default();

    let status = apply_pending_navigation_with_thread_panel(
        &directory,
        &review_records,
        &mut selection,
        &mut viewport,
        &mut thread_panel,
    )
    .unwrap();

    assert_eq!(status.as_deref(), Some("navigate src/b.rs"));
    assert_eq!(
        selection.selected(&review_records).unwrap().unwrap()["path"],
        "src/b.rs"
    );
    assert_eq!(viewport.offset(), 4);
    assert_eq!(
        apply_thread_command(
            &mut thread_panel,
            InteractiveCommand::ThreadOverlay,
            None,
            Some("src/b.rs"),
            None,
        )
        .unwrap(),
        "threads open"
    );
    assert!(thread_overlay_rows(&thread_panel, Some("src/b.rs"), 80)
        .iter()
        .any(|row| row.contains("THREADS src/b.rs:12")));
    let command: Value =
        serde_json::from_str(&fs::read_to_string(command_path(&directory)).unwrap()).unwrap();
    assert_eq!(command["status"], "applied");
    assert!(command.get("error").is_none());
    let journal = fs::read_to_string(directory.join("journal.ndjson")).unwrap();
    assert!(journal.contains("\"type\":\"nav.applied\""));
    assert_eq!(
        apply_pending_navigation(&directory, &review_records, &mut selection, &mut viewport)
            .unwrap(),
        None
    );

    let refreshed_records = vec![
        json!({
            "kind": "file",
            "path": "src/b.rs",
            "cl": "default",
            "action": "edit",
            "diff": "@@ -12 +12 @@\n-old\n+new"
        }),
        json!({
            "kind": "file",
            "path": "src/c.rs",
            "cl": "default",
            "action": "edit",
            "diff": ""
        }),
    ];
    selection.reconcile(&refreshed_records).unwrap();
    assert_eq!(
        selection.selected(&refreshed_records).unwrap().unwrap()["path"],
        "src/b.rs"
    );
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn rejects_unavailable_navigation_targets_and_acknowledges_failure() {
    for (label, target, expected_error) in [
        (
            "missing-file",
            json!({"file": "src/missing.rs"}),
            "file not in review: src/missing.rs",
        ),
        (
            "missing-line",
            json!({"file": "src/a.rs", "line": 99}),
            "line not in review diff: src/a.rs:99",
        ),
        (
            "unavailable-hunk",
            json!({"file": "src/a.rs", "hunkId": "hunk-1"}),
            "hunk navigation is unavailable in terminal review: hunk-1",
        ),
    ] {
        let directory = temp_directory(label);
        write_navigation_command(
            &directory,
            json!({
                "schemaVersion": 1,
                "type": "navigate",
                "id": format!("nav-{label}"),
                "ts": "2026-09-30T01:00:00.000Z",
                "status": "accepted",
                "target": target
            }),
        );
        let review_records = vec![json!({
            "kind": "file",
            "path": "src/a.rs",
            "cl": "default",
            "action": "edit",
            "diff": "@@ -1 +1 @@\n-old\n+new"
        })];
        let mut selection = ReviewSelection::default();
        let mut viewport = ReviewViewport::default();

        let status =
            apply_pending_navigation(&directory, &review_records, &mut selection, &mut viewport)
                .unwrap();

        assert_eq!(
            status.as_deref(),
            Some(format!("navigate failed {}", target["file"].as_str().unwrap()).as_str())
        );
        let command: Value =
            serde_json::from_str(&fs::read_to_string(command_path(&directory)).unwrap()).unwrap();
        assert_eq!(command["status"], "failed");
        assert_eq!(command["error"], expected_error);
        let journal = fs::read_to_string(directory.join("journal.ndjson")).unwrap();
        assert!(journal.contains("\"type\":\"nav.failed\""));
        fs::remove_dir_all(directory).unwrap();
    }
}

#[test]
fn malformed_navigation_targets_are_acknowledged_failed_once() {
    for (label, target, expected_error) in [
        (
            "absent-target",
            None,
            "navigation command target is required",
        ),
        (
            "malformed-target",
            Some(json!({"file": 7})),
            "invalid navigation command target:",
        ),
    ] {
        let directory = temp_directory(label);
        let mut command = json!({
            "schemaVersion": 1,
            "type": "navigate",
            "id": format!("nav-{label}"),
            "ts": "2026-09-30T01:00:00.000Z",
            "status": "accepted"
        });
        if let Some(target) = target {
            command["target"] = target;
        }
        write_navigation_command(&directory, command);
        let review_records = records(&[("src/a.rs", "default")]);
        let mut selection = ReviewSelection::default();
        let mut viewport = ReviewViewport::default();

        let status =
            apply_pending_navigation(&directory, &review_records, &mut selection, &mut viewport)
                .unwrap();

        assert_eq!(status.as_deref(), Some("navigate failed"));
        let command: Value =
            serde_json::from_str(&fs::read_to_string(command_path(&directory)).unwrap()).unwrap();
        assert_eq!(command["status"], "failed");
        assert_eq!(command["target"], json!({"file": ""}));
        assert_eq!(
            command["invalidTarget"],
            if label == "absent-target" {
                Value::Null
            } else {
                json!({"file": 7})
            }
        );
        assert!(
            command["error"]
                .as_str()
                .unwrap()
                .starts_with(expected_error),
            "unexpected malformed-target error: {}",
            command["error"]
        );
        let journal = fs::read_to_string(directory.join("journal.ndjson")).unwrap();
        assert!(journal.contains("\"type\":\"nav.failed\""));
        assert!(journal.contains(&format!("\"commandId\":\"nav-{label}\"")));
        assert_eq!(
            apply_pending_navigation(&directory, &review_records, &mut selection, &mut viewport)
                .unwrap(),
            None
        );
        fs::remove_dir_all(directory).unwrap();
    }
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

fn temp_directory(label: &str) -> std::path::PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "soda-tdiff-{label}-{}-{unique}",
        std::process::id()
    ));
    fs::create_dir_all(directory.join("runtime")).unwrap();
    git2::Repository::init(&directory).unwrap();
    directory
}

fn command_path(directory: &std::path::Path) -> std::path::PathBuf {
    directory.join("runtime").join("command.json")
}

fn write_navigation_command(directory: &std::path::Path, command: Value) {
    fs::write(
        command_path(directory),
        serde_json::to_vec(&command).unwrap(),
    )
    .unwrap();
}

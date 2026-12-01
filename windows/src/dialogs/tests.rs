use super::action_state::ActionPopupState;
use super::*;

#[test]
fn parse_blame_text_extracts_header_rows_and_commit_groups() {
    let raw = concat!(
        "Blame new \u{2014} windows/src/window.rs [default]\r\n",
        "1: use std::cell::Cell;\r\n",
        "ab02f6f89d0f113f75516529b9f0c7b53fa2ed42 Marcus Markiewicz <marcus@example.com> 2026-11-28 Persist window placement\r\n",
        "2: use std::rc::Rc;\r\n",
        "ab02f6f89d0f113f75516529b9f0c7b53fa2ed42 Marcus Markiewicz <marcus@example.com> 2026-11-28 Persist window placement\r\n",
        "3: fn draft() {}\r\n",
        "Uncommitted in this source\r\n",
    );
    let parsed = parse_blame_text(raw);
    assert_eq!(parsed.side_label, "new");
    assert_eq!(parsed.file, "windows/src/window.rs");
    assert_eq!(parsed.changelist, "default");
    assert!(parsed.message.is_none());
    assert_eq!(parsed.rows.len(), 3);

    assert_eq!(parsed.rows[0].line, "1");
    assert_eq!(parsed.rows[0].source, "use std::cell::Cell;");
    assert_eq!(parsed.rows[0].short_sha, "ab02f6f");
    assert_eq!(parsed.rows[0].author, "Marcus Markiewicz");
    assert_eq!(parsed.rows[0].email, "marcus@example.com");
    assert_eq!(parsed.rows[0].date, "2026-11-28");
    assert_eq!(parsed.rows[0].summary, "Persist window placement");
    assert!(!parsed.rows[0].same_commit_as_prev);

    assert!(parsed.rows[1].same_commit_as_prev);

    assert!(parsed.rows[2].uncommitted);
    assert_eq!(parsed.rows[2].short_sha, "Local");
    assert!(!parsed.rows[2].same_commit_as_prev);
}

#[test]
fn filter_blame_rows_matches_author_sha_and_code() {
    let raw = concat!(
        "Blame old \u{2014} src/lib.rs [default]\r\n",
        "1: fn alpha() {}\r\n",
        "1111111222222233333334444444555555566666 Alice <a@x.test> 2026-01-01 Init alpha\r\n",
        "2: fn beta() {}\r\n",
        "Uncommitted in this source\r\n",
    );
    let parsed = parse_blame_text(raw);
    assert_eq!(filter_blame_rows(&parsed.rows, ""), vec![0, 1]);
    assert_eq!(filter_blame_rows(&parsed.rows, "alice"), vec![0]);
    assert_eq!(filter_blame_rows(&parsed.rows, "1111111"), vec![0]);
    assert_eq!(filter_blame_rows(&parsed.rows, "beta"), vec![1]);
    assert_eq!(filter_blame_rows(&parsed.rows, "uncommitted"), vec![1]);
}

#[test]
fn blame_dialog_popup_opens_and_syncs_raw_edit() {
    unsafe {
        let instance = GetModuleHandleW(None).expect("module");
        let owner = CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!("owner"),
            windows::Win32::UI::WindowsAndMessaging::WS_OVERLAPPEDWINDOW,
            100,
            100,
            800,
            600,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .expect("owner");
        let popup = BlameDialogPopup::create(owner).expect("create blame popup");
        popup.set_text("").expect("clear");
        popup.open(true).expect("open");
        let _ = windows::Win32::Graphics::Gdi::UpdateWindow(popup.hwnd);
        let sample = concat!(
            "Blame old \u{2014} tracked.txt [default]\r\n",
            "1: before\r\n",
            "1111111222222233333334444444555555566666 Alice <a@x.test> 2026-01-01 Init\r\n",
            "2: \r\n",
            "Uncommitted in this source\r\n",
        );
        popup.set_text(sample).expect("set blame text");
        let _ = windows::Win32::Graphics::Gdi::UpdateWindow(popup.hwnd);
        popup.set_theme(false);
        let _ = windows::Win32::Graphics::Gdi::UpdateWindow(popup.hwnd);
        assert_eq!(popup.raw_text(), sample);
        #[cfg(feature = "test-probe")]
        {
            let raw_ctrl = windows::Win32::UI::WindowsAndMessaging::GetDlgItem(
                Some(popup.hwnd),
                REVIEW_TEXT_CONTROL as i32,
            )
            .expect("raw edit control under test-probe");
            assert_eq!(read_window_text(raw_ctrl), sample);
        }
        #[cfg(not(feature = "test-probe"))]
        {
            assert!(
                windows::Win32::UI::WindowsAndMessaging::GetDlgItem(
                    Some(popup.hwnd),
                    REVIEW_TEXT_CONTROL as i32,
                )
                .is_err(),
                "default build must not create hidden REVIEW_TEXT_CONTROL edit control"
            );
        }
        popup.hide();
        popup.destroy();
        let _ = DestroyWindow(owner);
    }
}

#[test]
fn action_dialog_popup_paints_all_kinds_in_both_themes() {
    unsafe {
        let instance = GetModuleHandleW(None).expect("module");
        let owner = CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!("owner"),
            windows::Win32::UI::WindowsAndMessaging::WS_OVERLAPPEDWINDOW,
            100,
            100,
            800,
            600,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .expect("owner");
        let popup = ActionDialogPopup::create(owner).expect("create action popup");
        let kinds = [
            ActionDialogKind::Assign,
            ActionDialogKind::AssignLine,
            ActionDialogKind::Revert,
            ActionDialogKind::RevertChangelist,
            ActionDialogKind::SubmitChangelist,
        ];
        for dark in [true, false] {
            for kind in kinds {
                let req = ActionDialogRequest {
                    kind,
                    file: "src/lib.rs".to_owned(),
                    changelist: "default".to_owned(),
                    changelist_files: vec!["src/a.rs".to_owned(), "src/b.rs".to_owned()],
                    existing_changelists: vec!["default".to_owned(), "feature-cl".to_owned()],
                    assignable_files: vec![
                        AssignableFileItem {
                            path: "src/lib.rs".to_owned(),
                            changelist: "default".to_owned(),
                        },
                        AssignableFileItem {
                            path: "src/other.rs".to_owned(),
                            changelist: "feature-cl".to_owned(),
                        },
                    ],
                    initial_line: if kind == ActionDialogKind::AssignLine {
                        "12".to_owned()
                    } else {
                        String::new()
                    },
                    dark,
                };
                popup.open(req).expect("open action popup");
                let _ = windows::Win32::Graphics::Gdi::UpdateWindow(popup.hwnd);
                assert!(popup.is_visible());
                if kind == ActionDialogKind::Assign {
                    assert_eq!(popup.selected_files(), vec!["src/lib.rs".to_owned()]);
                }
                if kind == ActionDialogKind::AssignLine {
                    assert_eq!(popup.line_text(), "12");
                }
                if kind.is_changelist() {
                    assert_eq!(popup.input_text(), "src/a.rs; src/b.rs");
                }
                popup.set_apply_enabled(false);
                popup.set_apply_enabled(true);
            }
        }
        popup.hide();
        assert!(!popup.is_visible());
        popup.destroy();
        let _ = DestroyWindow(owner);
    }
}

#[test]
fn action_dialog_dropdown_picks_existing_cl_and_toggles_multiple_files() {
    unsafe {
        let instance = GetModuleHandleW(None).expect("module");
        let owner = CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!("owner"),
            windows::Win32::UI::WindowsAndMessaging::WS_OVERLAPPEDWINDOW,
            100,
            100,
            800,
            600,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .expect("owner");
        let popup = ActionDialogPopup::create(owner).expect("create action popup");
        popup
            .open(ActionDialogRequest {
                kind: ActionDialogKind::Assign,
                file: "src/a.rs".to_owned(),
                changelist: "default".to_owned(),
                changelist_files: vec!["src/a.rs".to_owned()],
                existing_changelists: vec![
                    "default".to_owned(),
                    "alpha-cl".to_owned(),
                    "empty-cl".to_owned(),
                ],
                assignable_files: vec![
                    AssignableFileItem {
                        path: "src/a.rs".to_owned(),
                        changelist: "default".to_owned(),
                    },
                    AssignableFileItem {
                        path: "src/b.rs".to_owned(),
                        changelist: "default".to_owned(),
                    },
                    AssignableFileItem {
                        path: "src/c.rs".to_owned(),
                        changelist: "alpha-cl".to_owned(),
                    },
                ],
                initial_line: String::new(),
                dark: true,
            })
            .expect("open assign popup");
        let state = &*(GetWindowLongPtrW(popup.hwnd, GWLP_USERDATA) as *const ActionPopupState);

        // Open dropdown via chevron click and pick "empty-cl".
        let btn = state.dropdown_btn_rect.get();
        let click_btn = LPARAM(
            (((btn.left + btn.right) / 2) as u16 as u32
                | ((((btn.top + btn.bottom) / 2) as u16 as u32) << 16)) as isize,
        );
        SendMessageW(popup.hwnd, WM_LBUTTONDOWN, Some(WPARAM(0)), Some(click_btn));
        assert!(state.dropdown_open.get());
        let dd = state.dropdown_hwnd.get();
        let _ = windows::Win32::Graphics::Gdi::UpdateWindow(dd);
        assert!(IsWindowVisible(dd).as_bool());
        let entries = state.dropdown_entries();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[2].name, "empty-cl");
        state.pick_dropdown_entry(2);
        assert!(!state.dropdown_open.get());
        assert_eq!(popup.input_text(), "empty-cl");

        // Typing a brand-new CL name appends a "+ Create" entry in the dropdown.
        let new_name = wide_null("brand-new-cl");
        SetWindowTextW(state.input, PCWSTR(new_name.as_ptr())).expect("type new cl");
        state.open_dropdown(true);
        let typed_entries = state.dropdown_entries();
        assert_eq!(typed_entries.len(), 1);
        assert!(typed_entries[0].is_create);
        assert_eq!(typed_entries[0].name, "brand-new-cl");
        state.close_dropdown();

        // Click "Select all" -> all 3 files checked; "Clear" -> 0 files checked and apply disabled.
        let all = state.select_all_rect.get();
        let click_all = LPARAM(
            (((all.left + all.right) / 2) as u16 as u32
                | ((((all.top + all.bottom) / 2) as u16 as u32) << 16)) as isize,
        );
        SendMessageW(popup.hwnd, WM_LBUTTONDOWN, Some(WPARAM(0)), Some(click_all));
        assert_eq!(
            popup.selected_files(),
            vec![
                "src/a.rs".to_owned(),
                "src/b.rs".to_owned(),
                "src/c.rs".to_owned()
            ]
        );
        assert!(IsWindowEnabled(state.apply).as_bool());

        let clear = state.select_none_rect.get();
        let click_clear = LPARAM(
            (((clear.left + clear.right) / 2) as u16 as u32
                | ((((clear.top + clear.bottom) / 2) as u16 as u32) << 16)) as isize,
        );
        SendMessageW(
            popup.hwnd,
            WM_LBUTTONDOWN,
            Some(WPARAM(0)),
            Some(click_clear),
        );
        assert!(popup.selected_files().is_empty());
        assert!(!IsWindowEnabled(state.apply).as_bool());

        // Click row 1 ("src/b.rs") and row 2 ("src/c.rs") -> 2 files checked and apply re-enabled.
        let list = state.file_list_rect.get();
        let row_h = state.px(28.0).max(22);
        for row_idx in [1i32, 2i32] {
            let y = list.top + state.px(4.0) + row_idx * row_h + row_h / 2;
            let x = list.left + state.px(20.0);
            let pt = LPARAM((x as u16 as u32 | ((y as u16 as u32) << 16)) as isize);
            SendMessageW(popup.hwnd, WM_LBUTTONDOWN, Some(WPARAM(0)), Some(pt));
        }
        assert_eq!(
            popup.selected_files(),
            vec!["src/b.rs".to_owned(), "src/c.rs".to_owned()]
        );
        assert!(IsWindowEnabled(state.apply).as_bool());

        popup.hide();
        popup.destroy();
        let _ = DestroyWindow(owner);
    }
}

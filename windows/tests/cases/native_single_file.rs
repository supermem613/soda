#![cfg(windows)]

use crate::test_resource;
use soda_ui_contract::{DisplayRow, RowKind, SourceLine, TextFile, TextSnapshot, Utf8Offset};
use windows::core::{BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::{
    NMTBGETINFOTIPW, TBBUTTON, TBN_GETINFOTIPW, TB_GETBUTTON, TB_ISBUTTONCHECKED,
    TB_ISBUTTONHIDDEN, TOOLBARCLASSNAMEW, TTM_GETTEXTW, TTM_GETTOOLINFOW, TTTOOLINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::*;

unsafe extern "system" fn own_frame(hwnd: HWND, value: LPARAM) -> BOOL {
    let mut pid = 0;
    // SAFETY: EnumWindows lends this callback the caller-owned HWND output slot.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let mut class = [0; 64];
        let count = GetClassNameW(hwnd, &mut class) as usize;
        if pid == std::process::id()
            && String::from_utf16_lossy(&class[..count]) == "SodaNativeReview"
        {
            *(value.0 as *mut HWND) = hwnd;
        }
    }
    true.into()
}

fn fixture(path: &str, text: &str) -> TextFile {
    let span = SourceLine {
        number: 1,
        start: Utf8Offset(0),
        end: Utf8Offset(text.len()),
    };
    TextFile {
        path: path.to_owned(),
        status: None,
        notice: None,
        old: TextSnapshot::new(text.to_owned()),
        new: TextSnapshot::new(text.to_owned()),
        rows: vec![DisplayRow {
            kind: RowKind::Insert,
            old: Some(span),
            new: Some(span),
        }],
    }
}

#[test]
fn view_menu_exposes_the_retained_display_controls() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let mut observed = None;
    let mut checked = Vec::new();
    soda_windows::run(
        vec![
            fixture("first.rs", "first\n"),
            fixture("second.rs", "second\n"),
        ],
        // SAFETY: The ready callback inspects and commands only this process's owned frame on its STA.
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let menu = GetSubMenu(GetMenu(frame), 2);
            observed = Some(
                (0..GetMenuItemCount(Some(menu)))
                    .map(|index| {
                        let length = GetMenuStringW(menu, index as u32, None, MF_BYPOSITION);
                        let mut buffer = vec![0; length as usize + 1];
                        let count =
                            GetMenuStringW(menu, index as u32, Some(&mut buffer), MF_BYPOSITION);
                        String::from_utf16_lossy(&buffer[..count as usize]).replace('&', "")
                    })
                    .collect::<Vec<_>>(),
            );
            let toolbar = FindWindowExW(
                Some(frame),
                None,
                TOOLBARCLASSNAMEW,
                windows::core::PCWSTR::null(),
            )
            .map_err(|error| error.to_string())?;
            for position in [4, 5] {
                let command = GetMenuItemID(menu, position);
                for toggle in [false, true, true] {
                    if toggle {
                        SendMessageW(frame, WM_COMMAND, Some(WPARAM(command as usize)), None);
                    }
                    checked.push((
                        GetMenuState(menu, command, MF_BYCOMMAND) & MF_CHECKED.0 != 0,
                        SendMessageW(
                            toolbar,
                            TB_ISBUTTONCHECKED,
                            Some(WPARAM(command as usize)),
                            None,
                        )
                        .0 != 0,
                    ));
                }
            }
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |message| {
            eprintln!("{message}");
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(
        observed,
        Some(vec![
            "Changes".to_owned(),
            "All lines".to_owned(),
            "Unified".to_owned(),
            "Split".to_owned(),
            "Ignore whitespace".to_owned(),
            "Show whitespace".to_owned(),
            "Split / Unified\tCtrl+\\".to_owned(),
            "Switch theme\tCtrl+Shift+L".to_owned(),
            "Reset position\tCtrl+Shift+R".to_owned(),
        ]),
        "the selected-file viewer keeps the context, column, theme, and position controls"
    );
    assert_eq!(
        checked,
        [(false, false), (true, true), (false, false)].repeat(2),
        "View menu and toolbar show the same off/on/off state for each whitespace control"
    );
}

#[test]
fn refresh_is_first_in_the_native_toolbar() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let mut observed = None;
    soda_windows::run(
        vec![fixture("first.rs", "first\n")],
        // SAFETY: The callback reads only the current process's owned frame and toolbar.
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let toolbar = FindWindowExW(
                Some(frame),
                None,
                TOOLBARCLASSNAMEW,
                windows::core::PCWSTR::null(),
            )
            .map_err(|e| e.to_string())?;
            let refresh = GetMenuItemID(GetSubMenu(GetMenu(frame), 0), 0);
            let mut first = TBBUTTON::default();
            if SendMessageW(
                toolbar,
                TB_GETBUTTON,
                Some(WPARAM(0)),
                Some(LPARAM(&mut first as *mut _ as isize)),
            )
            .0 == 0
            {
                return Err("cannot read the first toolbar button".to_owned());
            }
            observed = Some((
                first.idCommand as u32 == refresh,
                SendMessageW(
                    toolbar,
                    TB_ISBUTTONHIDDEN,
                    Some(WPARAM(refresh as usize)),
                    None,
                )
                .0 == 0,
            ));
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(
        observed,
        Some((true, true)),
        "Refresh must be the first visible toolbar button"
    );
}

unsafe extern "system" fn control_tooltip(hwnd: HWND, value: LPARAM) -> BOOL {
    // SAFETY: EnumThreadWindows lends the query for this synchronous enumeration.
    unsafe {
        let query = &mut *(value.0 as *mut (TTTOOLINFOW, HWND));
        let mut class = vec![0; "tooltips_class32".len() + 1];
        let length = GetClassNameW(hwnd, &mut class) as usize;
        if String::from_utf16_lossy(&class[..length]) == "tooltips_class32"
            && SendMessageW(
                hwnd,
                TTM_GETTOOLINFOW,
                None,
                Some(LPARAM(&mut query.0 as *mut _ as isize)),
            )
            .0 != 0
        {
            query.1 = hwnd;
        }
    }
    true.into()
}

unsafe fn read_control_tooltip(
    frame: HWND,
    command: i32,
    expected: &str,
) -> Result<String, String> {
    use windows::Win32::System::Threading::GetCurrentThreadId;
    // SAFETY: The caller owns this frame and requests text synchronously on its STA.
    unsafe {
        let control = GetDlgItem(Some(frame), command).map_err(|error| error.to_string())?;
        let mut query = (
            TTTOOLINFOW {
                cbSize: std::mem::offset_of!(TTTOOLINFOW, lpReserved) as u32,
                hwnd: frame,
                uId: control.0 as usize,
                ..Default::default()
            },
            HWND::default(),
        );
        EnumThreadWindows(
            GetCurrentThreadId(),
            Some(control_tooltip),
            LPARAM(&mut query as *mut _ as isize),
        )
        .ok()
        .map_err(|error| error.to_string())?;
        let mut text = vec![0; expected.encode_utf16().count() + 1];
        if !query.1.is_invalid() {
            query.0.lpszText = PWSTR(text.as_mut_ptr());
            SendMessageW(
                query.1,
                TTM_GETTEXTW,
                Some(WPARAM(text.len())),
                Some(LPARAM(&mut query.0 as *mut _ as isize)),
            );
        }
        Ok(String::from_utf16_lossy(
            &text[..text.iter().position(|c| *c == 0).unwrap()],
        ))
    }
}

#[test]
fn native_controls_tooltips_explain_every_button_and_selector() {
    use soda_windows::{SourceIdentity, SourceRuntime};
    use std::collections::VecDeque;
    use std::sync::{mpsc, Arc, Mutex};

    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let toolbar_tips = [
        (
            66,
            "Reload all files and update the file list for the current review (F5).",
        ),
        (62, "Show changes with surrounding context."),
        (63, "Show all lines in the selected file."),
        (64, "Show old and new lines in one column."),
        (65, "Show old and new source side by side."),
        (
            85,
            "Compare lines without whitespace differences. Keep original source text.",
        ),
        (
            86,
            "Show spaces, tabs, and line endings without changing source text.",
        ),
        (
            89,
            "Mark the selected file as reviewed for its displayed content and diff options.",
        ),
        (
            49,
            "Copy all unresolved inline comments across the review as agent instructions.",
        ),
        (7, "Go to the previous change (Shift+F7)."),
        (79, "Current change and total number of changes."),
        (8, "Go to the next change (F7)."),
        (2, "Open the previous file (Alt+Up)."),
        (3, "Open the next file (Alt+Down)."),
        (71, "Compare the previous history source (Alt+Left)."),
        (72, "Compare the next history source (Alt+Right)."),
        (74, "Open additional file and history navigation commands."),
        (67, "This review updates when its source changes."),
        (73, "Switch to light theme (Ctrl+Shift+L)."),
    ];
    let control_tips = [
        (
            24,
            "Choose the changelist, commit, or merge source to compare.",
        ),
        (60, "Filter the file list by path (Ctrl+P)."),
        (88, "Clear the file filter."),
        (98, "Find text in the selected file (Ctrl+F)."),
        (96, "Match exact letter case (Alt+C)."),
        (94, "Go to the previous match (Shift+F3)."),
        (93, "Go to the next match (F3)."),
        (95, "Close the find bar (Esc)."),
        (10, "Move the selected file to the target changelist."),
        (
            11,
            "Close the action without applying it. A queued action cannot be undone.",
        ),
        (12, "Enter the target changelist."),
        (16, "Enter the working-copy line to assign."),
        (
            21,
            "Choose the source whose content will resolve the conflict.",
        ),
        (22, "Choose the conflict chunk to resolve."),
        (25, "Stage current (ours) locally without writing to disk."),
        (
            26,
            "Stage incoming (theirs) locally without writing to disk.",
        ),
        (27, "Stage base locally without writing to disk."),
        (
            28,
            "Stage both sides (ours then theirs) locally without writing to disk.",
        ),
        (
            29,
            "Stage both sides (theirs then ours) locally without writing to disk.",
        ),
        (
            32,
            "Toggle manual UTF-8 editing of the staged conflict result before Apply.",
        ),
        (
            30,
            "Undo the previous local staged conflict pick before Apply.",
        ),
        (31, "Discard all unsaved local staged conflict picks."),
        (23, "Preview the content from the chosen conflict source."),
        (
            50,
            "Read-only preview of the current (ours) conflict source.",
        ),
        (51, "Read-only preview of the common base conflict source."),
        (
            52,
            "Read-only preview of the incoming (theirs) conflict source.",
        ),
        (45, "Close the review panel without changing its notes."),
        (48, "Read the messages in the selected review thread."),
    ];
    let (commands, _received) = mpsc::channel();
    let oid = "a".repeat(40);
    let identity = ("first.rs".to_owned(), "tips".to_owned());
    let runtime = SourceRuntime {
        generation: 1,
        commands,
        pending: Arc::new(Mutex::new(VecDeque::new())),
        active_file_identity: Some(identity.clone()),
        file_identities: vec![identity],
        sources: vec![soda_windows::NativeSourceEntry::new(
            oid.clone(),
            "Revision",
        )],
        source_identity: SourceIdentity::History { oid: oid.clone() },
        bound_oid: Some(oid),
        binding_revision: 1,
        inventory_revision: 1,
    };
    let mut observed = Vec::new();
    let mut expected: Vec<_> = toolbar_tips
        .iter()
        .chain(&control_tips)
        .map(|(_, text)| text.to_string())
        .chain(["Switch to dark theme (Ctrl+Shift+L).".to_owned()])
        .collect();
    soda_windows::run_live_sources(
                    vec![fixture("first.rs", "first\n")],
                    1,
                    // SAFETY: All native requests stay on this fixture's STA and owned controls.
                    || unsafe {
                        let mut frame = HWND::default();
                        EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                            .map_err(|error| error.to_string())?;
                        let toolbar = FindWindowExW(Some(frame), None, TOOLBARCLASSNAMEW, PCWSTR::null())
                            .map_err(|error| error.to_string())?;
                        let toolbar_tip = |command, expected: &str| {
                            let mut text = vec![0; expected.encode_utf16().count() + 1];
                            let mut info = NMTBGETINFOTIPW {
                                hdr: windows::Win32::UI::Controls::NMHDR {
                                    hwndFrom: toolbar,
                                    code: TBN_GETINFOTIPW,
                                    ..Default::default()
                                },
                                pszText: PWSTR(text.as_mut_ptr()),
                                cchTextMax: text.len() as i32,
                                iItem: command,
                                ..Default::default()
                            };
                            SendMessageW(
                                frame,
                                WM_NOTIFY,
                                None,
                                Some(LPARAM(&mut info as *mut _ as isize)),
                            );
                            String::from_utf16_lossy(&text[..text.iter().position(|c| *c == 0).unwrap()])
                        };
                        let native_toolbar_tip = |command: i32, expected: &str| -> Result<String, String> {
                            let tips = HWND(
                                SendMessageW(
                                    toolbar,
                                    windows::Win32::UI::Controls::TB_GETTOOLTIPS,
                                    None,
                                    None,
                                )
                                .0 as *mut std::ffi::c_void,
                            );
                            if tips.is_invalid() {
                                return Err("toolbar tooltip window is missing".to_owned());
                            }
                            let style = GetWindowLongW(tips, GWL_STYLE) as u32;
                            assert_ne!(
                                style & windows::Win32::UI::Controls::TTS_ALWAYSTIP,
                                0,
                                "toolbar tooltip must set TTS_ALWAYSTIP"
                            );
                            assert_ne!(
                                style & windows::Win32::UI::Controls::TTS_NOPREFIX,
                                0,
                                "toolbar tooltip must set TTS_NOPREFIX"
                            );
                            let mut text = vec![0u16; expected.encode_utf16().count() + 32];
                            let mut info = TTTOOLINFOW {
                                cbSize: std::mem::offset_of!(TTTOOLINFOW, lpReserved) as u32,
                                hwnd: toolbar,
                                uId: command as usize,
                                lpszText: PWSTR(text.as_mut_ptr()),
                                ..Default::default()
                            };
                            SendMessageW(
                                tips,
                                TTM_GETTEXTW,
                                Some(WPARAM(text.len())),
                                Some(LPARAM(&mut info as *mut _ as isize)),
                            );
                            let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
                            Ok(String::from_utf16_lossy(&text[..end]))
                        };
                        for (command, expected) in toolbar_tips {
                            observed.push(toolbar_tip(command, expected));
                            let actual = native_toolbar_tip(command, expected)?;
                            assert_eq!(
                                actual, expected,
                                "real ToolbarWindow32 tooltip for button {command} must resolve"
                            );
                        }
                        for (command, expected) in control_tips {
                            observed.push(read_control_tooltip(frame, command, expected)?);
                        }
                        SendMessageW(frame, WM_COMMAND, Some(WPARAM(73)), None);
                        observed.push(toolbar_tip(73, "Switch to dark theme (Ctrl+Shift+L)."));
                        SendMessageW(frame, WM_COMMAND, Some(WPARAM(89)), None);
                        let reviewed_tip = native_toolbar_tip(
                            89,
                            "Unmark the selected file as reviewed for its displayed content and diff options.",
                        )?;
                        assert_eq!(
                            reviewed_tip,
                            "Unmark the selected file as reviewed for its displayed content and diff options."
                        );
                        let status = "Source error: the provider could not read first.rs in the current revision.\nAction refused: the source changed. Refresh the review before you try this action again.";
                        let wide: Vec<_> = status.encode_utf16().chain([0]).collect();
                        SetWindowTextW(
                            GetDlgItem(Some(frame), 14).map_err(|error| error.to_string())?,
                            PCWSTR(wide.as_ptr()),
                        )
                        .map_err(|error| error.to_string())?;
                        observed.push(read_control_tooltip(frame, 14, status)?);
                        expected.push(status.to_owned());
                        PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0))
                            .map_err(|error| error.to_string())
                    },
                    |_| Ok(()),
                    runtime,
                )
                .unwrap();
    assert_eq!(observed, expected);
}

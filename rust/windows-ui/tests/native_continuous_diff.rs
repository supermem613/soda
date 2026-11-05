#![cfg(windows)]

#[path = "support/test_resource.rs"]
mod test_resource;

use soda_ui_contract::{DisplayRow, RowKind, SourceLine, TextFile, TextSnapshot, Utf8Offset};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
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
fn file_scope_defaults_single_and_is_independent_of_context_and_columns() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let mut observed = None;
    soda_windows_ui::run(
        vec![
            fixture("first.rs", "first\n"),
            fixture("second.rs", "second\n"),
        ],
        // SAFETY: The ready callback inspects and commands only this process's owned frame on its STA.
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let menu = GetMenu(frame);
            let checked = |command| {
                let state = GetMenuState(menu, command, MF_BYCOMMAND);
                state != u32::MAX && state & MF_CHECKED.0 != 0
            };
            let label = |command| {
                let mut buffer = [0; 64];
                let count = GetMenuStringW(menu, command, Some(&mut buffer), MF_BYCOMMAND);
                String::from_utf16_lossy(&buffer[..count as usize]).replace('&', "")
            };
            let initial = (label(75), label(76), checked(75));
            SendMessageW(frame, WM_COMMAND, Some(WPARAM(76)), None);
            let all = (checked(76), checked(62), checked(64));
            SendMessageW(frame, WM_COMMAND, Some(WPARAM(75)), None);
            observed = Some((initial, all, checked(75)));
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
        Some((
            ("Single file".to_owned(), "All files".to_owned(), true),
            (true, true, true),
            true
        )),
        "file scope is an independent native command, with Single file as the default"
    );
}

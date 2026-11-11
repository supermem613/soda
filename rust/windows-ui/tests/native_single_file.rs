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
fn view_menu_exposes_the_retained_display_controls() {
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
            "Split / Unified\tCtrl+\\".to_owned(),
            "Switch theme\tCtrl+Shift+L".to_owned(),
        ]),
        "the selected-file viewer keeps the context, column, and theme controls"
    );
}

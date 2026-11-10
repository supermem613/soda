//! Cross-process owned tree select and native document read for live tests.
//! Handles stay inside this helper. Callers hold ActiveDesktop around select.

use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows::core::{Result, HRESULT, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_INSUFFICIENT_BUFFER, HWND, LPARAM, RECT, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::Controls::{
    NMTREEVIEWW, TVIF_PARAM, TVITEMW, TVM_GETCOUNT, TVN_SELCHANGEDW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetClientRect, GetDlgCtrlID, GetMenu,
    GetMenuItemCount, GetMenuItemID, GetMenuState, GetMenuStringW, GetSubMenu, GetWindowLongW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, PostMessageW, SendMessageW, BM_CLICK,
    CBN_SELCHANGE, CB_GETCOUNT, CB_GETCURSEL, CB_GETLBTEXT, CB_GETLBTEXTLEN, CB_SETCURSEL,
    ES_READONLY, GWL_STYLE, HMENU, MF_BYPOSITION, MF_DISABLED, MF_GRAYED, WM_CLOSE, WM_COMMAND,
    WM_COPYDATA, WM_GETTEXT, WM_GETTEXTLENGTH, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_NOTIFY, WM_NULL,
    WM_SETTEXT,
};

#[repr(C)]
struct NativeCopyData {
    dw_data: usize,
    cb_data: u32,
    lp_data: *mut c_void,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn IsWindowEnabled(hwnd: HWND) -> windows::core::BOOL;
    fn SetCursorPos(x: i32, y: i32) -> windows::core::BOOL;
    fn mouse_event(dw_flags: u32, dx: u32, dy: u32, dw_data: u32, dw_extra_info: usize);
}

struct Found {
    pid: u32,
    frame: HWND,
    tree: HWND,
    pane: HWND,
    combo: HWND,
}

unsafe extern "system" fn child(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
    unsafe {
        let found = &mut *(data.0 as *mut Found);
        let mut name = [0u16; 256];
        let size = GetClassNameW(hwnd, &mut name);
        let class = String::from_utf16_lossy(&name[..size.max(0) as usize]);
        if class == "SysTreeView32" {
            found.tree = hwnd;
        }
        if class == "SodaNativeDiffPane" {
            found.pane = hwnd;
        }
        if class == "ComboBox" && GetDlgCtrlID(hwnd) == 24 {
            found.combo = hwnd;
        }
        true.into()
    }
}

unsafe extern "system" fn top(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let found = &mut *(data.0 as *mut Found);
        if pid != found.pid {
            return true.into();
        }
        let mut name = [0u16; 256];
        let size = GetClassNameW(hwnd, &mut name);
        if String::from_utf16_lossy(&name[..size.max(0) as usize]) == "SodaNativeReview" {
            found.frame = hwnd;
            let _ = EnumChildWindows(Some(hwnd), Some(child), data);
        }
        true.into()
    }
}

fn class_of(hwnd: HWND) -> String {
    let mut name = [0u16; 256];
    let size = unsafe { GetClassNameW(hwnd, &mut name) };
    String::from_utf16_lossy(&name[..size.max(0) as usize])
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FrameCandidate {
    ExactPid,
    UniqueFallback,
}

fn choose_frame_candidate(
    expected_pid: u32,
    candidate_pid: u32,
    exact_available: bool,
    unique_fallback_available: bool,
) -> Option<FrameCandidate> {
    if exact_available && candidate_pid == expected_pid {
        return Some(FrameCandidate::ExactPid);
    }
    if !exact_available && unique_fallback_available {
        return Some(FrameCandidate::UniqueFallback);
    }
    None
}

struct FallbackFound {
    pid: u32,
    count: usize,
    frame: HWND,
    tree: HWND,
    pane: HWND,
    combo: HWND,
}

unsafe extern "system" fn fallback_top(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
    unsafe {
        let mut name = [0u16; 256];
        let size = GetClassNameW(hwnd, &mut name);
        let class = String::from_utf16_lossy(&name[..size.max(0) as usize]);
        if class != "SodaNativeReview" {
            return true.into();
        }
        let fallback = &mut *(data.0 as *mut FallbackFound);
        fallback.count += 1;
        if fallback.frame.is_invalid() {
            fallback.frame = hwnd;
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            fallback.pid = pid;
            let mut found = Found {
                pid,
                frame: hwnd,
                tree: HWND::default(),
                pane: HWND::default(),
                combo: HWND::default(),
            };
            let _ = EnumChildWindows(
                Some(hwnd),
                Some(child),
                LPARAM(&mut found as *mut Found as isize),
            );
            fallback.tree = found.tree;
            fallback.pane = found.pane;
            fallback.combo = found.combo;
        }
        true.into()
    }
}

fn locate(pid: u32) -> Result<Found> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let mut found = Found {
            pid,
            frame: HWND::default(),
            tree: HWND::default(),
            pane: HWND::default(),
            combo: HWND::default(),
        };
        unsafe {
            EnumWindows(Some(top), LPARAM((&mut found as *mut Found) as isize))?;
        }
        if !found.frame.is_invalid() && !found.tree.is_invalid() && !found.pane.is_invalid() {
            unsafe {
                SendMessageW(found.frame, WM_NULL, None, None);
            }
            return Ok(found);
        }
        let mut fallback = FallbackFound {
            pid,
            count: 0,
            frame: HWND::default(),
            tree: HWND::default(),
            pane: HWND::default(),
            combo: HWND::default(),
        };
        unsafe {
            EnumWindows(
                Some(fallback_top),
                LPARAM(&mut fallback as *mut FallbackFound as isize),
            )?;
        }
        let candidate = choose_frame_candidate(
            pid,
            fallback.pid,
            !found.frame.is_invalid() && !found.tree.is_invalid() && !found.pane.is_invalid(),
            fallback.count == 1,
        );
        if matches!(candidate, Some(FrameCandidate::UniqueFallback))
            && !fallback.frame.is_invalid()
            && !fallback.tree.is_invalid()
            && !fallback.pane.is_invalid()
        {
            unsafe {
                SendMessageW(fallback.frame, WM_NULL, None, None);
            }
            return Ok(Found {
                pid,
                frame: fallback.frame,
                tree: fallback.tree,
                pane: fallback.pane,
                combo: fallback.combo,
            });
        }
        if Instant::now() >= deadline {
            return Err(windows::core::Error::new(
                HRESULT(0x80004005u32 as i32),
                format!(
                    "live viewer hwnd not ready pid={pid} frame={} tree={} pane={}",
                    class_of(found.frame),
                    class_of(found.tree),
                    class_of(found.pane)
                ),
            ));
        }
        std::thread::yield_now();
    }
}

fn select_named_file(frame: HWND, tree: HWND, pane: HWND, file_name: &str) -> Result<()> {
    unsafe {
        let count = SendMessageW(tree, TVM_GETCOUNT, None, None).0 as usize;
        if count == 0 {
            return Err(windows::core::Error::new(
                HRESULT(0x80004005u32 as i32),
                "live native tree has no files",
            ));
        }
        for _ in 0..count {
            let text = native_pane_text(pane, 1)?;
            if text.contains(file_name) {
                return Ok(());
            }
            SendMessageW(frame, WM_COMMAND, Some(WPARAM(3)), None);
        }
        Err(windows::core::Error::new(
            HRESULT(0x80004005u32 as i32),
            format!("live native tree has no file {file_name}"),
        ))
    }
}

fn native_pane_text(pane: HWND, kind: usize) -> Result<String> {
    let response = std::env::temp_dir().join(format!(
        "soda-native-probe-{}-{}-{}.txt",
        std::process::id(),
        kind,
        pane.0 as isize
    ));
    let _ = std::fs::remove_file(&response);
    let wide = response
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let mut copy = NativeCopyData {
        dw_data: kind,
        cb_data: (wide.len() * 2) as u32,
        lp_data: wide.as_ptr() as *mut c_void,
    };
    unsafe {
        SendMessageW(
            pane,
            WM_COPYDATA,
            Some(WPARAM(0)),
            Some(LPARAM((&mut copy as *mut NativeCopyData) as isize)),
        );
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(text) = std::fs::read_to_string(&response) {
            let _ = std::fs::remove_file(&response);
            return Ok(text);
        }
        if Instant::now() >= deadline {
            return Err(windows::core::Error::new(
                HRESULT(0x80004005u32 as i32),
                "native pane text probe did not return",
            ));
        }
        std::thread::yield_now();
    }
}

fn document_text(pane: HWND) -> Result<String> {
    native_pane_text(pane, 1)
}

fn visible_text(pane: HWND) -> Result<String> {
    native_pane_text(pane, 2)
}

pub fn click_pane_text_for_pid(pid: u32) -> Result<()> {
    let found = locate(pid)?;
    let mut client = RECT::default();
    unsafe {
        GetClientRect(found.pane, &mut client)?;
        let point = LPARAM(
            (((client.right / 3) as u16 as u32) | (((client.bottom / 3) as u16 as u32) << 16))
                as isize,
        );
        SendMessageW(found.pane, WM_LBUTTONDOWN, Some(WPARAM(0)), Some(point));
        SendMessageW(found.pane, WM_LBUTTONUP, Some(WPARAM(0)), Some(point));
        SendMessageW(found.frame, WM_NULL, None, None);
        SendMessageW(found.pane, WM_NULL, None, None);
    }
    Ok(())
}

pub fn real_click_pane_text_for_pid(pid: u32) -> Result<()> {
    let found = locate(pid)?;
    let mut pane = RECT::default();
    unsafe {
        GetWindowRect(found.pane, &mut pane)?;
        for y_part in [1, 2, 3] {
            for x_part in [1, 2, 3] {
                let x = pane.left + ((pane.right - pane.left) * x_part) / 4;
                let y = pane.top + ((pane.bottom - pane.top) * y_part) / 4;
                if !SetCursorPos(x, y).as_bool() {
                    return Err(windows::core::Error::from_thread());
                }
                mouse_event(0x0002, 0, 0, 0, 0);
                mouse_event(0x0004, 0, 0, 0, 0);
                SendMessageW(found.frame, WM_NULL, None, None);
                SendMessageW(found.pane, WM_NULL, None, None);
            }
        }
    }
    Ok(())
}

/// Held process handle so GetExitCodeProcess still works after the viewer exits.
pub struct OwnedProcessQuery {
    handle: windows::Win32::Foundation::HANDLE,
    pub pid: u32,
}

impl OwnedProcessQuery {
    pub fn open(pid: u32) -> Result<Self> {
        unsafe {
            let handle = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                false,
                pid,
            )?;
            Ok(Self { handle, pid })
        }
    }

    /// `still_active` is WaitForSingleObject timeout. `exit_code` is GetExitCodeProcess.
    pub fn exit_code(&self) -> Result<(bool, u32)> {
        unsafe {
            let wait = WaitForSingleObject(self.handle, 0);
            let mut exit = 0u32;
            GetExitCodeProcess(self.handle, &mut exit)?;
            Ok((wait == WAIT_TIMEOUT, exit))
        }
    }

    /// Win32 image path for this pid. Input size is the live buffer length.
    pub fn image_path(&self) -> Result<String> {
        unsafe {
            let mut buffer = vec![0u16; 1];
            loop {
                let mut size = buffer.len() as u32;
                match QueryFullProcessImageNameW(
                    self.handle,
                    PROCESS_NAME_WIN32,
                    PWSTR(buffer.as_mut_ptr()),
                    &mut size,
                ) {
                    Ok(()) => {
                        return Ok(String::from_utf16_lossy(&buffer[..size as usize]));
                    }
                    Err(error) if error.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() => {
                        let required = size as usize;
                        if required > buffer.len() {
                            buffer.resize(required, 0);
                            continue;
                        }
                        let Some(next) = buffer.len().checked_mul(2) else {
                            return Err(error);
                        };
                        buffer.resize(next, 0);
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
}

/// Observed viewer identity for a launched live pid. Paths are queried, not inferred.
pub struct LaunchedViewerIdentity {
    pub image_path: String,
    pub viewer_pid: u32,
    pub client_pid: u32,
    pub frame: usize,
    pub pane: usize,
}

pub fn launched_viewer_identity(pid: u32) -> Result<LaunchedViewerIdentity> {
    let found = locate(pid)?;
    let query = OwnedProcessQuery::open(pid)?;
    Ok(LaunchedViewerIdentity {
        image_path: query.image_path()?,
        viewer_pid: pid,
        client_pid: std::process::id(),
        frame: found.frame.0 as usize,
        pane: found.pane.0 as usize,
    })
}

impl Drop for OwnedProcessQuery {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

/// Toggle Split / Unified on the owned live frame. Matches window.rs SPLIT_COMMAND.
pub fn send_split_command_for_pid(pid: u32) -> Result<()> {
    const SPLIT_COMMAND: usize = 1;
    let found = locate(pid)?;
    unsafe {
        SendMessageW(
            found.frame,
            WM_COMMAND,
            Some(WPARAM(SPLIT_COMMAND)),
            Some(LPARAM(0)),
        );
    }
    Ok(())
}

/// Read History source ComboBox item labels for `pid`.
pub fn history_combo_labels_for_pid(pid: u32) -> Result<Vec<String>> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let found = locate(pid)?;
        if found.combo.is_invalid() {
            if Instant::now() >= deadline {
                return Err(windows::core::Error::new(
                    HRESULT(0x80004005u32 as i32),
                    format!("live viewer has no History source ComboBox pid={pid}"),
                ));
            }
            std::thread::yield_now();
            continue;
        }
        let mut labels = Vec::new();
        unsafe {
            let count = SendMessageW(found.combo, CB_GETCOUNT, None, None).0;
            for index in 0..count.max(0) {
                let len = SendMessageW(
                    found.combo,
                    CB_GETLBTEXTLEN,
                    Some(WPARAM(index as usize)),
                    None,
                )
                .0;
                if len < 0 {
                    continue;
                }
                let mut text = vec![0u16; (len as usize).saturating_add(1)];
                let copied = SendMessageW(
                    found.combo,
                    CB_GETLBTEXT,
                    Some(WPARAM(index as usize)),
                    Some(LPARAM(text.as_mut_ptr() as isize)),
                )
                .0;
                if copied < 0 {
                    continue;
                }
                labels.push(String::from_utf16_lossy(&text[..copied as usize]));
            }
        }
        if !labels.is_empty() || Instant::now() >= deadline {
            return Ok(labels);
        }
        std::thread::yield_now();
    }
}

/// Read the current History source ComboBox label for `pid`.
pub fn current_history_source_label_for_pid(pid: u32) -> Result<String> {
    let found = locate(pid)?;
    if found.combo.is_invalid() {
        return Err(windows::core::Error::new(
            HRESULT(0x80004005u32 as i32),
            format!("live viewer has no History source ComboBox pid={pid}"),
        ));
    }
    unsafe {
        let index = SendMessageW(found.combo, CB_GETCURSEL, None, None).0;
        if index < 0 {
            return Ok(String::new());
        }
        let len = SendMessageW(
            found.combo,
            CB_GETLBTEXTLEN,
            Some(WPARAM(index as usize)),
            None,
        )
        .0;
        if len < 0 {
            return Ok(String::new());
        }
        let mut text = vec![0u16; (len as usize).saturating_add(1)];
        let copied = SendMessageW(
            found.combo,
            CB_GETLBTEXT,
            Some(WPARAM(index as usize)),
            Some(LPARAM(text.as_mut_ptr() as isize)),
        )
        .0;
        if copied < 0 {
            return Ok(String::new());
        }
        Ok(String::from_utf16_lossy(&text[..copied as usize]))
    }
}

/// Select a History source ComboBox item whose label contains `oid_prefix`.
/// Uses the owned ComboBox strings and posts CBN_SELCHANGE to the frame.
pub fn select_history_source_for_pid(pid: u32, oid_prefix: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let found = locate(pid)?;
        if found.combo.is_invalid() {
            if Instant::now() >= deadline {
                return Err(windows::core::Error::new(
                    HRESULT(0x80004005u32 as i32),
                    format!("live viewer has no History source ComboBox pid={pid}"),
                ));
            }

            std::thread::yield_now();
            continue;
        }
        unsafe {
            let count = SendMessageW(found.combo, CB_GETCOUNT, None, None).0;
            if count > 0 {
                for index in 0..count {
                    let len = SendMessageW(
                        found.combo,
                        CB_GETLBTEXTLEN,
                        Some(WPARAM(index as usize)),
                        None,
                    )
                    .0;
                    if len < 0 {
                        continue;
                    }
                    let mut text = vec![0u16; (len as usize).saturating_add(1)];
                    let copied = SendMessageW(
                        found.combo,
                        CB_GETLBTEXT,
                        Some(WPARAM(index as usize)),
                        Some(LPARAM(text.as_mut_ptr() as isize)),
                    )
                    .0;
                    if copied < 0 {
                        continue;
                    }
                    let label = String::from_utf16_lossy(&text[..copied as usize]);
                    if label.contains(oid_prefix) {
                        SendMessageW(
                            found.combo,
                            CB_SETCURSEL,
                            Some(WPARAM(index as usize)),
                            None,
                        );
                        SendMessageW(
                            found.frame,
                            WM_COMMAND,
                            Some(WPARAM((CBN_SELCHANGE as usize) << 16)),
                            Some(LPARAM(found.combo.0 as isize)),
                        );
                        return Ok(());
                    }
                }
            }
        }
        if Instant::now() >= deadline {
            return Err(windows::core::Error::new(
                HRESULT(0x80004005u32 as i32),
                format!("live History source ComboBox has no item {oid_prefix} pid={pid}"),
            ));
        }
        std::thread::yield_now();
    }
}

/// Close the SodaNativeReview frame for `pid` with WM_CLOSE.
/// Use this for in-process STA hosts. Do not terminate the test process.
pub fn close_review_frame(pid: u32) -> Result<()> {
    let found = locate(pid)?;
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
    }
    Ok(())
}

/// Read the live pane document without changing the tree selection.
pub fn document_text_for_pid(pid: u32) -> Result<String> {
    let found = locate(pid)?;
    unsafe {
        SendMessageW(found.frame, WM_NULL, None, None);
        SendMessageW(found.pane, WM_NULL, None, None);
    }
    document_text(found.pane)
}

/// Read the owned live frame caption without changing selection or viewport.
pub fn frame_title_for_pid(pid: u32) -> Result<String> {
    let found = locate(pid)?;
    let mut title = [0u16; 512];
    let size = unsafe { GetWindowTextW(found.frame, &mut title) };
    Ok(String::from_utf16_lossy(&title[..size.max(0) as usize]))
}

/// Read the live pane visible text without changing the tree selection.
pub fn visible_text_for_pid(pid: u32) -> Result<String> {
    let found = locate(pid)?;
    unsafe {
        SendMessageW(found.frame, WM_NULL, None, None);
        SendMessageW(found.pane, WM_NULL, None, None);
    }
    visible_text(found.pane)
}

/// Poll the live pane until `needle` is visible or the admission deadline elapses.
pub fn wait_document_contains(pid: u32, needle: &str) -> Result<String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut last_error = None;
    loop {
        match document_text_for_pid(pid) {
            Ok(text) if text.contains(needle) || Instant::now() >= deadline => return Ok(text),
            Ok(_) => {}
            Err(error) => {
                if Instant::now() >= deadline {
                    return Err(error);
                }
                last_error = Some(error);
            }
        }
        if Instant::now() >= deadline {
            return Err(last_error.unwrap_or_else(|| {
                windows::core::Error::new(
                    HRESULT(0x80004005u32 as i32),
                    format!("live document never contained {needle}"),
                )
            }));
        }
        std::thread::yield_now();
    }
}

/// Count items in the owned live tree. Used to wait until a same-path second
/// identity row is actually present before delivering `TVN_SELCHANGED`.
pub fn tree_item_count(pid: u32) -> Result<usize> {
    let found = locate(pid)?;
    let count = unsafe { SendMessageW(found.tree, TVM_GETCOUNT, None, None).0 };
    Ok(count as usize)
}

struct NamedControl {
    name: String,
    found: HWND,
}

unsafe extern "system" fn named_control(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
    unsafe {
        let target = &mut *(data.0 as *mut NamedControl);
        let mut text = [0u16; 256];
        let size = GetWindowTextW(hwnd, &mut text);
        if size > 0 {
            let label = String::from_utf16_lossy(&text[..size as usize]);
            let label = label.split('\t').next().unwrap_or(&label).replace('&', "");
            if label.trim() == target.name {
                target.found = hwnd;
                return false.into();
            }
        }
        let _ = EnumChildWindows(Some(hwnd), Some(named_control), data);
        true.into()
    }
}

fn find_named_control(frame: HWND, name: &str) -> Result<HWND> {
    let mut target = NamedControl {
        name: name.to_owned(),
        found: HWND::default(),
    };
    unsafe {
        let _ = EnumChildWindows(
            Some(frame),
            Some(named_control),
            LPARAM(&mut target as *mut NamedControl as isize),
        );
    }
    if target.found.is_invalid() {
        Err(windows::core::Error::new(
            HRESULT(0x80004005u32 as i32),
            format!("native control {name:?} not found"),
        ))
    } else {
        Ok(target.found)
    }
}

pub fn review_button_enabled_for_pid(pid: u32, name: &str) -> Result<bool> {
    let found = locate(pid)?;
    if let Ok(control) = find_named_control(found.frame, name) {
        return Ok(unsafe { IsWindowEnabled(control).as_bool() });
    }
    find_menu_command(unsafe { GetMenu(found.frame) }, name)?
        .map(|(_, enabled)| enabled)
        .ok_or_else(|| {
            windows::core::Error::new(
                HRESULT(0x80004005u32 as i32),
                format!("native review action {name:?} not found"),
            )
        })
}

fn find_menu_command(menu: HMENU, name: &str) -> Result<Option<(u32, bool)>> {
    if menu.is_invalid() {
        return Ok(None);
    }
    for index in 0..unsafe { GetMenuItemCount(Some(menu)) } {
        let length = unsafe { GetMenuStringW(menu, index as u32, None, MF_BYPOSITION) };
        let mut text = vec![0u16; length as usize + 1];
        let length = unsafe { GetMenuStringW(menu, index as u32, Some(&mut text), MF_BYPOSITION) };
        let label = String::from_utf16_lossy(&text[..length as usize]);
        let label = label.split('\t').next().unwrap_or(&label).replace('&', "");
        if label.trim() == name {
            let state = unsafe { GetMenuState(menu, index as u32, MF_BYPOSITION) };
            let command = unsafe { GetMenuItemID(menu, index) };
            return Ok(Some((command, state & (MF_DISABLED.0 | MF_GRAYED.0) == 0)));
        }
        if let Some(command) = find_menu_command(unsafe { GetSubMenu(menu, index) }, name)? {
            return Ok(Some(command));
        }
    }
    Ok(None)
}

pub fn invoke_review_button_for_pid(pid: u32, name: &str) -> Result<()> {
    let found = locate(pid)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(control) = find_named_control(found.frame, name) {
            if unsafe { IsWindowEnabled(control).as_bool() } {
                unsafe {
                    SendMessageW(control, BM_CLICK, None, None);
                }
                return Ok(());
            }
        }
        if let Some((command, true)) = find_menu_command(unsafe { GetMenu(found.frame) }, name)? {
            unsafe {
                SendMessageW(
                    found.frame,
                    WM_COMMAND,
                    Some(WPARAM(command as usize)),
                    None,
                );
            }
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(windows::core::Error::new(
                HRESULT(0x80004005u32 as i32),
                format!("native review button {name:?} did not become available"),
            ));
        }
        std::thread::yield_now();
    }
}

pub fn set_review_action_input_for_pid(pid: u32, text: &str) -> Result<()> {
    set_review_action_edit(pid, 12, text)
}

pub fn set_review_action_line_for_pid(pid: u32, text: &str) -> Result<()> {
    set_review_action_edit(pid, 16, text)
}

pub fn set_review_note_for_pid(pid: u32, text: &str) -> Result<()> {
    set_review_action_edit(pid, 47, text)
}

pub fn review_context_for_pid(pid: u32) -> Result<(String, bool)> {
    review_action_value_for_pid(pid, 48)
}

pub fn select_review_thread_for_pid(pid: u32, index: usize) -> Result<()> {
    let found = locate(pid)?;
    unsafe {
        let combo = windows::Win32::UI::WindowsAndMessaging::GetDlgItem(Some(found.frame), 46)?;
        if SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(index)), None).0 < 0 {
            return Err(windows::core::Error::new(
                HRESULT(0x80004005u32 as i32),
                "review thread unavailable",
            ));
        }
    }
    Ok(())
}

fn set_review_action_edit(pid: u32, control: i32, text: &str) -> Result<()> {
    let found = locate(pid)?;
    unsafe {
        let input =
            windows::Win32::UI::WindowsAndMessaging::GetDlgItem(Some(found.frame), control)?;
        if class_of(input) != "Edit" {
            return Err(windows::core::Error::new(
                HRESULT(0x80004005u32 as i32),
                "owned native action input is not an EDIT control",
            ));
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while !windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(input).as_bool()
            || !IsWindowEnabled(input).as_bool()
        {
            if Instant::now() >= deadline {
                return Err(windows::core::Error::new(
                    HRESULT(0x80004005u32 as i32),
                    "owned native action input did not become visible and enabled",
                ));
            }
            std::thread::yield_now();
        }
        let wide = text
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        if SendMessageW(
            input,
            WM_SETTEXT,
            None,
            Some(LPARAM(wide.as_ptr() as isize)),
        )
        .0 == 0
        {
            return Err(windows::core::Error::from_thread());
        }
        let mut actual = vec![0u16; wide.len()];
        let size = SendMessageW(
            input,
            WM_GETTEXT,
            Some(WPARAM(actual.len())),
            Some(LPARAM(actual.as_mut_ptr() as isize)),
        )
        .0;
        let actual = String::from_utf16_lossy(&actual[..size.max(0) as usize]);
        if actual != text {
            return Err(windows::core::Error::new(
                HRESULT(0x80004005u32 as i32),
                "owned native EDIT value differs from the requested input",
            ));
        }
        Ok(())
    }
}

pub fn review_action_input_for_pid(pid: u32) -> Result<(String, bool)> {
    review_action_value_for_pid(pid, 12)
}

pub fn review_merge_preview_for_pid(pid: u32) -> Result<(String, bool)> {
    review_action_value_for_pid(pid, 23)
}

fn review_action_value_for_pid(pid: u32, control: i32) -> Result<(String, bool)> {
    let found = locate(pid)?;
    unsafe {
        let input =
            windows::Win32::UI::WindowsAndMessaging::GetDlgItem(Some(found.frame), control)?;
        let length = SendMessageW(input, WM_GETTEXTLENGTH, None, None).0;
        let mut text = vec![0u16; length.max(0) as usize + 1];
        let size = SendMessageW(
            input,
            WM_GETTEXT,
            Some(WPARAM(text.len())),
            Some(LPARAM(text.as_mut_ptr() as isize)),
        )
        .0;
        let value = String::from_utf16_lossy(&text[..size.max(0) as usize]);
        let readonly = GetWindowLongW(input, GWL_STYLE) & ES_READONLY != 0;
        Ok((value, readonly))
    }
}

pub fn select_review_merge_target_for_pid(
    pid: u32,
    reference: usize,
    chunk: Option<usize>,
) -> Result<()> {
    let found = locate(pid)?;
    unsafe {
        for (control, index) in [(21, Some(reference)), (22, chunk)] {
            let Some(index) = index else { continue };
            let combo =
                windows::Win32::UI::WindowsAndMessaging::GetDlgItem(Some(found.frame), control)?;
            let deadline = Instant::now() + Duration::from_secs(10);
            while !windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(combo).as_bool() {
                if Instant::now() >= deadline {
                    return Err(windows::core::Error::new(
                        HRESULT(0x80004005u32 as i32),
                        "merge selector unavailable",
                    ));
                }
                std::thread::yield_now();
            }
            if SendMessageW(
                combo,
                windows::Win32::UI::WindowsAndMessaging::CB_SETCURSEL,
                Some(WPARAM(index)),
                None,
            )
            .0 < 0
            {
                return Err(windows::core::Error::new(
                    HRESULT(0x80004005u32 as i32),
                    "merge choice index unavailable",
                ));
            }
            SendMessageW(
                found.frame,
                WM_COMMAND,
                Some(WPARAM(
                    control as usize
                        | ((windows::Win32::UI::WindowsAndMessaging::CBN_SELCHANGE as usize) << 16),
                )),
                Some(LPARAM(combo.0 as isize)),
            );
        }
        Ok(())
    }
}

pub fn review_action_status_for_pid(pid: u32) -> Result<String> {
    let found = locate(pid)?;
    unsafe {
        let status = windows::Win32::UI::WindowsAndMessaging::GetDlgItem(Some(found.frame), 14)?;
        let mut text = [0u16; 4096];
        let size = GetWindowTextW(status, &mut text);
        Ok(String::from_utf16_lossy(&text[..size.max(0) as usize]))
    }
}

/// Deliver `TVN_SELCHANGED` for `index` to the owned frame. This is a real tree
/// notification, not a extracted identity comparator.
pub fn send_tree_selchanged(pid: u32, index: usize) -> Result<()> {
    let found = locate(pid)?;
    let mut notification = NMTREEVIEWW {
        hdr: windows::Win32::UI::Controls::NMHDR {
            hwndFrom: found.tree,
            idFrom: 0,
            code: TVN_SELCHANGEDW,
        },
        action: windows::Win32::UI::Controls::NM_TREEVIEW_ACTION(0),
        itemOld: TVITEMW::default(),
        itemNew: TVITEMW {
            mask: TVIF_PARAM,
            lParam: LPARAM(index as isize),
            ..Default::default()
        },
        ptDrag: windows::Win32::Foundation::POINT::default(),
    };
    unsafe {
        SendMessageW(
            found.frame,
            WM_NOTIFY,
            Some(WPARAM(0)),
            Some(LPARAM((&mut notification as *mut NMTREEVIEWW) as isize)),
        );
        SendMessageW(found.frame, WM_NULL, None, None);
        SendMessageW(found.pane, WM_NULL, None, None);
    }
    Ok(())
}

/// Select `file_name` in the owned live tree, then read the pane document natively.
pub fn select_file_and_document_text(pid: u32, file_name: &str) -> Result<String> {
    let found = locate(pid)?;
    select_named_file(found.frame, found.tree, found.pane, file_name)?;
    unsafe {
        SendMessageW(found.frame, WM_NULL, None, None);
        SendMessageW(found.pane, WM_NULL, None, None);
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut last_error = None;
    loop {
        match document_text(found.pane) {
            Ok(text) => {
                let loading = text.contains("Loading —") || text.contains("Source unavailable");
                if !loading || Instant::now() >= deadline {
                    return Ok(text);
                }
            }
            Err(error) => {
                if Instant::now() >= deadline {
                    return Err(error);
                }
                last_error = Some(error);
            }
        }
        if Instant::now() >= deadline {
            return Err(last_error.unwrap_or_else(|| {
                windows::core::Error::new(
                    HRESULT(0x80004005u32 as i32),
                    format!("live document never left loading after select {file_name}"),
                )
            }));
        }
        std::thread::yield_now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_lookup_prefers_exact_pid() {
        assert_eq!(
            choose_frame_candidate(1234, 1234, true, true),
            Some(FrameCandidate::ExactPid)
        );
    }

    #[test]
    fn frame_lookup_accepts_one_fallback_frame_when_pid_mismatch() {
        assert_eq!(
            choose_frame_candidate(1234, 5678, false, true),
            Some(FrameCandidate::UniqueFallback)
        );
    }

    #[test]
    fn frame_lookup_rejects_ambiguous_fallback() {
        assert_eq!(choose_frame_candidate(1234, 5678, false, false), None);
    }
}

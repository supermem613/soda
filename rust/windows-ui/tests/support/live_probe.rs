//! Cross-process owned tree select and passive UIA document read for live tests.
//! Handles stay inside this helper. Callers hold ActiveDesktop around select.

use std::time::{Duration, Instant};

use windows::core::{Result, HRESULT, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_INSUFFICIENT_BUFFER, HWND, LPARAM, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomationSelectionItemPattern, IUIAutomationTextPattern,
    TreeScope_Descendants, UIA_NamePropertyId, UIA_SelectionItemPatternId, UIA_TextPatternId,
};
use windows::Win32::UI::Controls::{
    NMTREEVIEWW, TVIF_PARAM, TVITEMW, TVM_GETCOUNT, TVN_SELCHANGEDW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetDlgCtrlID, GetWindowTextW,
    GetWindowThreadProcessId, PostMessageW, SendMessageW, CBN_SELCHANGE, CB_GETCOUNT, CB_GETCURSEL,
    CB_GETLBTEXT, CB_GETLBTEXTLEN, CB_SETCURSEL, WM_CLOSE, WM_COMMAND, WM_NOTIFY, WM_NULL,
};

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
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

fn select_named_file(tree: HWND, file_name: &str) -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _apartment = Apartment;
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let root = loop {
            match automation.ElementFromHandle(tree) {
                Ok(element) => break element,
                Err(error) => {
                    if error.code() != HRESULT(0x80004005u32 as i32) || Instant::now() >= deadline {
                        return Err(windows::core::Error::new(
                            error.code(),
                            format!("tree admission: {error}"),
                        ));
                    }
                    std::thread::yield_now();
                }
            }
        };
        let condition =
            automation.CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(file_name))?;
        loop {
            match root.FindFirst(TreeScope_Descendants, &condition) {
                Ok(item) => {
                    item.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                        UIA_SelectionItemPatternId,
                    )?
                    .Select()?;
                    return Ok(());
                }
                Err(error) => {
                    if Instant::now() >= deadline {
                        return Err(windows::core::Error::new(
                            HRESULT(0x80004005u32 as i32),
                            format!("live tree has no file {file_name}: {error}"),
                        ));
                    }
                    std::thread::yield_now();
                }
            }
        }
    }
}

fn document_text(pane: HWND) -> Result<String> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _apartment = Apartment;
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let element = loop {
            match automation.ElementFromHandle(pane) {
                Ok(element) => break element,
                Err(error) => {
                    if error.code() != HRESULT(0x80004005u32 as i32) || Instant::now() >= deadline {
                        return Err(windows::core::Error::new(
                            error.code(),
                            format!("pane admission: {error}"),
                        ));
                    }
                    std::thread::yield_now();
                }
            }
        };
        let pattern = element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)?;
        let range = pattern.DocumentRange()?;
        Ok(range.GetText(-1)?.to_string())
    }
}

fn visible_text(pane: HWND) -> Result<String> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _apartment = Apartment;
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let element = loop {
            match automation.ElementFromHandle(pane) {
                Ok(element) => break element,
                Err(error) => {
                    if error.code() != HRESULT(0x80004005u32 as i32) || Instant::now() >= deadline {
                        return Err(windows::core::Error::new(
                            error.code(),
                            format!("pane admission: {error}"),
                        ));
                    }
                    std::thread::yield_now();
                }
            }
        };
        let pattern = element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)?;
        let ranges = pattern.GetVisibleRanges()?;
        let mut text = String::new();
        for index in 0..ranges.Length()? {
            text.push_str(&ranges.GetElement(index)?.GetText(-1)?.to_string());
        }
        Ok(text)
    }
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

/// Read the live pane document through UIA without changing the tree selection.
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

/// Read the live pane visible ranges through UIA without changing the tree selection.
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

pub fn review_button_enabled_for_pid(pid: u32, name: &str) -> Result<bool> {
    let found = locate(pid)?;
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _apartment = Apartment;
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let condition =
            automation.CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(name))?;
        automation
            .ElementFromHandle(found.frame)?
            .FindFirst(TreeScope_Descendants, &condition)?
            .CurrentIsEnabled()
            .map(|enabled| enabled.as_bool())
    }
}

pub fn invoke_review_button_for_pid(pid: u32, name: &str) -> Result<()> {
    let found = locate(pid)?;
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _apartment = Apartment;
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        // Reuse locate's admission budget. Measured native action startup is
        // 0.76-1.30 s, including public launch and owned shutdown.
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let root = automation.ElementFromHandle(found.frame)?;
            let condition =
                automation.CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(name))?;
            match root.FindFirst(TreeScope_Descendants, &condition) {
                Ok(button) => {
                    if button.CurrentIsEnabled()?.as_bool() {
                        return button
                            .GetCurrentPatternAs::<
                                windows::Win32::UI::Accessibility::IUIAutomationInvokePattern,
                            >(windows::Win32::UI::Accessibility::UIA_InvokePatternId)?
                            .Invoke()
                            .map_err(|error| {
                                windows::core::Error::new(
                                    error.code(),
                                    format!("native button {name:?} Invoke failed: {error}"),
                                )
                            });
                    }
                }
                Err(error) if error.code().is_ok() => {}
                Err(error) => return Err(error),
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
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _apartment = Apartment;
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let input =
            windows::Win32::UI::WindowsAndMessaging::GetDlgItem(Some(found.frame), control)?;
        if class_of(input) != "Edit" {
            return Err(windows::core::Error::new(
                HRESULT(0x80004005u32 as i32),
                "owned native action input is not an EDIT control",
            ));
        }
        let element = automation.ElementFromHandle(input)?;
        let deadline = Instant::now() + Duration::from_secs(10);
        while !windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(input).as_bool()
            || !element.CurrentIsEnabled()?.as_bool()
        {
            if Instant::now() >= deadline {
                return Err(windows::core::Error::new(
                    HRESULT(0x80004005u32 as i32),
                    "owned native action input did not become visible and enabled",
                ));
            }
            std::thread::yield_now();
        }
        let value = element
            .GetCurrentPatternAs::<windows::Win32::UI::Accessibility::IUIAutomationValuePattern>(
                windows::Win32::UI::Accessibility::UIA_ValuePatternId,
            )?;
        value
            .SetValue(&windows::core::BSTR::from(text))
            .map_err(|error| {
                windows::core::Error::new(
                    error.code(),
                    format!("native EDIT {control} SetValue({text:?}) failed: {error}"),
                )
            })?;
        if value.CurrentValue()? != text {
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
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _apartment = Apartment;
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let input =
            windows::Win32::UI::WindowsAndMessaging::GetDlgItem(Some(found.frame), control)?;
        let value = automation
            .ElementFromHandle(input)?
            .GetCurrentPatternAs::<windows::Win32::UI::Accessibility::IUIAutomationValuePattern>(
            windows::Win32::UI::Accessibility::UIA_ValuePatternId,
        )?;
        Ok((
            value.CurrentValue()?.to_string(),
            value.CurrentIsReadOnly()?.as_bool(),
        ))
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
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _apartment = Apartment;
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let status = windows::Win32::UI::WindowsAndMessaging::GetDlgItem(Some(found.frame), 14)?;
        automation
            .ElementFromHandle(status)?
            .CurrentName()
            .map(|value| value.to_string())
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

/// Select `file_name` in the owned live tree, then read the pane document through UIA.
pub fn select_file_and_document_text(pid: u32, file_name: &str) -> Result<String> {
    let found = locate(pid)?;
    select_named_file(found.tree, file_name)?;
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

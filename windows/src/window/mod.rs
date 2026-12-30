use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::ops::Range;
use std::os::windows::io::AsRawHandle;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use soda_ui_contract::{
    NativeActionContext, NativeActionResult, NativeFileAction, RowKind, TextFile, TextSnapshot,
    Utf16Offset, Utf8Offset, ViewerAdopt,
};
#[cfg(test)]
use windows::core::BSTR;
use windows::core::{w, Interface, PCWSTR};
#[cfg(test)]
use windows::Win32::Foundation::FreeLibrary;
use windows::Win32::Foundation::{
    CloseHandle, DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE, HGLOBAL, HINSTANCE, HWND, LPARAM,
    LRESULT, RECT, WAIT_FAILED, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::ID2D1RenderTarget;
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_HIT_TEST_METRICS, DWRITE_LINE_METRICS, DWRITE_TEXT_METRICS,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, InvalidateRect, RedrawWindow, UpdateWindow, PAINTSTRUCT, RDW_ALLCHILDREN,
    RDW_INVALIDATE, RDW_UPDATENOW,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
#[cfg(not(test))]
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetOpenClipboardWindow, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
#[cfg(test)]
use windows::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
#[cfg(not(test))]
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::SystemServices::MK_LBUTTON;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentThreadId, SetEvent, WaitForMultipleObjects, INFINITE,
};
#[cfg(test)]
use windows::Win32::UI::Controls::RichEdit::{
    tomWord, IRichEditOle, ITextDocument, EM_GETOLEINTERFACE, MSFTEDIT_CLASS,
};
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, SetScrollInfo, HTREEITEM, ICC_BAR_CLASSES, ICC_TREEVIEW_CLASSES,
    INITCOMMONCONTROLSEX, NMHDR, NMTREEVIEWW, TOOLBARCLASSNAMEW, TVIF_PARAM, TVIF_TEXT,
    TVINSERTSTRUCTW, TVINSERTSTRUCTW_0, TVITEMW, TVM_DELETEITEM, TVM_INSERTITEMW, TVN_SELCHANGEDW,
    WC_TREEVIEWW,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VIRTUAL_KEY, VK_CONTROL, VK_DOWN,
    VK_END, VK_HOME, VK_NEXT, VK_PRIOR, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Vector2;

use crate::diff_layout::{self, ChangeBand, Overview, SyntaxKind, VisualRow};
use crate::window_placement::{
    capture_window_placement, default_reset_placement, nearest_work_area, primary_work_area,
    resolve_saved_placement, WindowPlacement, WindowPlacementPersistence, WindowPlacementSaver,
    DEFAULT_FRAME_HEIGHT, DEFAULT_FRAME_WIDTH,
};

mod layout_and_scroll;
mod navigation_and_find;
mod pointer_and_win32;
mod review_and_actions;
mod row_paint;
mod runtime;
mod shell;
mod tree_and_sources;
mod viewport_paint;
mod wndproc;

use pointer_and_win32::*;
#[cfg(test)]
use runtime::run_configured;
pub use runtime::{
    run, run_captured, run_captured_with_placement, run_live_sources, run_live_sources_supervised,
    run_live_sources_with_options, run_live_sources_with_repository, run_with_placement,
    LiveWindowOptions,
};
#[cfg(test)]
use tree_and_sources::{format_source_entry_label, source_combo_entries};
use wndproc::*;

const SPLIT_COMMAND: usize = 1;
const PREVIOUS_FILE_COMMAND: usize = 2;
const NEXT_FILE_COMMAND: usize = 3;
const COPY_COMMAND: usize = 4;
const SELECT_ALL_COMMAND: usize = 5;
const PREVIOUS_CHANGE_COMMAND: usize = 7;
const NEXT_CHANGE_COMMAND: usize = 8;
const ASSIGN_FILE_COMMAND: usize = 9;
const REVERT_FILE_COMMAND: usize = 13;
const ACTION_STATUS_CONTROL: usize = 14;
// winuser.h: SS_OWNERDRAW | SS_NOPREFIX | SS_NOTIFY. SS_NOTIFY lets the
// status tooltip receive mouse events. These styles are not in the bindings.
const STATUS_STYLE: WINDOW_STYLE = WINDOW_STYLE(0x000d | 0x0080 | 0x0100);
const ASSIGN_LINE_COMMAND: usize = 15;
pub(crate) use crate::dialogs::{
    ACTION_INPUT_CONTROL, ACTION_LINE_CONTROL, APPLY_ACTION_COMMAND, CANCEL_ACTION_COMMAND,
    CLOSE_REVIEW_COMMAND, REVIEW_TEXT_CONTROL,
};
const REVERT_CL_COMMAND: usize = 17;
const SUBMIT_CL_COMMAND: usize = 18;
const RESOLVE_FILE_COMMAND: usize = 19;
const RESOLVE_CHUNK_COMMAND: usize = 20;
const MERGE_REFERENCE_CONTROL: usize = 21;
const MERGE_CHUNK_CONTROL: usize = 22;
const MERGE_PREVIEW_CONTROL: usize = 23;
const HISTORY_SOURCE_CONTROL: usize = 24;
const STAGE_OURS_COMMAND: usize = 25;
const STAGE_THEIRS_COMMAND: usize = 26;
const STAGE_BASE_COMMAND: usize = 27;
const STAGE_BOTH_OURS_FIRST_COMMAND: usize = 28;
const STAGE_BOTH_THEIRS_FIRST_COMMAND: usize = 29;
const UNDO_STAGED_COMMAND: usize = 30;
const DISCARD_STAGED_COMMAND: usize = 31;
const EDIT_RESULT_COMMAND: usize = 32;
const CONTINUE_MERGE_COMMAND: usize = 33;
const ABORT_MERGE_COMMAND: usize = 34;
const BLAME_OLD_COMMAND: usize = 41;
const BLAME_NEW_COMMAND: usize = 42;
const POST_NOTE_COMMAND: usize = 43;
const REPLY_NOTE_COMMAND: usize = 44;
const REVIEW_THREAD_CONTROL: usize = 46;
const REVIEW_INPUT_CONTROL: usize = 47;
const COPY_ALL_NOTES_COMMAND: usize = 49;
const MERGE_PANE_OURS_CONTROL: usize = 50;
const MERGE_PANE_BASE_CONTROL: usize = 51;
const MERGE_PANE_THEIRS_CONTROL: usize = 52;
const RESOLVE_THREAD_COMMAND: usize = 53;
const ABANDON_THREAD_COMMAND: usize = 54;
const RELEASE_THREAD_COMMAND: usize = 55;
const REVIEW_SIDE_CONTROL: usize = 56;
const REVIEW_RANGE_CONTROL: usize = 57;
const ADD_COMMENT_COMMAND: usize = 58;
const REVERT_CHUNK_COMMAND: usize = 59;
const TREE_COPY_PATH_COMMAND: usize = 60;
const INLINE_EDIT_CONTROL: usize = 61;
const INLINE_EDIT_SUBMIT_MSG: u32 = WM_USER + 22;
const INLINE_EDIT_CANCEL_MSG: u32 = WM_USER + 23;

static WORKER_EXITED: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);
static MODAL_ENTERED: Mutex<Option<mpsc::Sender<()>>> = Mutex::new(None);
#[cfg(not(test))]
static CLIPBOARD_ACCESS: Mutex<()> = Mutex::new(());
#[cfg(test)]
static TEST_CLIPBOARD_TEXT: Mutex<String> = Mutex::new(String::new());

pub fn capture_owned_modal_entered() -> Receiver<()> {
    let (tx, rx) = mpsc::channel();
    *MODAL_ENTERED.lock().expect("owned modal entered hook") = Some(tx);
    rx
}

fn signal_owned_modal_entered() {
    if let Ok(guard) = MODAL_ENTERED.lock() {
        if let Some(tx) = guard.as_ref() {
            let _ = tx.send(());
        }
    }
}

fn worker_has_exited() -> bool {
    WORKER_EXITED
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().map(|flag| flag.load(Ordering::SeqCst)))
        .unwrap_or(false)
}

struct WorkerExitGuard {
    stop: HANDLE,
    duplicated: HANDLE,
    join: Option<JoinHandle<()>>,
}

impl Drop for WorkerExitGuard {
    fn drop(&mut self) {
        // SAFETY: stop remains a valid event until CloseHandle below.
        unsafe {
            let _ = SetEvent(self.stop);
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        unsafe {
            let _ = CloseHandle(self.stop);
            let _ = CloseHandle(self.duplicated);
        }
        if let Ok(mut guard) = WORKER_EXITED.lock() {
            *guard = None;
        }
    }
}

fn duplicate_thread_handle(source: HANDLE) -> Result<HANDLE, String> {
    let mut duplicated = HANDLE::default();
    // SAFETY: Current process handles are live; the duplicate is owned by the caller.
    unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            source,
            GetCurrentProcess(),
            &mut duplicated,
            0,
            false,
            DUPLICATE_SAME_ACCESS,
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(duplicated)
}

fn start_worker_exit_guard(
    worker: HANDLE,
    ui_thread: u32,
    frame: HWND,
) -> Result<WorkerExitGuard, String> {
    let duplicated = duplicate_thread_handle(worker)?;
    // SAFETY: Unnamed manual-reset event is owned by this guard.
    let stop = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
        .map_err(|error| error.to_string())?;
    let flag = Arc::new(AtomicBool::new(false));
    *WORKER_EXITED.lock().map_err(|error| error.to_string())? = Some(flag.clone());
    let duplicated_bits = duplicated.0 as isize;
    let stop_bits = stop.0 as isize;
    let frame_bits = frame.0 as isize;
    let join = std::thread::Builder::new()
        .name("soda-native-worker-exit-guard".to_owned())
        .spawn(move || {
            let duplicated = HANDLE(duplicated_bits as *mut c_void);
            let stop = HANDLE(stop_bits as *mut c_void);
            let frame = HWND(frame_bits as *mut c_void);
            let handles = [duplicated, stop];
            // SAFETY: Numeric HANDLE copies are the same kernel objects. They stay open until Drop joins.
            let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
            if wait == WAIT_OBJECT_0 {
                flag.store(true, Ordering::SeqCst);
                unsafe {
                    dismiss_owned_modals_and_close(ui_thread, frame);
                }
            }
        })
        .map_err(|error| {
            unsafe {
                let _ = CloseHandle(stop);
                let _ = CloseHandle(duplicated);
            }
            error.to_string()
        })?;
    Ok(WorkerExitGuard {
        stop,
        duplicated,
        join: Some(join),
    })
}

unsafe fn dismiss_owned_modals_and_close(ui_thread: u32, frame: HWND) {
    // SAFETY: Observer posts only. STA still owns HWND lifetime and destruction.
    let _ = EndMenu();
    let _ = PostMessageW(Some(frame), WM_CANCELMODE, WPARAM(0), LPARAM(0));
    let _ = EnumThreadWindows(
        ui_thread,
        Some(close_owned_thread_window),
        LPARAM(frame.0 as isize),
    );
    let _ = PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0));
}

unsafe extern "system" fn close_owned_thread_window(
    hwnd: HWND,
    _lparam: LPARAM,
) -> windows::core::BOOL {
    let mut class = [0u16; 64];
    let count = GetClassNameW(hwnd, &mut class);
    if count > 0 {
        let class = String::from_utf16_lossy(&class[..count as usize]);
        if class == "#32770" {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    let _ = PostMessageW(Some(hwnd), WM_CANCELMODE, WPARAM(0), LPARAM(0));
    windows::core::BOOL(1)
}

pub fn request_owned_context_menu() -> Result<(), String> {
    unsafe {
        let frame = FindWindowW(w!("SodaNativeReview"), w!("sd vdiff"))
            .map_err(|error| error.to_string())?;
        let pane = FindWindowExW(Some(frame), None, w!("SodaNativeDiffPane"), PCWSTR::null())
            .map_err(|error| error.to_string())?;
        PostMessageW(Some(pane), WM_CONTEXTMENU, WPARAM(0), LPARAM(-1))
            .map_err(|error| error.to_string())?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CommandAvailability {
    previous_file: bool,
    next_file: bool,
    copy: bool,
    select_all: bool,
    split: bool,
}

fn command_availability(
    file_count: usize,
    selected: usize,
    has_source: bool,
    has_selection: bool,
) -> CommandAvailability {
    CommandAvailability {
        previous_file: selected > 0,
        next_file: file_count > 0 && selected + 1 < file_count,
        copy: has_source && has_selection,
        select_all: has_source,
        split: true,
    }
}
const RANGE_SCROLL_MESSAGE: u32 = WM_APP;
const LIVE_ADOPT_MESSAGE: u32 = WM_APP + 2;
const REFRESH_SPINNER_TIMER_ID: usize = 0x5d_f1;
const REFRESH_SPINNER_TIMER_MS: u32 = 80;

#[derive(Clone)]
struct PendingNavigationApply {
    generation: u64,
    command_id: String,
    line: Option<u64>,
    row: Option<usize>,
    source_identity: Option<SourceIdentity>,
    file_identity: Option<(String, String)>,
    binding_revision: Option<u64>,
    inventory_revision: Option<u64>,
}

pub use crate::reviewed::SourceIdentity;

#[derive(Debug)]
pub enum SourceLiveCommand {
    RefreshHistory,
    Refresh,
    AgentRequest {
        request: soda_ui_contract::NativeAgentRequest,
        reply: mpsc::Sender<Result<String, String>>,
    },
    ReviewContext {
        owner: NativeActionOwner,
        action: soda_ui_contract::NativeContextAction,
        reply: mpsc::Sender<NativeContextReply>,
    },
    FileAction {
        owner: NativeActionOwner,
        context: Option<Box<NativeActionContext>>,
        action: NativeFileAction,
        reply: mpsc::Sender<NativeActionReply>,
    },
    Select {
        index: usize,
        generation: u64,
        source_identity: SourceIdentity,
        file_identity: Option<(String, String)>,
        binding_revision: u64,
        inventory_revision: u64,
    },
    AcknowledgeNavigation {
        command_id: String,
        applied: bool,
        error: Option<String>,
        source_identity: SourceIdentity,
        file_identity: Option<(String, String)>,
        binding_revision: u64,
        inventory_revision: u64,
    },
    RequestSidequest {
        name: String,
        source_identity: SourceIdentity,
        binding_revision: u64,
        inventory_revision: u64,
        generation: u64,
    },
    RequestHistory {
        oid: String,
        source_identity: SourceIdentity,
        binding_revision: u64,
        inventory_revision: u64,
        generation: u64,
    },
    RestoreWorkingSet {
        source_identity: SourceIdentity,
        binding_revision: u64,
        inventory_revision: u64,
        generation: u64,
    },
    Shutdown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeActionOwner {
    pub source_identity: SourceIdentity,
    pub generation: u64,
    pub binding_revision: u64,
    pub inventory_revision: u64,
    pub file: String,
    pub changelist: String,
    pub old_content: String,
    pub new_content: String,
}

#[derive(Debug)]
pub struct NativeActionReply {
    pub owner: NativeActionOwner,
    pub result: NativeActionResult,
    pub inspection: bool,
}

#[derive(Debug)]
pub struct NativeContextReply {
    pub owner: NativeActionOwner,
    pub result: Result<soda_ui_contract::NativeContextView, String>,
    pub mutation: bool,
    pub applied: bool,
    pub composer: bool,
}

impl NativeActionOwner {
    fn same_target(&self, other: &Self) -> bool {
        self.source_identity == other.source_identity
            && self.binding_revision == other.binding_revision
            && self.file == other.file
            && self.changelist == other.changelist
            && self.old_content == other.old_content
            && self.new_content == other.new_content
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum NativeActionPrompt {
    Assign,
    AssignLine,
    Revert,
    RevertChangelist,
    SubmitChangelist,
    ResolveFile,
    ResolveChunk,
}

impl NativeActionPrompt {
    fn is_merge(self) -> bool {
        matches!(self, Self::ResolveFile | Self::ResolveChunk)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceViewerAdopt {
    pub actions_enabled: bool,
    pub navigation_row: Option<usize>,
    pub merge_files: Vec<soda_ui_contract::NativeMergeAvailability>,
    pub merge_transaction: Option<soda_ui_contract::NativeMergeTransaction>,
    pub inline_notes: soda_ui_contract::NativeInlineNotesSnapshot,
    pub adopt: ViewerAdopt,
    pub sources: Vec<soda_ui_contract::NativeSourceEntry>,
    pub source_identity: SourceIdentity,
    pub bound_oid: Option<String>,
    pub pending_oid: Option<String>,
    pub binding_revision: u64,
    pub inventory_revision: u64,
}

pub struct SourceRuntime {
    pub generation: u64,
    pub commands: std::sync::mpsc::Sender<SourceLiveCommand>,
    pub pending: std::sync::Arc<std::sync::Mutex<VecDeque<SourceViewerAdopt>>>,
    pub active_file_identity: Option<(String, String)>,
    pub file_identities: Vec<(String, String)>,
    pub sources: Vec<soda_ui_contract::NativeSourceEntry>,
    pub source_identity: SourceIdentity,
    pub bound_oid: Option<String>,
    pub binding_revision: u64,
    pub inventory_revision: u64,
}

impl SourceRuntime {
    fn send_source(&self, command: SourceLiveCommand) -> Result<(), String> {
        self.commands
            .send(command)
            .map_err(|error| error.to_string())
    }

    fn drain_adopts(&self) -> Result<Vec<SourceViewerAdopt>, String> {
        Ok(self
            .pending
            .lock()
            .map_err(|error| error.to_string())?
            .drain(..)
            .collect())
    }
}

pub fn current_ui_thread() -> u32 {
    unsafe { GetCurrentThreadId() }
}

pub fn ensure_ui_message_queue() {
    let mut message = MSG::default();
    unsafe {
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
    }
}

pub fn wake_ui_thread(thread_id: u32) -> Result<(), String> {
    unsafe {
        PostThreadMessageW(thread_id, LIVE_ADOPT_MESSAGE, WPARAM(0), LPARAM(0))
            .map_err(|error| error.to_string())
    }
}

#[derive(Clone, Copy)]
struct Selection {
    start: usize,
    end: usize,
    side: bool,
    whole_source: bool,
}

// COM layouts are owned and used only by State's STA. The synchronized viewport
// contains scalar body bounds, never a layout interface.
#[derive(Clone)]
struct LayoutRun {
    layout: IDWriteTextLayout,
    text: Rc<TextSnapshot>,
    start: usize,
    body: usize,
    side: bool,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    terminator: String,
    selectable: bool,
    changed_words: Vec<Range<usize>>,
}

impl LayoutRun {
    fn body_bounds(&self) -> BodyBounds {
        BodyBounds {
            start: self.start + self.body,
            end: self.start + self.text.text().len(),
        }
    }

    fn rectangles(
        &self,
        start: usize,
        end: usize,
    ) -> windows::core::Result<Vec<DWRITE_HIT_TEST_METRICS>> {
        let bounds = self.body_bounds();
        let start = start.max(bounds.start);
        let end = end.min(bounds.end);
        if start >= end {
            return Ok(Vec::new());
        }
        let body = TextSnapshot::new(self.text.text()[self.body..].to_owned());
        let first = body
            .to_utf16(Utf8Offset(start - self.start - self.body))
            .map_err(|e| invalid_text(e.to_string()))?
            .0;
        let last = body
            .to_utf16(Utf8Offset(end - self.start - self.body))
            .map_err(|e| invalid_text(e.to_string()))?
            .0;
        let first = u32::try_from(first).map_err(|e| invalid_text(e.to_string()))?;
        let length =
            u32::try_from(last - first as usize).map_err(|e| invalid_text(e.to_string()))?;
        // First call obtains the exact native buffer requirement; insufficient
        // buffer is expected only for that sizing call, not hidden on the fill call.
        // SAFETY: The retained layout and length-checked offsets belong to this STA.
        unsafe {
            let mut count = 0;
            let measured = self
                .layout
                .HitTestTextRange(first, length, self.x, self.y, None, &mut count);
            if let Err(error) = measured {
                if error.code() != windows::core::HRESULT(0x8007007au32 as i32) {
                    return Err(error);
                }
            }
            let mut metrics = vec![DWRITE_HIT_TEST_METRICS::default(); count as usize];
            self.layout.HitTestTextRange(
                first,
                length,
                self.x,
                self.y,
                Some(&mut metrics),
                &mut count,
            )?;
            metrics.truncate(count as usize);
            Ok(metrics)
        }
    }
}

#[derive(Clone, Copy)]
struct BodyBounds {
    start: usize,
    end: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct DocumentOwner {
    source: SourceIdentity,
    binding: u64,
    inventory: u64,
}

impl DocumentOwner {
    fn same_binding(&self, other: &Self) -> bool {
        self.source == other.source && self.binding == other.binding
    }
}

#[cfg(any(test, feature = "test-probe"))]
#[repr(C)]
struct NativeCopyData {
    dw_data: usize,
    cb_data: u32,
    lp_data: *mut c_void,
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: Created after successful STA initialization and dropped on that thread after COM objects.
        unsafe { CoUninitialize() };
    }
}

struct Frame(HWND, Rc<RefCell<Option<String>>>);
impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: This owner destroys only its own frame, if WM_CLOSE has not already destroyed it.
        unsafe {
            if IsWindow(Some(self.0)).as_bool() {
                if let Err(error) = DestroyWindow(self.0) {
                    *self.1.borrow_mut() = Some(format!("native frame cleanup failed: {error}"));
                }
            }
        }
    }
}

struct ControlTooltips {
    window: Frame,
    text: RefCell<Vec<u16>>,
}

struct ControlFont(
    windows::Win32::Graphics::Gdi::HFONT,
    Rc<RefCell<Option<String>>>,
);
impl Drop for ControlFont {
    fn drop(&mut self) {
        // SAFETY: The controls have stopped using this exclusively owned font.
        let result = unsafe { windows::Win32::Graphics::Gdi::DeleteObject(self.0.into()).ok() };
        if let Err(error) = result {
            *self.1.borrow_mut() = Some(format!("native control font cleanup failed: {error}"));
        }
    }
}

struct Classes(HINSTANCE, Vec<PCWSTR>, Rc<RefCell<Option<String>>>);

struct ApplicationIcon(HICON, Rc<RefCell<Option<String>>>);
impl Drop for ApplicationIcon {
    fn drop(&mut self) {
        // SAFETY: The registered classes and their windows have been destroyed.
        if let Err(error) = unsafe { DestroyIcon(self.0) } {
            *self.1.borrow_mut() = Some(format!("native application icon cleanup failed: {error}"));
        }
    }
}
impl Drop for Classes {
    fn drop(&mut self) {
        // SAFETY: Class names are static. This guard drops after all windows of these classes.
        unsafe {
            for name in self.1.iter().rev() {
                if let Err(error) = UnregisterClassW(*name, Some(self.0)) {
                    *self.2.borrow_mut() = Some(format!("native class cleanup failed: {error}"));
                }
            }
        }
    }
}

struct Menu(Option<HMENU>, Rc<RefCell<Option<String>>>);
impl Drop for Menu {
    fn drop(&mut self) {
        // SAFETY: A detached menu is owned here until SetMenu transfers ownership to the frame.
        unsafe {
            if let Some(menu) = self.0.take() {
                if let Err(error) = DestroyMenu(menu) {
                    *self.1.borrow_mut() = Some(format!("native menu cleanup failed: {error}"));
                }
            }
        }
    }
}

type RendererDiagnostic = dyn Fn(&str) -> Result<(), String>;

struct LiveObserve<'a> {
    stage: &'a str,
    hwnd: HWND,
    command_id: Option<&'a str>,
    generation: u64,
    presentation: u64,
    document_chars: usize,
    split: bool,
    scroll_y: i32,
    range: Option<(usize, usize)>,
    dest_start: Option<usize>,
    detail: Option<&'a str>,
}

fn emit_live_observe(
    diagnostic: &Rc<RendererDiagnostic>,
    observe: LiveObserve<'_>,
) -> windows::core::Result<()> {
    let range = observe.range.map_or_else(
        || "none".to_owned(),
        |(start, end)| format!("{start}-{end}"),
    );
    let dest = observe
        .dest_start
        .map_or_else(|| "none".to_owned(), |start| start.to_string());
    let cmd = observe.command_id.unwrap_or("");
    let view = if observe.split { "split" } else { "unified" };
    let detail = observe.detail.unwrap_or("");
    diagnostic.as_ref()(&format!(
        "native live-observe: stage={} pid={} hwnd={} cmd={cmd} generation={} presentation={} documentChars={} view={view} scroll_y={} range={range} destStart={dest}{detail}",
        observe.stage,
        std::process::id(),
        observe.hwnd.0 as usize,
        observe.generation,
        observe.presentation,
        observe.document_chars,
        observe.scroll_y,
    ))
    .map_err(|message| {
        windows::core::Error::new(
            windows::Win32::Foundation::E_FAIL,
            format!("native live-observe diagnostic failed: {message}"),
        )
    })
}

fn live_identity_label(identity: Option<&(String, String)>) -> String {
    match identity {
        Some((path, cl)) => format!("({path},{cl})"),
        None => "none".to_owned(),
    }
}

fn live_identity_at(identities: &[(String, String)], index: usize) -> String {
    match identities.get(index) {
        Some((path, cl)) => format!("({path},{cl})"),
        None => "missing".to_owned(),
    }
}

fn live_identity_list(identities: &[(String, String)]) -> String {
    if identities.is_empty() {
        return "empty".to_owned();
    }
    identities
        .iter()
        .map(|(path, cl)| format!("({path},{cl})"))
        .collect::<Vec<_>>()
        .join(";")
}

fn live_notice_kind(notice: Option<&str>) -> &'static str {
    match notice {
        Some(text) if text.starts_with("Loading —") => "loading",
        Some(text) if text.starts_with("Source error") => "error",
        Some(_) => "notice",
        None => "none",
    }
}

fn shell_status_message(text: &str) -> &str {
    // Older captured notices can still carry a patch after their reason.
    // Keep that storage payload out of both status and its details dialog.
    text.find("Captured patch only — ")
        .and_then(|start| text[start..].find("\n\n").map(|end| &text[..start + end]))
        .unwrap_or(text)
}

#[derive(PartialEq)]
struct StatusFootprintKey {
    width: i32,
    dpi: (u32, u32),
    font: isize,
}

struct StatusFootprint {
    key: StatusFootprintKey,
    height: i32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CachedFileEdgeEntry {
    rows_ptr: usize,
    rows_len: usize,
    has_notice: bool,
    first: Option<usize>,
    last: Option<usize>,
}

#[derive(Default)]
struct CachedTreeChangeEdges {
    revision: u64,
    files_ptr: usize,
    entries: Vec<CachedFileEdgeEntry>,
    #[cfg(test)]
    recomputations: usize,
}

struct State {
    frame: HWND,
    repository: Option<std::path::PathBuf>,
    files: RefCell<Vec<TextFile>>,
    files_revision: Cell<u64>,
    selected: Cell<usize>,
    selected_change: Cell<Option<usize>>,
    split: Cell<bool>,
    tree: HWND,
    tree_items: RefCell<Vec<HTREEITEM>>,
    tree_rows: RefCell<Vec<shell::TreeRow>>,
    file_navigation: RefCell<Vec<FileNavigation>>,
    tree_change_edges: RefCell<CachedTreeChangeEdges>,
    toolbar: HWND,
    control_tooltips: RefCell<Option<ControlTooltips>>,
    pane_tooltip_text: RefCell<Option<String>>,
    chrome: shell::Chrome,
    all_lines: Cell<bool>,
    ignore_whitespace: Cell<bool>,
    show_whitespace: Cell<bool>,
    find: RefCell<crate::find_in_file::FindState>,
    suppress_find_input_change: Cell<bool>,
    reviewed: RefCell<crate::reviewed::ReviewedTracker>,
    original_rows: RefCell<Vec<Vec<soda_ui_contract::DisplayRow>>>,
    pending_focus: RefCell<Option<(String, String)>>,
    status_footprint: RefCell<Option<StatusFootprint>>,
    theme: Cell<shell::Theme>,
    control_font: RefCell<Option<ControlFont>>,
    pane: HWND,
    write: IDWriteFactory,
    format: IDWriteTextFormat,
    draw: ID2D1Factory,
    target: RefCell<Option<ID2D1HwndRenderTarget>>,
    #[cfg(test)]
    test_render_target: RefCell<Option<ID2D1RenderTarget>>,
    reported_live_presentation: Cell<Option<(u64, u64)>>,
    recreating: Cell<bool>,
    diagnostic: Rc<RendererDiagnostic>,
    #[cfg(test)]
    resize_fault: Cell<Option<windows::core::HRESULT>>,
    #[cfg(test)]
    end_draw_fault: Cell<Option<windows::core::HRESULT>>,
    error: RefCell<Option<String>>,
    presentation: Cell<u64>,
    layouts: RefCell<Rc<Vec<LayoutRun>>>,
    measured_paint: RefCell<Option<Rc<MeasuredPaint>>>,
    render_work: Cell<RenderWork>,
    folds: RefCell<FoldState>,
    fold_bounds: RefCell<Vec<FoldBounds>>,
    focused_fold: Cell<Option<usize>>,
    overview: RefCell<Overview>,
    anchor: Cell<Option<(usize, bool)>>,
    active_side: Cell<bool>,
    sidebar_dips: Cell<Option<f32>>,
    autofit_sidebar_dips: Cell<Option<f32>>,
    last_change_position: RefCell<String>,
    dragging_sidebar: Cell<Option<i32>>,
    visible: Arc<Mutex<VisibleSnapshot>>,
    scroll_y: Cell<i32>,
    content_height: Cell<i32>,
    page_height: Cell<i32>,
    line_height: Cell<i32>,
    wheel_delta: Cell<i32>,
    dpi_x: Cell<u32>,
    dpi_y: Cell<u32>,
    live: Option<SourceRuntime>,
    source_combo: HWND,
    source_bindings: RefCell<Vec<SourceIdentity>>,
    source_entries: RefCell<Vec<soda_ui_contract::NativeSourceEntry>>,
    source_labels: RefCell<Vec<String>>,
    source_selected_index: Cell<usize>,
    source_picker_popup: RefCell<Option<crate::picker::SourcePickerPopup>>,
    action_popup: RefCell<Option<crate::dialogs::ActionDialogPopup>>,
    blame_popup: RefCell<Option<crate::dialogs::BlameDialogPopup>>,
    context_menu_row: Cell<Option<(usize, soda_ui_contract::NativeNoteSide, u64)>>,
    live_source_identity: RefCell<SourceIdentity>,
    live_binding_revision: Cell<u64>,
    live_inventory_revision: Cell<u64>,
    live_generation: Cell<u64>,
    live_active: RefCell<Option<(String, String)>>,
    live_identities: RefCell<Vec<(String, String)>>,
    live_loading: Cell<bool>,
    refresh_loading: Cell<bool>,
    refresh_spinner_phase: Cell<u8>,
    live_confirmed: RefCell<Option<(String, String)>>,
    applying_adopt: Cell<bool>,
    pending_navigation: RefCell<Option<PendingNavigationApply>>,
    pending_first_change: Cell<bool>,
    pending_change_edge: RefCell<Option<PendingChangeEdge>>,
    frame_title: String,
    action_reply: mpsc::Sender<NativeActionReply>,
    action_results: RefCell<Receiver<NativeActionReply>>,
    action_context: RefCell<Option<(NativeActionOwner, NativeActionContext)>>,
    action_open_owner: RefCell<Option<NativeActionOwner>>,
    action_in_flight: Cell<bool>,
    action_prompt: Cell<NativeActionPrompt>,
    action_draft: RefCell<Option<(NativeActionOwner, NativeActionContext)>>,
    action_input: HWND,
    action_line: HWND,
    action_label: HWND,
    action_status_message: RefCell<Option<String>>,
    live_source_error: RefCell<Option<String>>,
    action_apply: HWND,
    action_cancel: HWND,
    live_merge_files: RefCell<Option<Vec<soda_ui_contract::NativeMergeAvailability>>>,
    live_merge_transaction: RefCell<Option<soda_ui_contract::NativeMergeTransaction>>,
    live_actions_enabled: Cell<bool>,
    merge_reference: HWND,
    merge_chunk: HWND,
    merge_stage_buttons: [HWND; 8],
    merge_panes: [HWND; 3],
    merge_preview: HWND,
    suppress_merge_preview_change: Cell<bool>,
    conflict_draft: RefCell<Option<crate::conflict_draft::ConflictDraft>>,
    review: ReviewPanel,
    last_normal_rect: Cell<Option<RECT>>,
    focus_before_deactivation: Cell<HWND>,
    placement_saver: Option<WindowPlacementSaver>,
}

#[derive(Default)]
struct FoldState {
    owner: Option<FoldOwner>,
    expanded: Vec<std::ops::Range<usize>>,
}

struct FoldOwner {
    source: SourceIdentity,
    identity: Option<(String, String)>,
    selected: usize,
    file: TextFile,
}

struct FileNavigation {
    file: usize,
    first: Option<usize>,
    last: Option<usize>,
}

struct PendingChangeEdge {
    owner: DocumentOwner,
    identity: (String, String),
    forward: bool,
}

type ChangeTargets = (Option<(usize, usize)>, Option<(usize, usize)>);

#[derive(Clone)]
struct FoldBounds {
    file: usize,
    range: std::ops::Range<usize>,
    top: f32,
    bottom: f32,
}

#[derive(Clone, PartialEq)]
struct PaintKey {
    presentation: u64,
    owner: DocumentOwner,
    generation: u64,
    selected: usize,
    split: bool,
    all_lines: bool,
    show_whitespace: bool,
    width: u32,
    height: u32,
    dpi: (u32, u32),
    theme: shell::Theme,
    inline_revision: u64,
}

#[derive(Clone, Debug, PartialEq)]
enum InlineComposerMode {
    NewRange(soda_ui_contract::NativeNoteRange),
    Reply {
        thread_id: String,
        side: soda_ui_contract::NativeNoteSide,
        anchor_line: Option<u64>,
    },
}

#[derive(Clone, Debug, PartialEq)]
struct InlineComposerState {
    mode: InlineComposerMode,
    header: String,
}

#[derive(Clone, Debug)]
enum InlineHitAction {
    Reply {
        thread_id: String,
        side: soda_ui_contract::NativeNoteSide,
        anchor_line: Option<u64>,
    },
    Resolve(String),
    Abandon(String),
    SubmitComposer,
    CancelComposer,
}

#[derive(Clone, Debug)]
struct InlineHitTarget {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    action: InlineHitAction,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct HoveredGutterLine {
    row_index: usize,
    side: soda_ui_contract::NativeNoteSide,
    line: u64,
    btn_left: f32,
    btn_top: f32,
    btn_right: f32,
    btn_bottom: f32,
}

#[derive(Clone)]
struct InlineCardButton {
    label: IDWriteTextLayout,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    primary: bool,
    danger: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct RenderWork {
    status_layouts: usize,
    layouts: usize,
    tokenizations: usize,
    token_bytes: usize,
    source_projections: usize,
    documents: usize,
    painted_rows: usize,
    navigation_scans: usize,
    line_queries: usize,
}

#[derive(Clone)]
enum RowPaintKind {
    Fold(usize),
    Source {
        kind: RowKind,
        column_x: f32,
        column_width: f32,
        gutters: Vec<(IDWriteTextLayout, f32, windows::Win32::Foundation::COLORREF)>,
        whitespace: Vec<(IDWriteTextLayout, Vector2)>,
        row_index: usize,
        side: soda_ui_contract::NativeNoteSide,
        line_number: u64,
    },
    InlineThread {
        card_left: f32,
        card_right: f32,
        header: IDWriteTextLayout,
        body: IDWriteTextLayout,
        body_top: f32,
        buttons: Vec<InlineCardButton>,
    },
    InlineComposer {
        card_left: f32,
        card_right: f32,
        header: IDWriteTextLayout,
        edit_rect: (f32, f32, f32, f32),
        buttons: Vec<InlineCardButton>,
    },
}

#[derive(Clone)]
struct RowPaint {
    run: usize,
    top: f32,
    bottom: f32,
    kind: RowPaintKind,
}

#[derive(Clone)]
struct MeasuredPaint {
    key: PaintKey,
    rows: Vec<RowPaint>,
    line_text_height: f32,
    overview: windows::Win32::Graphics::Direct2D::ID2D1Bitmap,
    navigation: ChangeNavigation,
    // The same canonical layouts as State.layouts, not a second native layout cache.
    layouts: Rc<Vec<LayoutRun>>,
    file: Rc<TextFile>,
}

const GUTTER_PLUS_SIZE: f32 = 14.0;
const GUTTER_PLUS_LEFT: f32 = 3.0;
// Reserve 3 DIP left inset + 14 DIP button + 5 DIP breathing room before digits.
const GUTTER_PLUS_LEFT_RESERVE: f32 = 22.0;
// Minimum autofit sidebar width keeps the Find field and source picker usable.
const SIDEBAR_AUTOFIT_MIN_DIPS: f32 = 180.0;
const SIDEBAR_AUTOFIT_MAX_RATIO: f32 = 0.45;

#[derive(Clone, Default)]
struct ChangeNavigation {
    rows: Vec<usize>,
    positions: Vec<(usize, i32)>,
    first_missing: Option<usize>,
}

impl ChangeNavigation {
    fn destinations(&self, selected: Option<usize>, scroll: i32) -> (Option<usize>, Option<usize>) {
        if let Some(index) = selected.and_then(|row| self.rows.binary_search(&row).ok()) {
            return (
                index.checked_sub(1).map(|index| self.rows[index]),
                self.rows.get(index + 1).copied(),
            );
        }
        let next = self.positions.partition_point(|(_, top)| *top < scroll);
        let previous = next.checked_sub(1).map(|index| self.positions[index].0);
        let next = self.positions.get(next).map(|(row, _)| *row);
        let next = match (next, self.first_missing) {
            (Some(visible), Some(missing)) => Some(visible.min(missing)),
            (visible, missing) => visible.or(missing),
        };
        (previous, next)
    }
}

struct FileHeaderPresentation<'a> {
    files: &'a [TextFile],
    identities: &'a [(String, String)],
    selected: &'a Cell<usize>,
}

impl FileHeaderPresentation<'_> {
    fn current(&self) -> Option<usize> {
        let identity = self.identity()?;
        self.files
            .iter()
            .enumerate()
            .find(|(index, file)| {
                self.identities
                    .get(*index)
                    .map_or(file.path == identity.0, |candidate| candidate == &identity)
            })
            .map(|(index, _)| index)
    }

    fn identity(&self) -> Option<(String, String)> {
        self.files.get(self.selected.get()).map(|file| {
            (
                file.path.clone(),
                self.identities
                    .get(self.selected.get())
                    .map_or(String::new(), |identity| identity.1.clone()),
            )
        })
    }

    #[cfg(test)]
    fn title(&self) -> String {
        self.identity().map_or_else(
            || "No file selected".to_owned(),
            |identity| {
                self.files
                    .iter()
                    .enumerate()
                    .find(|(index, file)| {
                        self.identities
                            .get(*index)
                            .map_or(file.path == identity.0, |candidate| candidate == &identity)
                    })
                    .map_or_else(
                        || identity.0.clone(),
                        |(_, file)| diff_layout::file_title(file),
                    )
            },
        )
    }

    #[cfg(test)]
    fn text(&self) -> String {
        format!("{}\nRead-only diff", self.title())
    }
}

struct ReviewPanel {
    blame_open: Cell<bool>,
    owner: RefCell<Option<NativeActionOwner>>,
    in_flight: Cell<bool>,
    reply: mpsc::Sender<NativeContextReply>,
    results: RefCell<Receiver<NativeContextReply>>,
    blame_text: HWND,
    blame_close: HWND,
    inline_threads: RefCell<Vec<soda_ui_contract::NativeInlineThread>>,
    open_note_count: Cell<usize>,
    file_open_counts: RefCell<std::collections::HashMap<String, usize>>,
    inline_revision: Cell<u64>,
    composer: RefCell<Option<InlineComposerState>>,
    inline_edit: HWND,
    inline_edit_prev_proc: Cell<isize>,
    inline_edit_rect_doc: Cell<Option<(f32, f32, f32, f32)>>,
    inline_hits: RefCell<Vec<InlineHitTarget>>,
    hovered_gutter: Cell<Option<HoveredGutterLine>>,
}

impl ReviewPanel {
    fn blame_controls(&self) -> [HWND; 2] {
        [self.blame_text, self.blame_close]
    }
}

#[cfg(test)]
fn parse_review_range_input(
    raw: &str,
    old_side: bool,
) -> Result<Option<soda_ui_contract::NativeNoteRange>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let side = if old_side {
        soda_ui_contract::NativeNoteSide::Old
    } else {
        soda_ui_contract::NativeNoteSide::New
    };
    let (start_str, end_str) = match trimmed.split_once('-') {
        Some((start, end)) => (start.trim(), end.trim()),
        None => (trimmed, trimmed),
    };
    let start_line: u64 = start_str.parse().map_err(|_| {
        "Enter a positive line number or start-end range (e.g. 12 or 12-18).".to_owned()
    })?;
    let end_line: u64 = end_str.parse().map_err(|_| {
        "Enter a positive line number or start-end range (e.g. 12 or 12-18).".to_owned()
    })?;
    if start_line == 0 || end_line < start_line {
        return Err("Line range must use 1-based start <= end.".to_owned());
    }
    Ok(Some(soda_ui_contract::NativeNoteRange {
        side,
        start_line,
        end_line,
    }))
}

#[derive(Default)]
struct VisibleSnapshot {
    text: String,
    range: Option<(usize, usize)>,
    rows: Vec<RowBounds>,
    pixels_per_dip: f32,
    page_height: i32,
    live: bool,
    scroll_y: i32,
    content_height: i32,
    line_height: i32,
    presentation: u64,
    selection: Option<Selection>,
    bodies: Vec<BodyBounds>,
    #[cfg(test)]
    lines: Vec<usize>,
    split: bool,
    generation: u64,
}

#[derive(Clone, Copy)]
struct RowBounds {
    file: usize,
    side: bool,
    row_index: usize,
    start: usize,
    end: usize,
    top: f32,
}

impl Drop for State {
    fn drop(&mut self) {
        if let Err(error) = self.retire_visible() {
            *self.error.borrow_mut() = Some(error.to_string());
        }
        // SAFETY: The boxed owner clears its own window pointers before fields drop, including on unwinding.
        unsafe {
            let prev_find_proc = self.chrome.find_input_prev_proc.replace(0);
            if prev_find_proc != 0 && IsWindow(Some(self.chrome.find_input)).as_bool() {
                SetWindowLongPtrW(self.chrome.find_input, GWLP_WNDPROC, prev_find_proc);
                SetWindowLongPtrW(self.chrome.find_input, GWLP_USERDATA, 0);
            }
            for hwnd in [self.frame, self.pane] {
                if IsWindow(Some(hwnd)).as_bool() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                }
            }
        }
        self.measured_paint.get_mut().take();
        *self.layouts.get_mut() = Rc::default();
        self.target.get_mut().take();
        // SAFETY: Reset owned still-live children before their old HFONT is deleted.
        unsafe {
            self.chrome.detach_tree_icons(self.tree);
            for hwnd in [
                self.tree,
                self.toolbar,
                self.chrome.find_input,
                self.chrome.find_status,
                self.chrome.find_case,
                self.chrome.find_prev,
                self.chrome.find_next,
                self.chrome.find_close,
            ] {
                if !hwnd.is_invalid() && IsWindow(Some(hwnd)).as_bool() {
                    SendMessageW(hwnd, WM_SETFONT, Some(WPARAM(0)), Some(LPARAM(0)));
                }
            }
        }
        self.control_font.get_mut().take();
    }
}

fn color(r: f32, g: f32, b: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a: 1.0 }
}

fn file_status_badge(file: &TextFile) -> (char, RowKind) {
    match file.change_status() {
        soda_ui_contract::FileStatus::Added => ('A', RowKind::Insert),
        soda_ui_contract::FileStatus::Deleted => ('D', RowKind::Delete),
        soda_ui_contract::FileStatus::Modified => ('M', RowKind::Insert),
    }
}

fn file_status_color(
    theme: shell::Theme,
    status: soda_ui_contract::FileStatus,
) -> windows::Win32::Foundation::COLORREF {
    match (theme, status) {
        (shell::Theme::Dark, soda_ui_contract::FileStatus::Added) => shell::rgb(115, 212, 134),
        (shell::Theme::Light, soda_ui_contract::FileStatus::Added) => shell::rgb(26, 127, 55),
        (_, soda_ui_contract::FileStatus::Deleted) => change_color(theme, RowKind::Delete),
        (_, soda_ui_contract::FileStatus::Modified) => change_color(theme, RowKind::Insert),
    }
}

fn change_color(theme: shell::Theme, kind: RowKind) -> windows::Win32::Foundation::COLORREF {
    match (theme, kind) {
        (shell::Theme::Dark, RowKind::Delete) => shell::rgb(240, 160, 165),
        (shell::Theme::Dark, RowKind::Insert) => shell::rgb(230, 204, 120),
        (shell::Theme::Light, RowKind::Delete) => shell::rgb(154, 48, 62),
        (shell::Theme::Light, RowKind::Insert) => shell::rgb(98, 81, 11),
        (_, RowKind::Context) => theme.palette().border,
    }
}

fn row_color(theme: shell::Theme, kind: RowKind) -> windows::Win32::Foundation::COLORREF {
    // Keep full-row and word colors paired with the approved dark/light sketch.
    match (theme, kind) {
        (_, RowKind::Context) => theme.palette().background,
        (shell::Theme::Dark, RowKind::Delete) => shell::rgb(58, 35, 40),
        (shell::Theme::Dark, RowKind::Insert) => shell::rgb(52, 49, 28),
        (shell::Theme::Light, RowKind::Delete) => shell::rgb(255, 224, 227),
        (shell::Theme::Light, RowKind::Insert) => shell::rgb(255, 247, 178),
    }
}

fn word_color(theme: shell::Theme, kind: RowKind) -> windows::Win32::Foundation::COLORREF {
    match (theme, kind) {
        (shell::Theme::Dark, RowKind::Delete) => shell::rgb(98, 48, 57),
        (shell::Theme::Dark, RowKind::Insert) => shell::rgb(87, 80, 37),
        (shell::Theme::Light, RowKind::Delete) => shell::rgb(248, 180, 188),
        (shell::Theme::Light, RowKind::Insert) => shell::rgb(244, 223, 114),
        _ => row_color(theme, kind),
    }
}

fn syntax_color(theme: shell::Theme, kind: SyntaxKind) -> windows::Win32::Foundation::COLORREF {
    match (theme, kind) {
        (shell::Theme::Dark, SyntaxKind::Comment) => shell::rgb(145, 157, 138),
        (shell::Theme::Light, SyntaxKind::Comment) => shell::rgb(99, 113, 91),
        (shell::Theme::Dark, SyntaxKind::Keyword) => shell::rgb(182, 196, 238),
        (shell::Theme::Dark, SyntaxKind::String) => shell::rgb(184, 213, 163),
        (shell::Theme::Dark, SyntaxKind::Number) => shell::rgb(121, 192, 255),
        (shell::Theme::Light, SyntaxKind::Keyword) => shell::rgb(65, 79, 152),
        (shell::Theme::Light, SyntaxKind::String) => shell::rgb(70, 107, 46),
        (shell::Theme::Light, SyntaxKind::Number) => shell::rgb(5, 80, 174),
    }
}

#[cfg(test)]
mod tests;

use super::*;

pub fn run(
    files: Vec<TextFile>,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
) -> Result<(), String> {
    run_configured(
        "sd vdiff — captured review",
        files,
        on_ready,
        diagnostic,
        None,
        None,
        None,
    )
}

pub fn run_with_placement(
    files: Vec<TextFile>,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    placement: WindowPlacementPersistence,
) -> Result<(), String> {
    run_configured(
        "sd vdiff — captured review",
        files,
        on_ready,
        diagnostic,
        None,
        None,
        Some(placement),
    )
}

pub fn run_captured(
    files: Vec<TextFile>,
    identities: Vec<(String, String)>,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
) -> Result<(), String> {
    run_captured_inner(files, identities, on_ready, diagnostic, None)
}

pub fn run_captured_with_placement(
    files: Vec<TextFile>,
    identities: Vec<(String, String)>,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    placement: Option<WindowPlacementPersistence>,
) -> Result<(), String> {
    run_captured_inner(files, identities, on_ready, diagnostic, placement)
}

pub(super) fn run_captured_inner(
    files: Vec<TextFile>,
    identities: Vec<(String, String)>,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    placement: Option<WindowPlacementPersistence>,
) -> Result<(), String> {
    if files.len() != identities.len() {
        return Err("captured viewer identities do not match the file inventory".to_owned());
    }
    run_configured(
        "sd vdiff — captured review",
        shell::FileInventory {
            files,
            identities,
            repository: None,
        },
        on_ready,
        diagnostic,
        None,
        None,
        placement,
    )
}

pub fn run_live_sources(
    files: Vec<TextFile>,
    generation: u64,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    live: SourceRuntime,
) -> Result<(), String> {
    if generation == 0 {
        return Err("live viewer requires a generation-bound snapshot".to_owned());
    }
    run_configured(
        "sd vdiff",
        files,
        on_ready,
        diagnostic,
        Some(live),
        None,
        None,
    )
}

#[derive(Default)]
pub struct LiveWindowOptions {
    pub repository: Option<std::path::PathBuf>,
    pub placement: Option<WindowPlacementPersistence>,
}

/// Run a live view with the provider's verified repository path.
pub fn run_live_sources_with_repository(
    files: Vec<TextFile>,
    generation: u64,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    live: SourceRuntime,
    worker: Option<&JoinHandle<Result<(), String>>>,
    repository: Option<std::path::PathBuf>,
) -> Result<(), String> {
    run_live_sources_with_options(
        files,
        generation,
        on_ready,
        diagnostic,
        live,
        worker,
        LiveWindowOptions {
            repository,
            placement: None,
        },
    )
}

/// Run a live view with verified repository metadata and optional window placement persistence.
pub fn run_live_sources_with_options(
    files: Vec<TextFile>,
    generation: u64,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    live: SourceRuntime,
    worker: Option<&JoinHandle<Result<(), String>>>,
    options: LiveWindowOptions,
) -> Result<(), String> {
    if generation == 0 {
        return Err("live viewer requires a generation-bound snapshot".to_owned());
    }
    let title = options.repository.as_ref().map_or_else(
        || "sd vdiff".to_owned(),
        |path| format!("sd vdiff  |  {}", path.display()),
    );
    run_configured(
        &title,
        shell::FileInventory {
            files,
            identities: Vec::new(),
            repository: options.repository,
        },
        on_ready,
        diagnostic,
        Some(live),
        worker,
        options.placement,
    )
}

pub fn run_live_sources_supervised(
    files: Vec<TextFile>,
    generation: u64,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    live: SourceRuntime,
    worker: &JoinHandle<Result<(), String>>,
) -> Result<(), String> {
    if generation == 0 {
        return Err("live viewer requires a generation-bound snapshot".to_owned());
    }
    run_configured(
        "sd vdiff",
        files,
        on_ready,
        diagnostic,
        Some(live),
        Some(worker),
        None,
    )
}

pub(super) struct RunSession<'a> {
    title: &'a str,
    live: Option<SourceRuntime>,
    worker: Option<&'a JoinHandle<Result<(), String>>>,
    placement: Option<WindowPlacementPersistence>,
}

pub(super) fn run_configured(
    title: &str,
    files: impl Into<shell::FileInventory>,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    live: Option<SourceRuntime>,
    worker: Option<&JoinHandle<Result<(), String>>>,
    placement: Option<WindowPlacementPersistence>,
) -> Result<(), String> {
    let cleanup = Rc::new(RefCell::new(None));
    let session = RunSession {
        title,
        live,
        worker,
        placement,
    };
    let result = run_inner(session, files.into(), on_ready, diagnostic, cleanup.clone())
        .map_err(|error| error.to_string());
    let cleanup_error = cleanup.borrow_mut().take();
    match (result, cleanup_error) {
        (result, None) => result,
        (Ok(()), Some(error)) => Err(error),
        (Err(error), Some(cleanup)) => Err(format!("{error}; {cleanup}")),
    }
}

pub(super) fn run_inner(
    session: RunSession<'_>,
    inventory: shell::FileInventory,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    cleanup: Rc<RefCell<Option<String>>>,
) -> windows::core::Result<()> {
    let RunSession {
        title,
        live,
        worker,
        placement,
    } = session;
    // SAFETY: This scope owns the STA, class definitions, frame, child handles and boxed State. Their destruction order keeps callback userdata valid.
    unsafe {
        let shell::FileInventory {
            files,
            identities: captured_identities,
            repository,
        } = inventory;
        let (initial_placement, placement_saver) = match placement {
            Some(persistence) => (persistence.initial, Some(persistence.on_save)),
            None => (None, None),
        };
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apartment = Apartment;
        InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_TREEVIEW_CLASSES | ICC_BAR_CLASSES,
        })
        .ok()?;
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let application_icon = ApplicationIcon(shell::application_icon()?, cleanup.clone());
        let mut classes = Classes(instance, Vec::new(), cleanup.clone());
        for name in [w!("SodaNativeReview"), w!("SodaNativeDiffPane")] {
            if RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hIcon: application_icon.0,
                hInstance: instance,
                lpszClassName: name,
                ..Default::default()
            }) == 0
            {
                return Err(windows::core::Error::from_thread());
            }
            classes.1.push(name);
        }
        let title_wide: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
        let resolved_saved = initial_placement.map(|saved| match nearest_work_area(saved) {
            Some(work_area) => resolve_saved_placement(saved, work_area),
            None => saved,
        });
        // Fit the initial frame inside the primary work area so displays narrower than 1361x944
        // (for example 1024x768 headless CI runners) do not clip the right edge off-screen.
        let (
            initial_x,
            initial_y,
            initial_width,
            initial_height,
            initial_show,
            initial_normal_rect,
        ) = if let Some(saved) = resolved_saved {
            (
                saved.x,
                saved.y,
                saved.width,
                saved.height,
                if saved.maximized {
                    SW_SHOWMAXIMIZED
                } else {
                    SW_SHOW
                },
                Some(RECT {
                    left: saved.x,
                    top: saved.y,
                    right: saved.x.saturating_add(saved.width),
                    bottom: saved.y.saturating_add(saved.height),
                }),
            )
        } else if let Some(work_area) = primary_work_area() {
            let max_width = work_area.width().max(1);
            let max_height = work_area.height().max(1);
            let width = DEFAULT_FRAME_WIDTH.min(max_width);
            let height = DEFAULT_FRAME_HEIGHT.min(max_height);
            if width < DEFAULT_FRAME_WIDTH || height < DEFAULT_FRAME_HEIGHT {
                (work_area.left, work_area.top, width, height, SW_SHOW, None)
            } else {
                (CW_USEDEFAULT, CW_USEDEFAULT, width, height, SW_SHOW, None)
            }
        } else {
            (
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                DEFAULT_FRAME_WIDTH,
                DEFAULT_FRAME_HEIGHT,
                SW_SHOW,
                None,
            )
        };
        let frame = Frame(
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("SodaNativeReview"),
                PCWSTR(title_wide.as_ptr()),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                initial_x,
                initial_y,
                initial_width,
                initial_height,
                None,
                None,
                Some(instance),
                None,
            )?,
            cleanup.clone(),
        );
        let tree = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            WC_TREEVIEWW,
            w!("Files"),
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | WINDOW_STYLE(
                    windows::Win32::UI::Controls::TVS_HASBUTTONS
                        | windows::Win32::UI::Controls::TVS_LINESATROOT
                        | windows::Win32::UI::Controls::TVS_SHOWSELALWAYS
                        | windows::Win32::UI::Controls::TVS_FULLROWSELECT,
                ),
            0,
            0,
            0,
            0,
            Some(frame.0),
            None,
            Some(instance),
            None,
        )?;
        let toolbar = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            TOOLBARCLASSNAMEW,
            w!("Review"),
            WS_CHILD
                | WS_VISIBLE
                | WINDOW_STYLE(
                    (windows::Win32::UI::Controls::CCS_NORESIZE
                        | windows::Win32::UI::Controls::CCS_NOPARENTALIGN
                        | windows::Win32::UI::Controls::CCS_NODIVIDER) as u32
                        | windows::Win32::UI::Controls::TBSTYLE_FLAT
                        | windows::Win32::UI::Controls::TBSTYLE_TOOLTIPS
                        | windows::Win32::UI::Controls::TBSTYLE_LIST,
                ),
            0,
            0,
            0,
            0,
            Some(frame.0),
            None,
            Some(instance),
            None,
        )?;
        let source_combo = if live.is_some() {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("BUTTON"),
                w!("Working set"),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_TABSTOP
                    | WINDOW_STYLE(windows::Win32::UI::WindowsAndMessaging::BS_OWNERDRAW as u32),
                0,
                0,
                0,
                0,
                Some(frame.0),
                Some(HMENU(HISTORY_SOURCE_CONTROL as *mut c_void)),
                Some(instance),
                None,
            )?
        } else {
            HWND::default()
        };
        let source_picker_popup = if live.is_some() {
            Some(crate::picker::SourcePickerPopup::create(frame.0)?)
        } else {
            None
        };
        let action_popup = Some(crate::dialogs::ActionDialogPopup::create(frame.0)?);
        let blame_popup = Some(crate::dialogs::BlameDialogPopup::create(frame.0)?);
        let pane = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("SodaNativeDiffPane"),
            w!("Diff"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL,
            0,
            0,
            0,
            0,
            Some(frame.0),
            None,
            Some(instance),
            None,
        )?;
        let menu = CreateMenu()?;
        let mut chrome = shell::Chrome::create(frame.0, instance, live.is_some())?;
        let action_label = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            w!("Loading..."),
            // Paint one native row. The accessible control and tooltip retain the full text.
            WS_CHILD | STATUS_STYLE,
            0,
            0,
            0,
            0,
            Some(frame.0),
            Some(HMENU(ACTION_STATUS_CONTROL as *mut c_void)),
            Some(instance),
            None,
        )?;
        let action_input = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("EDIT"),
            PCWSTR::null(),
            WS_CHILD | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            0,
            0,
            Some(frame.0),
            Some(HMENU(ACTION_INPUT_CONTROL as *mut c_void)),
            Some(instance),
            None,
        )?;
        let action_line = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("EDIT"),
            PCWSTR::null(),
            WS_CHILD | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            0,
            0,
            Some(frame.0),
            Some(HMENU(ACTION_LINE_CONTROL as *mut c_void)),
            Some(instance),
            None,
        )?;
        let merge_combo = |control| {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("ComboBox"),
                PCWSTR::null(),
                WS_CHILD | WS_TABSTOP | WINDOW_STYLE((CBS_DROPDOWNLIST | CBS_HASSTRINGS) as u32),
                0,
                0,
                0,
                0,
                Some(frame.0),
                Some(HMENU(control as *mut c_void)),
                Some(instance),
                None,
            )
        };
        let merge_reference = merge_combo(MERGE_REFERENCE_CONTROL)?;
        let merge_chunk = merge_combo(MERGE_CHUNK_CONTROL)?;
        let create_merge_readonly_edit = |control: usize| {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("EDIT"),
                PCWSTR::null(),
                WS_CHILD
                    | WS_TABSTOP
                    | WS_BORDER
                    | WS_VSCROLL
                    | WS_HSCROLL
                    | WINDOW_STYLE(
                        (ES_MULTILINE | ES_READONLY | ES_AUTOHSCROLL | ES_AUTOVSCROLL) as u32,
                    ),
                0,
                0,
                0,
                0,
                Some(frame.0),
                Some(HMENU(control as *mut c_void)),
                Some(instance),
                None,
            )
        };
        let create_stage_button = |label: PCWSTR, command: usize| {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("BUTTON"),
                label,
                WS_CHILD | WS_TABSTOP,
                0,
                0,
                0,
                0,
                Some(frame.0),
                Some(HMENU(command as *mut c_void)),
                Some(instance),
                None,
            )
        };
        let merge_stage_buttons = [
            create_stage_button(w!("Stage Ours"), STAGE_OURS_COMMAND)?,
            create_stage_button(w!("Stage Theirs"), STAGE_THEIRS_COMMAND)?,
            create_stage_button(w!("Stage Base"), STAGE_BASE_COMMAND)?,
            create_stage_button(w!("Both: Ours+Theirs"), STAGE_BOTH_OURS_FIRST_COMMAND)?,
            create_stage_button(w!("Both: Theirs+Ours"), STAGE_BOTH_THEIRS_FIRST_COMMAND)?,
            create_stage_button(w!("Edit Result"), EDIT_RESULT_COMMAND)?,
            create_stage_button(w!("Undo Draft"), UNDO_STAGED_COMMAND)?,
            create_stage_button(w!("Discard Draft"), DISCARD_STAGED_COMMAND)?,
        ];
        let merge_panes = [
            create_merge_readonly_edit(MERGE_PANE_OURS_CONTROL)?,
            create_merge_readonly_edit(MERGE_PANE_BASE_CONTROL)?,
            create_merge_readonly_edit(MERGE_PANE_THEIRS_CONTROL)?,
        ];
        let merge_preview = create_merge_readonly_edit(MERGE_PREVIEW_CONTROL)?;
        let action_apply = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("BUTTON"),
            w!("Apply action"),
            WS_CHILD | WS_TABSTOP,
            0,
            0,
            0,
            0,
            Some(frame.0),
            Some(HMENU(APPLY_ACTION_COMMAND as *mut c_void)),
            Some(instance),
            None,
        )?;
        let action_cancel = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("BUTTON"),
            w!("Cancel action"),
            WS_CHILD | WS_TABSTOP,
            0,
            0,
            0,
            0,
            Some(frame.0),
            Some(HMENU(CANCEL_ACTION_COMMAND as *mut c_void)),
            Some(instance),
            None,
        )?;
        let blame_text = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("EDIT"),
            w!(""),
            WS_CHILD
                | WS_TABSTOP
                | WS_BORDER
                | WS_VSCROLL
                | WS_HSCROLL
                | WINDOW_STYLE(
                    (ES_MULTILINE | ES_READONLY | ES_AUTOHSCROLL | ES_AUTOVSCROLL) as u32,
                ),
            0,
            0,
            0,
            0,
            Some(frame.0),
            Some(HMENU(REVIEW_TEXT_CONTROL as *mut c_void)),
            Some(instance),
            None,
        )?;
        let blame_close = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("BUTTON"),
            w!("Close"),
            WS_CHILD | WS_TABSTOP,
            0,
            0,
            0,
            0,
            Some(frame.0),
            Some(HMENU(CLOSE_REVIEW_COMMAND as *mut c_void)),
            Some(instance),
            None,
        )?;
        let inline_edit = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("EDIT"),
            w!(""),
            WS_CHILD
                | WS_TABSTOP
                | WS_VSCROLL
                | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32),
            0,
            0,
            0,
            0,
            Some(pane),
            Some(HMENU(INLINE_EDIT_CONTROL as *mut c_void)),
            Some(instance),
            None,
        )?;
        let inline_edit_prev_proc = SetWindowLongPtrW(
            inline_edit,
            GWLP_WNDPROC,
            inline_edit_subclass_proc as *const () as isize,
        );
        SetWindowLongPtrW(inline_edit, GWLP_USERDATA, frame.0 .0 as isize);
        let (review_reply, review_results) = mpsc::channel();
        let review = ReviewPanel {
            blame_open: Cell::new(false),
            owner: RefCell::new(None),
            in_flight: Cell::new(false),
            reply: review_reply,
            results: RefCell::new(review_results),
            blame_text,
            blame_close,
            inline_threads: RefCell::new(Vec::new()),
            open_note_count: Cell::new(0),
            file_open_counts: RefCell::new(std::collections::HashMap::new()),
            inline_revision: Cell::new(0),
            composer: RefCell::new(None),
            inline_edit,
            inline_edit_prev_proc: Cell::new(inline_edit_prev_proc),
            inline_edit_rect_doc: Cell::new(None),
            inline_hits: RefCell::new(Vec::new()),
            hovered_gutter: Cell::new(None),
        };
        let mut detached_menu = Menu(Some(menu), cleanup.clone());
        shell::menus(menu, &mut chrome, cleanup.clone())?;
        SetMenu(frame.0, Some(menu))?;
        detached_menu.0.take();
        shell::populate_toolbar(toolbar, live.is_none())?;
        let tree_items = Vec::new();
        let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let format = write.CreateTextFormat(
            w!("Consolas"),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            // Reference .dtbl uses a 12px monospace source font.
            12.0,
            w!("en-US"),
        )?;
        let dpi = GetDpiForWindow(pane);
        if dpi == 0 {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x80004005u32 as i32),
                "native pane DPI query returned zero",
            ));
        }
        let live_generation = live.as_ref().map_or(0, |runtime| runtime.generation);
        let (live_active, live_identities) = match live.as_ref() {
            Some(runtime) => {
                let file_identities = runtime.file_identities.clone();
                if file_identities.len() != files.len() {
                    return Err(invalid_text(format!(
                        "soda: live native vdiff adopt file identities ({}) do not match files ({}).",
                        file_identities.len(),
                        files.len(),
                    )));
                }
                (runtime.active_file_identity.clone(), file_identities)
            }
            None => (None, Vec::new()),
        };
        let (live_source_identity, live_binding_revision, live_inventory_revision) =
            match live.as_ref() {
                Some(runtime) => (
                    runtime.source_identity.clone(),
                    runtime.binding_revision,
                    runtime.inventory_revision,
                ),
                None => (SourceIdentity::Unspecified, 0, 0),
            };
        let (action_reply, action_results) = mpsc::channel();

        let state = Box::new(State {
            frame: frame.0,
            repository,
            files: RefCell::new(files),
            files_revision: Cell::new(1),
            selected: Cell::new(0),
            selected_change: Cell::new(None),
            split: Cell::new(false),
            tree,
            tree_items: RefCell::new(tree_items),
            tree_rows: RefCell::new(Vec::new()),
            file_navigation: RefCell::new(Vec::new()),
            tree_change_edges: RefCell::new(CachedTreeChangeEdges::default()),
            toolbar,
            control_tooltips: RefCell::new(None),
            pane_tooltip_text: RefCell::new(None),
            chrome,
            all_lines: Cell::new(false),
            ignore_whitespace: Cell::new(false),
            show_whitespace: Cell::new(false),
            find: RefCell::new(crate::find_in_file::FindState::default()),
            suppress_find_input_change: Cell::new(false),
            reviewed: RefCell::new(crate::reviewed::ReviewedTracker::default()),
            original_rows: RefCell::new(Vec::new()),

            pending_focus: RefCell::new(None),
            status_footprint: RefCell::new(None),

            theme: Cell::new(shell::Theme::Dark),
            control_font: RefCell::new(None),
            pane,
            write,
            format,
            draw: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
            target: RefCell::new(None),
            #[cfg(test)]
            test_render_target: RefCell::new(None),
            reported_live_presentation: Cell::new(None),
            recreating: Cell::new(false),
            diagnostic: Rc::new(diagnostic),
            #[cfg(test)]
            resize_fault: Cell::new(None),
            #[cfg(test)]
            end_draw_fault: Cell::new(None),
            error: RefCell::new(None),
            presentation: Cell::new(1),
            layouts: RefCell::new(Rc::default()),
            measured_paint: RefCell::new(None),
            render_work: Cell::new(RenderWork::default()),
            folds: RefCell::new(FoldState::default()),
            fold_bounds: RefCell::new(Vec::new()),
            focused_fold: Cell::new(None),
            overview: RefCell::new(Overview::default()),
            anchor: Cell::new(None),
            active_side: Cell::new(true),
            sidebar_dips: Cell::new(None),
            autofit_sidebar_dips: Cell::new(None),
            last_change_position: RefCell::new("0 of 0".to_owned()),
            dragging_sidebar: Cell::new(None),
            visible: Arc::new(Mutex::new(VisibleSnapshot::default())),
            scroll_y: Cell::new(0),
            content_height: Cell::new(0),
            page_height: Cell::new(0),
            line_height: Cell::new(0),
            wheel_delta: Cell::new(0),
            dpi_x: Cell::new(dpi),
            dpi_y: Cell::new(dpi),
            live,
            source_combo,
            source_bindings: RefCell::new(Vec::new()),
            source_entries: RefCell::new(Vec::new()),
            source_labels: RefCell::new(Vec::new()),
            source_selected_index: Cell::new(0),
            source_picker_popup: RefCell::new(source_picker_popup),
            action_popup: RefCell::new(action_popup),
            blame_popup: RefCell::new(blame_popup),
            context_menu_row: Cell::new(None),
            live_source_identity: RefCell::new(live_source_identity),
            live_binding_revision: Cell::new(live_binding_revision),
            live_inventory_revision: Cell::new(live_inventory_revision),
            live_generation: Cell::new(live_generation),
            live_active: RefCell::new(live_active),
            live_identities: RefCell::new(if live_identities.is_empty() {
                captured_identities
            } else {
                live_identities
            }),
            live_loading: Cell::new(false),
            refresh_loading: Cell::new(false),
            refresh_spinner_phase: Cell::new(0),
            live_confirmed: RefCell::new(None),
            applying_adopt: Cell::new(false),
            pending_navigation: RefCell::new(None),
            pending_first_change: Cell::new(true),
            pending_change_edge: RefCell::new(None),
            frame_title: title.to_owned(),
            action_reply,
            action_results: RefCell::new(action_results),
            action_context: RefCell::new(None),
            action_open_owner: RefCell::new(None),
            action_in_flight: Cell::new(false),
            action_prompt: Cell::new(NativeActionPrompt::Assign),
            action_draft: RefCell::new(None),
            action_input,
            action_line,
            action_label,
            action_status_message: RefCell::new(None),
            live_source_error: RefCell::new(None),
            action_apply,
            action_cancel,
            live_merge_files: RefCell::new(None),
            live_merge_transaction: RefCell::new(None),
            live_actions_enabled: Cell::new(false),
            merge_reference,
            merge_chunk,
            merge_stage_buttons,
            merge_panes,
            merge_preview,
            suppress_merge_preview_change: Cell::new(false),
            conflict_draft: RefCell::new(None),
            review,
            last_normal_rect: Cell::new(initial_normal_rect),
            focus_before_deactivation: Cell::new(pane),
            placement_saver,
        });
        let pointer = &*state as *const State as isize;
        SetWindowLongPtrW(frame.0, GWLP_USERDATA, pointer);
        SetWindowLongPtrW(pane, GWLP_USERDATA, pointer);
        state.install_find_input_subclass();
        let outcome = (|| -> Result<(), String> {
            state
                .install_tooltips(cleanup.clone())
                .map_err(|error| error.to_string())?;
            state
                .update_control_font(cleanup.clone())
                .map_err(|error| error.to_string())?;
            state
                .rebuild_file_tree()
                .map_err(|error| error.to_string())?;
            state.apply_theme().map_err(|error| error.to_string())?;
            if let Some(runtime) = state.live.as_ref() {
                state.applying_adopt.set(true);
                let synced = state.sync_source_combo(&SourceViewerAdopt {
                    actions_enabled: false,
                    navigation_row: None,
                    merge_files: Vec::new(),
                    merge_transaction: None,
                    inline_notes: Default::default(),
                    adopt: ViewerAdopt {
                        generation: runtime.generation,
                        loading: false,
                        error: None,
                        files: Vec::new(),
                        selected: 0,
                        destination_line: None,
                        navigation_command_id: None,
                        active_file_identity: None,
                        file_identities: Vec::new(),
                    },
                    sources: runtime.sources.clone(),
                    source_identity: runtime.source_identity.clone(),
                    bound_oid: runtime.bound_oid.clone(),
                    pending_oid: None,
                    binding_revision: runtime.binding_revision,
                    inventory_revision: runtime.inventory_revision,
                });
                state.applying_adopt.set(false);
                synced.map_err(|error| error.to_string())?;
            }
            state
                .publish_command_state()
                .map_err(|error| error.to_string())?;
            state.resize(frame.0).map_err(|error| error.to_string())?;
            let _ = ShowWindow(frame.0, initial_show);
            state.record_normal_rect();
            let _ = UpdateWindow(pane);
            if let Some(error) = state.error.borrow_mut().take() {
                return Err(error);
            }
            let worker_handle = worker.map(|join| HANDLE(join.as_raw_handle()));
            let ui_thread = GetCurrentThreadId();
            let _worker_guard = match worker_handle {
                Some(handle) => Some(start_worker_exit_guard(handle, ui_thread, frame.0)?),
                None => None,
            };
            on_ready()?;
            loop {
                if let Some(handle) = worker_handle {
                    let handles = [handle];
                    // SAFETY: The JoinHandle owner keeps this thread handle open until this STA returns.
                    let wait =
                        MsgWaitForMultipleObjects(Some(handles.as_slice()), false, 50, QS_ALLINPUT);
                    if wait == WAIT_FAILED {
                        return Err(windows::core::Error::from_thread().to_string());
                    }
                    if wait == WAIT_OBJECT_0 {
                        return Ok(());
                    }
                    loop {
                        let mut message = MSG::default();
                        if !PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                            break;
                        }
                        if message.message == WM_QUIT {
                            return if message.wParam.0 == 0 {
                                Ok(())
                            } else {
                                Err("native callback failed".to_owned())
                            };
                        }
                        if message.message == LIVE_ADOPT_MESSAGE {
                            state
                                .apply_live_adopt()
                                .map_err(|error| error.to_string())?;
                            if let Some(error) = state.error.borrow_mut().take() {
                                return Err(error);
                            }
                            continue;
                        }
                        if state.handle_find_escape(&message)
                            || shell::shortcut(&message, state.frame)
                        {
                            continue;
                        }
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                        if let Some(error) = state.error.borrow_mut().take() {
                            return Err(error);
                        }
                    }
                    state
                        .apply_live_adopt()
                        .map_err(|error| error.to_string())?;
                    if let Some(error) = state.error.borrow_mut().take() {
                        return Err(error);
                    }
                    continue;
                }
                let mut message = MSG::default();
                let status = GetMessageW(&mut message, None, 0, 0).0;
                if status == -1 {
                    return Err(windows::core::Error::from_thread().to_string());
                }
                if status == 0 {
                    return if message.wParam.0 == 0 {
                        Ok(())
                    } else {
                        Err("native callback failed".to_owned())
                    };
                }
                if message.message == LIVE_ADOPT_MESSAGE {
                    state
                        .apply_live_adopt()
                        .map_err(|error| error.to_string())?;
                    if let Some(error) = state.error.borrow_mut().take() {
                        return Err(error);
                    }
                    continue;
                }
                if state.handle_find_escape(&message) || shell::shortcut(&message, state.frame) {
                    continue;
                }
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
                if let Some(error) = state.error.borrow_mut().take() {
                    return Err(error);
                }
            }
        })();
        let tooltips = state.control_tooltips.borrow_mut().take();
        drop(tooltips);
        drop(state);
        drop(frame);
        outcome.map_err(|error| {
            windows::core::Error::new(windows::core::HRESULT(0x80004005u32 as i32), error)
        })
    }
}

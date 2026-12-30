use super::*;

impl State {
    pub(super) fn publish_visible(
        &self,
        text: String,
        range: Option<(usize, usize)>,
        rows: Vec<RowBounds>,
        pixels_per_dip: f32,
        page_height: i32,
        _lines: Vec<usize>,
    ) -> windows::core::Result<()> {
        self.record_render_work(|work| work.documents += 1);
        let mut snapshot = self.visible.lock().map_err(|error| {
            windows::core::Error::new(
                windows::core::HRESULT(0x80004005u32 as i32),
                format!("native visible text snapshot lock failed: {error}"),
            )
        })?;
        *snapshot = VisibleSnapshot {
            text,
            range,
            rows,
            pixels_per_dip,
            page_height,
            live: true,
            scroll_y: self.scroll_y.get(),
            content_height: self.content_height.get(),
            line_height: self.line_height.get(),
            presentation: self.presentation.get(),
            selection: if snapshot.presentation == self.presentation.get() {
                snapshot.selection
            } else {
                None
            },
            bodies: self
                .layouts
                .borrow()
                .iter()
                .filter(|run| run.selectable)
                .map(LayoutRun::body_bounds)
                .collect(),
            #[cfg(test)]
            lines: _lines,
            split: self.split.get(),
            generation: self.live_generation.get(),
        };
        Ok(())
    }

    pub(super) fn retire_visible(&self) -> windows::core::Result<()> {
        self.visible
            .lock()
            .map_err(|error| {
                windows::core::Error::new(
                    windows::core::HRESULT(0x80004005u32 as i32),
                    format!("native visible text snapshot retirement failed: {error}"),
                )
            })?
            .live = false;
        Ok(())
    }

    pub(super) fn compare_whitespace(&self, files: &mut [TextFile]) {
        let mut originals = self.original_rows.borrow_mut();
        originals.clear();
        if self.ignore_whitespace.get() {
            for file in files {
                let rows = diff_layout::whitespace_comparison(file);
                originals.push(std::mem::replace(&mut file.rows, rows));
            }
        }
    }

    pub(super) fn bump_files_revision(&self) {
        self.files_revision
            .set(self.files_revision.get().wrapping_add(1).max(1));
    }

    pub(super) fn toggle_ignore_whitespace(&self) -> windows::core::Result<()> {
        {
            let mut files = self.files.borrow_mut();
            if self
                .ignore_whitespace
                .replace(!self.ignore_whitespace.get())
            {
                let originals = self.original_rows.take();
                if originals.len() != files.len() {
                    return Err(invalid_text(
                        "native whitespace comparison lost its source rows",
                    ));
                }
                for (file, rows) in files.iter_mut().zip(originals) {
                    file.rows = rows;
                }
            } else {
                self.compare_whitespace(&mut files);
            }
        }
        self.bump_files_revision();
        self.pending_change_edge.replace(None);
        self.folds.replace(FoldState::default());
        self.rebuild_file_tree()?;
        self.replace_presentation()
    }

    pub(super) fn replace_presentation(&self) -> windows::core::Result<()> {
        self.publish_shell_status()?;
        let generation = self
            .presentation
            .get()
            .checked_add(1)
            .ok_or_else(|| invalid_text("native presentation identity exhausted"))?;
        self.presentation.set(generation);
        {
            self.measured_paint.replace(None);
        }

        self.selected_change.set(None);
        {
            self.anchor.set(None);
        }
        self.layouts.replace(Rc::default());
        {
            let mut visible = self
                .visible
                .lock()
                .map_err(|e| invalid_text(e.to_string()))?;
            visible.presentation = generation;
            visible.selection = None;
            visible.bodies.clear();
        }
        // SAFETY: Release only this pane's capture; no Rust borrow survives dispatch.
        unsafe {
            if self.anchor.get().is_none()
                && windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() == self.pane
            {
                ReleaseCapture()?;
            }
            InvalidateRect(Some(self.pane), None, false).ok()?;
        }
        self.sync_find_matches_for_presentation()?;
        self.publish_command_state()?;
        if self.live.is_none() {
            return Ok(());
        }
        let (document_chars, range) = {
            let visible = self
                .visible
                .lock()
                .map_err(|error| invalid_text(error.to_string()))?;
            (visible.text.len(), visible.range)
        };
        let pending = self.pending_navigation.borrow();
        emit_live_observe(
            &self.diagnostic,
            LiveObserve {
                stage: "replace-presentation",
                hwnd: self.pane,
                command_id: pending.as_ref().map(|pending| pending.command_id.as_str()),
                generation: self.live_generation.get(),
                presentation: self.presentation.get(),
                document_chars,
                split: self.split.get(),
                scroll_y: self.scroll_y.get(),
                range,
                dest_start: None,
                detail: None,
            },
        )?;
        Ok(())
    }

    pub(super) fn live_confirmed_source_body(&self) -> bool {
        match (
            self.live_confirmed.borrow().as_ref(),
            self.live_active.borrow().as_ref(),
            self.live_identities.borrow().get(self.selected.get()),
        ) {
            (Some(confirmed), Some(active), Some(selected)) => {
                confirmed == active && confirmed == selected
            }
            _ => false,
        }
    }

    pub(super) fn confirm_presented_source_body(&self) {
        let Some(active) = self.live_active.borrow().clone() else {
            return;
        };
        let selected = self
            .live_identities
            .borrow()
            .get(self.selected.get())
            .cloned();
        if selected.as_ref() == Some(&active) {
            self.live_confirmed.replace(Some(active));
        }
    }

    pub(super) fn live_same_presented_file(&self, previous: usize, index: usize) -> bool {
        if self.live.is_none() {
            return previous == index && self.files.borrow().get(index).is_some();
        }
        let identities = self.live_identities.borrow();
        match (self.live_active.borrow().as_ref(), identities.get(index)) {
            (Some(active), Some(incoming)) => active == incoming,
            _ => false,
        }
    }

    pub(super) fn request_live_select(&self, index: usize) -> windows::core::Result<()> {
        if self.applying_adopt.get() {
            return Ok(());
        }
        let retain_edge = self
            .pending_change_edge
            .borrow()
            .as_ref()
            .is_some_and(|edge| {
                edge.owner == self.document_owner()
                    && Some(&edge.identity) == self.document_identity(index).as_ref()
            });
        if !retain_edge {
            self.pending_change_edge.replace(None);
        }
        self.pending_first_change.set(true);
        self.action_status_message.replace(None);
        let Some(live) = self.live.as_ref() else {
            self.replace_presentation()?;
            return self.resize(self.frame);
        };
        let generation = self
            .live_generation
            .get()
            .checked_add(1)
            .ok_or_else(|| invalid_text("live viewer requires a generation-bound snapshot"))?;
        if generation == 0 {
            return Err(invalid_text(
                "live viewer requires a generation-bound snapshot",
            ));
        }
        self.live_generation.set(generation);
        {
            let mut files = self.files.borrow_mut();
            if let Some(file) = files.get_mut(index) {
                file.notice = Some(format!("Loading — {}", file.path));
            }
        }
        self.bump_files_revision();
        self.live_confirmed.replace(None);
        let identity = self.live_identities.borrow().get(index).cloned();
        live.send_source(SourceLiveCommand::Select {
            index,
            generation,
            source_identity: self.live_source_identity.borrow().clone(),
            file_identity: identity,
            binding_revision: self.live_binding_revision.get(),
            inventory_revision: self.live_inventory_revision.get(),
        })
        .map_err(invalid_text)?;
        {
            self.replace_presentation()?;
        }
        self.resize(self.frame)
    }

    pub(super) fn sync_frame_caption(&self) -> windows::core::Result<()> {
        self.publish_shell_status()?;
        let title = if self.live_loading.get() {
            self.files
                .borrow()
                .get(self.selected.get())
                .and_then(|file| file.notice.clone())
                .unwrap_or_else(|| self.frame_title.clone())
        } else {
            self.frame_title.clone()
        };
        let mut wide: Vec<u16> = title.encode_utf16().collect();
        wide.push(0);
        unsafe { SetWindowTextW(self.frame, PCWSTR(wide.as_ptr())) }
    }

    pub(super) fn rebuild_file_tree(&self) -> windows::core::Result<()> {
        use windows::Win32::UI::Controls::{
            TVE_EXPAND, TVGN_CARET, TVI_LAST, TVI_ROOT, TVM_EXPAND, TVM_SELECTITEM,
        };
        let query = self.action_edit_text(self.chrome.search)?;
        let reviewed_flags = {
            let files = self.files.borrow();
            let identities = self.live_identities.borrow();
            let source = self.live_source_identity.borrow();
            let options = self.reviewed_diff_options();
            self.reviewed
                .borrow()
                .file_flags(&source, &files, &identities, options)
        };
        let mut rows = shell::tree_rows(
            &self.files.borrow(),
            &self.live_identities.borrow(),
            &reviewed_flags,
            &query,
        );
        if let Some(repository) = self.repository.as_ref().filter(|_| !rows.is_empty()) {
            for row in &mut rows {
                row.parent = Some(row.parent.map_or(0, |parent| parent + 1));
            }
            rows.insert(
                0,
                shell::TreeRow {
                    label: repository
                        .file_name()
                        .unwrap_or(repository.as_os_str())
                        .to_string_lossy()
                        .into_owned(),
                    parent: None,
                    file: None,
                    reviewed: false,
                },
            );
        }
        // Native child order is depth-first, not inventory insertion order.
        // Cache change edges here so command-state updates do not rescan source rows.
        let mut children = vec![Vec::new(); rows.len() + 1];
        for (index, row) in rows.iter().enumerate() {
            children[row.parent.unwrap_or(rows.len())].push(index);
        }
        let mut pending: Vec<_> = children[rows.len()].iter().rev().copied().collect();
        let mut navigation = Vec::new();
        {
            let files = self.files.borrow();
            let revision = self.files_revision.get();
            let files_ptr = files.as_ptr() as usize;
            let mut cache = self.tree_change_edges.borrow_mut();
            let cache_valid = cache.revision == revision
                && cache.files_ptr == files_ptr
                && cache.entries.len() == files.len()
                && cache.entries.iter().zip(files.iter()).all(|(entry, file)| {
                    entry.rows_ptr == file.rows.as_ptr() as usize
                        && entry.rows_len == file.rows.len()
                        && entry.has_notice == file.notice.is_some()
                });
            if !cache_valid {
                cache.revision = revision;
                cache.files_ptr = files_ptr;
                cache.entries.clear();
                cache.entries.reserve(files.len());
                for file in files.iter() {
                    let (first, last) = if file.notice.is_some() {
                        (None, None)
                    } else {
                        let mut changes = file.change_rows();
                        let first = changes.next();
                        let last = changes.last().or(first);
                        (first, last)
                    };
                    cache.entries.push(CachedFileEdgeEntry {
                        rows_ptr: file.rows.as_ptr() as usize,
                        rows_len: file.rows.len(),
                        has_notice: file.notice.is_some(),
                        first,
                        last,
                    });
                }
                #[cfg(test)]
                {
                    cache.recomputations += 1;
                }
            }
            while let Some(index) = pending.pop() {
                if let Some(file) = rows[index].file {
                    let entry = cache.entries[file];
                    navigation.push(FileNavigation {
                        file,
                        first: entry.first,
                        last: entry.last,
                    });
                }
                pending.extend(children[index].iter().rev().copied());
            }
        }
        self.file_navigation.replace(navigation);
        let was_applying = self.applying_adopt.replace(true);
        let same_structure = {
            let existing = self.tree_rows.borrow();
            existing.len() == rows.len()
                && existing
                    .iter()
                    .zip(rows.iter())
                    .all(|(a, b)| a.label == b.label && a.parent == b.parent && a.file == b.file)
        };
        let result = (|| {
            if same_structure {
                *self.tree_rows.borrow_mut() = rows.clone();
                self.tree_items
                    .borrow_mut()
                    .resize(self.files.borrow().len(), HTREEITEM::default());
                {
                    let files = self.files.borrow();
                    let items = self.tree_items.borrow();
                    for row in &rows {
                        let Some(index) = row.file else {
                            continue;
                        };
                        let Some(handle) = items.get(index).copied().filter(|item| item.0 != 0)
                        else {
                            continue;
                        };
                        let Some(file) = files.get(index) else {
                            continue;
                        };
                        let mut text: Vec<u16> =
                            format!("{} {}", file_status_badge(file).0, row.label)
                                .encode_utf16()
                                .chain([0])
                                .collect();
                        let item = TVITEMW {
                            mask: TVIF_TEXT,
                            hItem: handle,
                            pszText: windows::core::PWSTR(text.as_mut_ptr()),
                            ..Default::default()
                        };
                        // SAFETY: This STA owns the tree and handle, and TVM_SETITEMW copies text synchronously.
                        unsafe {
                            SendMessageW(
                                self.tree,
                                windows::Win32::UI::Controls::TVM_SETITEMW,
                                Some(WPARAM(0)),
                                Some(LPARAM(&item as *const _ as isize)),
                            );
                        }
                    }
                }
                // SAFETY: Repaint custom-drawn status badges after in-place file replacement.
                unsafe {
                    let _ = InvalidateRect(Some(self.tree), None, false);
                }
                self.publish_shell_status()?;
                if let Some(item) = self
                    .tree_items
                    .borrow()
                    .get(self.selected.get())
                    .copied()
                    .filter(|item| item.0 != 0)
                {
                    // SAFETY: This STA owns the cached item. Avoid selecting the same caret and scrolling it.
                    unsafe {
                        let caret = SendMessageW(
                            self.tree,
                            windows::Win32::UI::Controls::TVM_GETNEXTITEM,
                            Some(WPARAM(TVGN_CARET as usize)),
                            None,
                        );
                        if caret.0 != item.0 {
                            SendMessageW(
                                self.tree,
                                TVM_SELECTITEM,
                                Some(WPARAM(TVGN_CARET as usize)),
                                Some(LPARAM(item.0)),
                            );
                        }
                    }
                }
                return self.publish_shell_status();
            }
            // SAFETY: This STA owns the tree. TVI_ROOT requests deletion without borrowing an item pointer.
            unsafe {
                SendMessageW(self.tree, TVM_DELETEITEM, None, Some(LPARAM(TVI_ROOT.0)));
            }
            let mut items = vec![HTREEITEM::default(); self.files.borrow().len()];
            let mut handles = Vec::new();
            for row in &rows {
                let mut text: Vec<u16> = row.label.encode_utf16().chain([0]).collect();
                if let Some(index) = row.file {
                    let files = self.files.borrow();
                    if let Some(file) = files.get(index) {
                        let status = file_status_badge(file).0;
                        text = format!("{status} {}", row.label)
                            .encode_utf16()
                            .chain([0])
                            .collect();
                    }
                }
                let root = self.repository.is_some() && row.parent.is_none();
                let group = if self.repository.is_some() {
                    row.parent == Some(0)
                } else {
                    row.parent.is_none()
                };
                let image = if row.file.is_some() {
                    0
                } else if group
                    && self
                        .live_identities
                        .borrow()
                        .iter()
                        .any(|(_, cl)| cl == &row.label)
                {
                    2
                } else {
                    1
                };
                let insertion = TVINSERTSTRUCTW {
                    hParent: row.parent.map_or(TVI_ROOT, |index| handles[index]),
                    hInsertAfter: TVI_LAST,
                    Anonymous: TVINSERTSTRUCTW_0 {
                        item: TVITEMW {
                            mask: TVIF_TEXT
                                | TVIF_PARAM
                                | windows::Win32::UI::Controls::TVIF_IMAGE
                                | windows::Win32::UI::Controls::TVIF_SELECTEDIMAGE
                                | windows::Win32::UI::Controls::TVIF_STATE,
                            pszText: windows::core::PWSTR(text.as_mut_ptr()),
                            lParam: LPARAM(row.file.map_or(-1, |index| index as isize)),
                            iImage: image,
                            iSelectedImage: image,
                            state: if root {
                                windows::Win32::UI::Controls::TVIS_BOLD
                            } else {
                                Default::default()
                            },
                            stateMask: windows::Win32::UI::Controls::TVIS_BOLD,
                            ..Default::default()
                        },
                    },
                };
                // SAFETY: The synchronous insertion copies this live stack structure and UTF-16 text.
                let item = unsafe {
                    SendMessageW(
                        self.tree,
                        TVM_INSERTITEMW,
                        Some(WPARAM(0)),
                        Some(LPARAM(&insertion as *const _ as isize)),
                    )
                }
                .0;
                if item == 0 {
                    return Err(windows::core::Error::from_thread());
                }
                let handle = HTREEITEM(item);
                handles.push(handle);
                if let Some(index) = row.file {
                    items[index] = handle;
                }
                if let Some(parent) = row.parent {
                    // SAFETY: The parent handle was inserted earlier in this owned tree rebuild.
                    unsafe {
                        SendMessageW(
                            self.tree,
                            TVM_EXPAND,
                            Some(WPARAM(TVE_EXPAND.0 as usize)),
                            Some(LPARAM(handles[parent].0)),
                        );
                    }
                }
            }
            if let Some(item) = items.get(self.selected.get()).filter(|item| item.0 != 0) {
                // SAFETY: The selected leaf belongs to this rebuild. Adopt suppression prevents re-selection work.
                unsafe {
                    SendMessageW(
                        self.tree,
                        TVM_SELECTITEM,
                        Some(WPARAM(TVGN_CARET as usize)),
                        Some(LPARAM(item.0)),
                    );
                }
            }
            *self.tree_items.borrow_mut() = items;
            *self.tree_rows.borrow_mut() = rows;
            if query.is_empty() || self.autofit_sidebar_dips.get().is_none() {
                self.update_sidebar_autofit(&handles)?;
            }
            self.publish_shell_status()
        })();
        self.applying_adopt.set(was_applying);
        result
    }

    pub(super) fn update_sidebar_autofit(
        &self,
        handles: &[HTREEITEM],
    ) -> windows::core::Result<()> {
        use windows::Win32::Graphics::Gdi::{
            GetDC, GetTextExtentPoint32W, ReleaseDC, SelectObject, HFONT,
        };
        use windows::Win32::UI::Controls::{
            ImageList_GetIconSize, HIMAGELIST, TVM_GETIMAGELIST, TVM_GETINDENT, TVM_GETITEMRECT,
            TVSIL_NORMAL,
        };
        use windows::Win32::UI::WindowsAndMessaging::{GetScrollPos, SB_HORZ, SM_CXVSCROLL};

        if self.tree.is_invalid() {
            return Ok(());
        }
        let rows = self.tree_rows.borrow();
        let dpi = self.dpi_x.get().max(96);
        let scale = dpi as f32 / 96.0;
        let measured_dips = if rows.is_empty() {
            SIDEBAR_AUTOFIT_MIN_DIPS
        } else {
            // SAFETY: This STA owns self.tree and queries read-only layout metrics on it.
            unsafe {
                let indent = (SendMessageW(self.tree, TVM_GETINDENT, None, None).0 as i32)
                    .max((16.0 * scale).round() as i32);
                let images = HIMAGELIST(
                    SendMessageW(
                        self.tree,
                        TVM_GETIMAGELIST,
                        Some(WPARAM(TVSIL_NORMAL as usize)),
                        None,
                    )
                    .0,
                );
                let mut icon_width = (16.0 * scale).round() as i32;
                let mut icon_height = 0;
                if images.0 != 0 {
                    let _ = ImageList_GetIconSize(
                        images,
                        Some(&mut icon_width),
                        Some(&mut icon_height),
                    );
                }
                let hscroll = GetScrollPos(self.tree, SB_HORZ);
                let dc = GetDC(Some(self.tree));
                if dc.is_invalid() {
                    return Ok(());
                }
                let font = HFONT(SendMessageW(self.tree, WM_GETFONT, None, None).0 as *mut _);
                let previous = if font.0.is_null() {
                    Default::default()
                } else {
                    SelectObject(dc, font.into())
                };
                let mut depths = vec![0i32; rows.len()];
                let mut max_px = 0i32;
                let files = self.files.borrow();
                let open_counts = self.review.file_open_counts.borrow();
                let indicator_width = (18.0 * scale).round() as i32;
                let name_gap = (4.0 * scale).round() as i32;
                // Reserve space for the reviewed checkmark and right margin so toggling
                // reviewed state never clips file names.
                let file_right_pad = (26.0 * scale).round() as i32;
                let folder_right_pad = (18.0 * scale).round() as i32;
                let icon_gap = (6.0 * scale).round() as i32;
                for (index, row) in rows.iter().enumerate() {
                    let depth = row.parent.map_or(0, |p| depths[p] + 1);
                    depths[index] = depth;
                    let mut label_left = (depth + 1) * indent + icon_width + icon_gap;
                    if let Some(&handle) = handles.get(index) {
                        if handle.0 != 0 {
                            let mut rect = RECT::default();
                            std::ptr::write_unaligned(
                                (&mut rect as *mut RECT).cast::<isize>(),
                                handle.0,
                            );
                            if SendMessageW(
                                self.tree,
                                TVM_GETITEMRECT,
                                Some(WPARAM(1)),
                                Some(LPARAM(&mut rect as *mut _ as isize)),
                            )
                            .0 != 0
                            {
                                label_left = (rect.left + hscroll).max(0);
                            }
                        }
                    }
                    let mut extent = windows::Win32::Foundation::SIZE::default();
                    let row_px = if let Some(file_index) = row.file {
                        let name = files
                            .get(file_index)
                            .map(|file| file.path.rsplit(['/', '\\']).next().unwrap_or(&file.path))
                            .unwrap_or(row.label.as_str());
                        let wide: Vec<u16> = name.encode_utf16().collect();
                        let _ = GetTextExtentPoint32W(dc, &wide, &mut extent);
                        let comments = files
                            .get(file_index)
                            .and_then(|file| open_counts.get(&file.path).copied())
                            .unwrap_or(0);
                        let comment_pad = if comments > 0 {
                            (24.0 * scale).round() as i32
                        } else {
                            0
                        };
                        label_left
                            + indicator_width
                            + name_gap
                            + extent.cx
                            + file_right_pad
                            + comment_pad
                    } else {
                        let wide: Vec<u16> = row.label.encode_utf16().collect();
                        let _ = GetTextExtentPoint32W(dc, &wide, &mut extent);
                        let bold_pad = if row.parent.is_none() && self.repository.is_some() {
                            (8.0 * scale).round() as i32
                        } else {
                            0
                        };
                        label_left + extent.cx + folder_right_pad + bold_pad
                    };
                    max_px = max_px.max(row_px);
                }
                if !font.0.is_null() {
                    SelectObject(dc, previous);
                }
                ReleaseDC(Some(self.tree), dc);
                let vscroll = windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CXVSCROLL, dpi);
                let total_dips = (max_px + vscroll) as f32 / scale;
                total_dips.max(SIDEBAR_AUTOFIT_MIN_DIPS)
            }
        };
        drop(rows);
        let changed = self
            .autofit_sidebar_dips
            .get()
            .is_none_or(|prev| (prev - measured_dips).abs() >= 1.0);
        self.autofit_sidebar_dips.set(Some(measured_dips));
        if changed && self.sidebar_dips.get().is_none() && !self.frame.is_invalid() {
            // SAFETY: Read-only client rect query on owned frame.
            let has_size = unsafe {
                let mut client = RECT::default();
                GetClientRect(self.frame, &mut client).is_ok()
                    && client.right > 0
                    && client.bottom > 0
            };
            if has_size {
                self.resize(self.frame)?;
            }
        }
        Ok(())
    }

    pub(super) fn file_header<R>(
        &self,
        present: impl FnOnce(&FileHeaderPresentation<'_>) -> R,
    ) -> R {
        let identities = self.live_identities.borrow();
        present(&FileHeaderPresentation {
            files: &self.files.borrow(),
            identities: &identities,
            selected: &self.selected,
        })
    }

    #[cfg(test)]
    pub(super) fn painted_file_title(&self) -> String {
        self.file_header(|header| header.title())
    }

    pub(super) fn apply_live_adopt(&self) -> windows::core::Result<()> {
        let Some(live) = self.live.as_ref() else {
            return Ok(());
        };
        let adopts = live.drain_adopts().map_err(invalid_text)?;
        for source in adopts {
            let adopt = source.adopt.clone();
            if let Some(error) = adopt
                .error
                .as_deref()
                .filter(|error| error.starts_with("fatal: "))
            {
                self.live_loading.set(false);
                let _ = self.stop_refresh_spinner();
                *self.error.borrow_mut() = Some(error.to_owned());
                unsafe {
                    PostMessageW(Some(self.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
                }
                return Ok(());
            }
            let notice = adopt
                .files
                .get(adopt.selected)
                .and_then(|file| file.notice.as_deref());
            let source_detail = format!(
                " source={:?} binding={} inventory={}",
                source.source_identity, source.binding_revision, source.inventory_revision,
            );
            let detail = format!(
                " active={}{} files={} loading={} notice={} selected={}",
                live_identity_label(adopt.active_file_identity.as_ref()),
                source_detail,
                live_identity_list(&adopt.file_identities),
                adopt.loading,
                live_notice_kind(notice),
                adopt.selected,
            );
            emit_live_observe(
                &self.diagnostic,
                LiveObserve {
                    stage: "adopt",
                    hwnd: self.pane,
                    command_id: adopt.navigation_command_id.as_deref(),
                    generation: adopt.generation,
                    presentation: self.presentation.get(),
                    document_chars: 0,
                    split: self.split.get(),
                    scroll_y: self.scroll_y.get(),
                    range: None,
                    dest_start: None,
                    detail: Some(&detail),
                },
            )?;
            if adopt.generation == 0 {
                continue;
            }
            let current = self.live_generation.get();
            if adopt.generation < current {
                if let Some(command_id) = adopt.navigation_command_id.as_deref() {
                    self.acknowledge_navigation_owner(
                        &PendingNavigationApply {
                            generation: adopt.generation,
                            command_id: command_id.to_owned(),
                            line: adopt.destination_line,
                            row: source.navigation_row,
                            source_identity: Some(source.source_identity.clone()),
                            file_identity: adopt.active_file_identity.clone(),
                            binding_revision: Some(source.binding_revision),
                            inventory_revision: Some(source.inventory_revision),
                        },
                        false,
                        Some("soda: live native vdiff rejected stale navigation.".to_owned()),
                    )?;
                }
                continue;
            }
            self.live_generation.set(adopt.generation);
            let Some(adopt) = adopt.accept(self.live_generation.get()) else {
                continue;
            };
            if adopt.file_identities.len() != adopt.files.len() {
                return Err(invalid_text(format!(
                    "soda: live native vdiff adopt file identities ({}) do not match files ({}).",
                    adopt.file_identities.len(),
                    adopt.files.len(),
                )));
            }

            let incoming = adopt.active_file_identity.clone();
            let same_file = match (self.live_active.borrow().as_ref(), incoming.as_ref()) {
                (Some(active), Some(incoming)) => active == incoming,
                _ => false,
            };
            if adopt.navigation_command_id.is_some() {
                self.pending_first_change.set(false);
                self.pending_change_edge.replace(None);
            } else if !same_file {
                self.pending_first_change.set(true);
            }
            let confirmed_matches = match (self.live_confirmed.borrow().as_ref(), incoming.as_ref())
            {
                (Some(confirmed), Some(incoming)) => confirmed == incoming,
                _ => false,
            };
            let retain_confirmed = adopt.loading && same_file && confirmed_matches;
            if !retain_confirmed {
                let incoming_notice = adopt
                    .files
                    .get(adopt.selected)
                    .and_then(|file| file.notice.as_ref());
                if adopt.error.is_some() || adopt.loading || incoming_notice.is_some() {
                    self.live_confirmed.replace(None);
                }
            }
            self.live_identities.replace(adopt.file_identities.clone());
            self.live_active.replace(incoming);
            self.live_actions_enabled.set(source.actions_enabled);
            self.live_merge_files
                .replace(Some(source.merge_files.clone()));
            self.live_merge_transaction
                .replace(source.merge_transaction.clone());
            let new_file_counts: std::collections::HashMap<String, usize> = source
                .inline_notes
                .file_open_counts
                .iter()
                .cloned()
                .collect();
            let notes_changed = *self.review.inline_threads.borrow()
                != source.inline_notes.inline_threads
                || self.review.open_note_count.get() != source.inline_notes.open_note_count
                || *self.review.file_open_counts.borrow() != new_file_counts;
            self.review
                .inline_threads
                .replace(source.inline_notes.inline_threads.clone());
            self.review
                .open_note_count
                .set(source.inline_notes.open_note_count);
            self.review.file_open_counts.replace(new_file_counts);
            if notes_changed {
                self.review
                    .inline_revision
                    .set(self.review.inline_revision.get().wrapping_add(1));
                unsafe {
                    let _ = InvalidateRect(Some(self.tree), None, false);
                }
            }
            self.live_source_identity
                .replace(source.source_identity.clone());
            self.live_binding_revision.set(source.binding_revision);
            self.live_inventory_revision.set(source.inventory_revision);
            self.applying_adopt.set(true);
            let synced = self.sync_source_combo(&source);
            self.applying_adopt.set(false);
            synced?;
            let mut files = adopt.files;
            self.compare_whitespace(&mut files);
            *self.files.borrow_mut() = files;
            self.bump_files_revision();
            self.live_loading.set(adopt.loading);
            if !adopt.loading || adopt.error.is_some() {
                let _ = self.stop_refresh_spinner();
            }
            self.live_source_error.replace(adopt.error.clone());
            self.pending_focus.replace(None);
            self.selected.set(adopt.selected);

            if retain_confirmed {
                self.sync_frame_caption()?;
                unsafe {
                    InvalidateRect(Some(self.pane), None, false).ok()?;
                }
                self.publish_command_state()?;
                self.resize(self.frame)?;
                if let Some(command_id) = adopt.navigation_command_id.clone() {
                    *self.pending_navigation.borrow_mut() = Some(PendingNavigationApply {
                        generation: adopt.generation,
                        command_id,
                        line: adopt.destination_line,
                        row: source.navigation_row,
                        source_identity: Some(source.source_identity.clone()),
                        file_identity: adopt.active_file_identity.clone(),
                        binding_revision: Some(source.binding_revision),
                        inventory_revision: Some(source.inventory_revision),
                    });
                }
                continue;
            }
            let previous_scroll = self.scroll_y.get();
            self.selected.set(adopt.selected);
            self.applying_adopt.set(true);
            let rebuilt = self.rebuild_file_tree();
            self.applying_adopt.set(false);
            rebuilt?;

            self.replace_presentation()?;
            if self.review.owner.borrow().as_ref() != self.action_owner().as_ref() {
                self.close_inline_composer()?;
                if self.review.blame_open.get() {
                    self.review.owner.replace(None);
                    self.review_text(
                        "Review source changed. Select Blame old or Blame new to reload.",
                    )?;
                }
            }
            self.action_context.replace(None);
            if self.action_draft.borrow().is_some() || self.action_open_owner.borrow().is_some() {
                self.inspect_actions()?;
            } else {
                self.publish_command_state()?;
            }
            if same_file {
                self.set_scroll(previous_scroll)?;
            }
            self.resize(self.frame)?;
            self.sync_frame_caption()?;
            if let Some(command_id) = adopt.navigation_command_id.clone() {
                *self.pending_navigation.borrow_mut() = Some(PendingNavigationApply {
                    generation: adopt.generation,
                    command_id,
                    line: adopt.destination_line,
                    row: source.navigation_row,
                    source_identity: Some(source.source_identity.clone()),
                    file_identity: adopt.active_file_identity.clone(),
                    binding_revision: Some(source.binding_revision),
                    inventory_revision: Some(source.inventory_revision),
                });
            }
        }

        self.apply_action_results()?;
        self.apply_review_results()
    }

    pub(super) fn sync_source_combo(
        &self,
        source: &SourceViewerAdopt,
    ) -> windows::core::Result<()> {
        if self.source_combo.is_invalid() {
            return Ok(());
        }
        let (bindings, labels, selected) =
            source_combo_entries(&source.sources, &source.source_identity);
        let heading: Vec<u16> = labels[selected].encode_utf16().chain([0]).collect();
        // SAFETY: STA owns chrome.source and source_combo.
        unsafe {
            SetWindowTextW(self.chrome.source, PCWSTR(heading.as_ptr()))?;
            let _ = InvalidateRect(Some(self.source_combo), None, false);
        }
        let mut picker_entries = Vec::with_capacity(bindings.len());
        for (idx, binding) in bindings.iter().enumerate() {
            match binding {
                SourceIdentity::WorkingSet => {
                    picker_entries.push(soda_ui_contract::NativeSourceEntry::new(
                        "working",
                        "Working set",
                    ));
                }
                SourceIdentity::Sidequest { name } => {
                    picker_entries.push(soda_ui_contract::NativeSourceEntry::new(
                        format!("sidequest:{name}"),
                        &labels[idx],
                    ));
                }
                SourceIdentity::History { oid } => {
                    if let Some(found) = source.sources.iter().find(|s| s.id == *oid) {
                        picker_entries.push(found.clone());
                    } else {
                        picker_entries.push(soda_ui_contract::NativeSourceEntry::new(
                            oid.clone(),
                            labels.get(idx).cloned().unwrap_or_else(|| oid.clone()),
                        ));
                    }
                }
                SourceIdentity::Unspecified => {
                    picker_entries.push(soda_ui_contract::NativeSourceEntry::new(
                        "unspecified",
                        labels
                            .get(idx)
                            .cloned()
                            .unwrap_or_else(|| "Unspecified source".to_owned()),
                    ));
                }
            }
        }
        self.source_entries.replace(picker_entries);
        self.source_labels.replace(labels);
        self.source_bindings.replace(bindings);
        self.source_selected_index.set(selected);
        if !self.applying_adopt.get() {
            self.resize(self.frame)?;
        }
        Ok(())
    }

    pub(super) fn open_source_picker(&self) -> windows::core::Result<()> {
        if self.source_combo.is_invalid() || self.source_bindings.borrow().len() <= 1 {
            return Ok(());
        }
        if let Some(popup) = self.source_picker_popup.borrow().as_ref() {
            if popup.is_visible() {
                popup.hide();
                return Ok(());
            }
            let selected = self.source_selected_index.get();
            let entries = self.source_entries.borrow();
            popup.open_below(
                self.source_combo,
                &entries,
                Some(selected),
                self.theme.get() == shell::Theme::Dark,
            )?;
        }
        Ok(())
    }

    pub(super) fn select_source_index(&self, index: usize) -> windows::core::Result<()> {
        if self.applying_adopt.get() {
            return Ok(());
        }
        if !self.confirm_discard_dirty_conflict_draft("Switch source") {
            return Ok(());
        }
        let Some(live) = self.live.as_ref() else {
            return Ok(());
        };
        let binding = self
            .source_bindings
            .borrow()
            .get(index)
            .cloned()
            .unwrap_or(SourceIdentity::Unspecified);
        self.source_selected_index.set(index);
        // SAFETY: self.source_combo is owned by this STA.
        unsafe {
            let _ = InvalidateRect(Some(self.source_combo), None, false);
        }
        let generation = self
            .live_generation
            .get()
            .checked_add(1)
            .ok_or_else(|| invalid_text("live viewer requires a generation-bound snapshot"))?;
        if generation == 0 {
            return Err(invalid_text(
                "live viewer requires a generation-bound snapshot",
            ));
        }
        let source_identity = self.live_source_identity.borrow().clone();
        let binding_revision = self.live_binding_revision.get();
        let inventory_revision = self.live_inventory_revision.get();
        match binding {
            SourceIdentity::WorkingSet => live
                .send_source(SourceLiveCommand::RestoreWorkingSet {
                    source_identity,
                    binding_revision,
                    inventory_revision,
                    generation,
                })
                .map_err(invalid_text),
            SourceIdentity::Sidequest { name } => live
                .send_source(SourceLiveCommand::RequestSidequest {
                    name,
                    source_identity,
                    binding_revision,
                    inventory_revision,
                    generation,
                })
                .map_err(invalid_text),
            SourceIdentity::History { oid } => live
                .send_source(SourceLiveCommand::RequestHistory {
                    oid,
                    source_identity,
                    binding_revision,
                    inventory_revision,
                    generation,
                })
                .map_err(invalid_text),
            SourceIdentity::Unspecified => Ok(()),
        }
    }

    pub(super) fn acknowledge_navigation(
        &self,
        command_id: &str,
        applied: bool,
        error: Option<String>,
    ) -> windows::core::Result<()> {
        if self.live.is_none() {
            return Ok(());
        }
        self.acknowledge_navigation_owner(
            &PendingNavigationApply {
                generation: self.live_generation.get(),
                command_id: command_id.to_owned(),
                line: None,
                row: None,
                source_identity: Some(self.live_source_identity.borrow().clone()),
                file_identity: self
                    .live_identities
                    .borrow()
                    .get(self.selected.get())
                    .cloned(),
                binding_revision: Some(self.live_binding_revision.get()),
                inventory_revision: Some(self.live_inventory_revision.get()),
            },
            applied,
            error,
        )
    }

    pub(super) fn acknowledge_navigation_owner(
        &self,
        pending: &PendingNavigationApply,
        applied: bool,
        error: Option<String>,
    ) -> windows::core::Result<()> {
        let Some(live) = self.live.as_ref() else {
            return Ok(());
        };
        let (Some(source_identity), Some(binding_revision), Some(inventory_revision)) = (
            pending.source_identity.clone(),
            pending.binding_revision,
            pending.inventory_revision,
        ) else {
            return self.acknowledge_navigation(&pending.command_id, applied, error);
        };
        live.send_source(SourceLiveCommand::AcknowledgeNavigation {
            command_id: pending.command_id.clone(),
            applied,
            error,
            source_identity,
            file_identity: pending.file_identity.clone(),
            binding_revision,
            inventory_revision,
        })
        .map_err(invalid_text)
    }

    pub(super) fn acknowledge_pending_navigation(
        &self,
        pending: &PendingNavigationApply,
        applied: bool,
        error: Option<String>,
    ) -> windows::core::Result<()> {
        match (
            pending.source_identity.clone(),
            pending.binding_revision,
            pending.inventory_revision,
        ) {
            (Some(_), Some(_), Some(_)) => {
                self.acknowledge_navigation_owner(pending, applied, error)
            }
            _ => self.acknowledge_navigation(&pending.command_id, applied, error),
        }
    }

    pub(super) fn complete_pending_navigation(&self) -> windows::core::Result<()> {
        let Some(pending) = self.pending_navigation.borrow().clone() else {
            return Ok(());
        };
        let source_owner_current = match (
            pending.source_identity.as_ref(),
            pending.binding_revision,
            pending.inventory_revision,
            pending.file_identity.as_ref(),
        ) {
            (Some(identity), Some(binding), Some(inventory), Some(file_identity)) => {
                identity != &SourceIdentity::Unspecified
                    && identity == &*self.live_source_identity.borrow()
                    && binding == self.live_binding_revision.get()
                    && inventory == self.live_inventory_revision.get()
                    && self
                        .live_identities
                        .borrow()
                        .get(self.selected.get())
                        .is_some_and(|selected| selected == file_identity)
            }
            (None, None, None, None) => true,
            _ => false,
        };
        if !source_owner_current {
            self.pending_navigation.replace(None);
            return self.acknowledge_pending_navigation(
                &pending,
                false,
                Some("soda: live native vdiff superseded stale navigation owner.".to_owned()),
            );
        }
        if pending.generation != self.live_generation.get() {
            self.pending_navigation.replace(None);
            return self.acknowledge_pending_navigation(
                &pending,
                false,
                Some("soda: live native vdiff rejected stale navigation.".to_owned()),
            );
        }
        let files = self.files.borrow();
        let Some(file) = files.get(self.selected.get()) else {
            return Ok(());
        };
        if file
            .notice
            .as_deref()
            .is_some_and(|notice| notice.starts_with("Loading —"))
        {
            return Ok(());
        }
        if file.notice.is_some() {
            drop(files);
            self.pending_navigation.replace(None);
            return self.acknowledge_pending_navigation(
                &pending,
                false,
                Some(
                    "soda: live native vdiff rejected navigation while source notice is visible."
                        .to_owned(),
                ),
            );
        }
        let Some(line) = pending.line else {
            drop(files);

            self.pending_navigation.replace(None);
            return self.acknowledge_pending_navigation(&pending, true, None);
        };
        let Ok(number) = usize::try_from(line) else {
            drop(files);
            self.pending_navigation.replace(None);
            return self.acknowledge_pending_navigation(
                &pending,
                false,
                Some(format!("soda: native vdiff has no source line {line}.")),
            );
        };
        if number == 0 {
            drop(files);
            self.pending_navigation.replace(None);
            return self.acknowledge_pending_navigation(
                &pending,
                false,
                Some(format!("soda: native vdiff has no source line {line}.")),
            );
        }
        let target = pending
            .row
            .and_then(|row| self.source_navigation_target(self.selected.get(), file, row));
        let Some((target_index, target_side, label)) =
            file.rows.iter().enumerate().find_map(|(index, row)| {
                if pending.row.is_some() && target.map(|target| target.0) != Some(index) {
                    return None;
                }
                let (source, span, side) = if let Some(span) = row
                    .new
                    .filter(|_| target.is_none_or(|target| target.1))
                    .filter(|span| pending.row.is_some() || span.number == number)
                {
                    (&file.new, span, true)
                } else {
                    let span = row
                        .old
                        .filter(|span| pending.row.is_some() || span.number == number)?;
                    (&file.old, span, false)
                };
                Some((
                    index,
                    side,
                    drawn_label(
                        row.kind,
                        span.number,
                        source.slice(span.start, span.end).unwrap_or(""),
                    ),
                ))
            })
        else {
            drop(files);
            self.pending_navigation.replace(None);
            return self.acknowledge_pending_navigation(
                &pending,
                false,
                Some(format!("soda: native vdiff has no source line {line}.")),
            );
        };
        drop(files);
        let snapshot = self.visible.lock().map_err(|error| {
            windows::core::Error::new(
                windows::core::HRESULT(0x80004005u32 as i32),
                format!("native navigation viewport lock failed: {error}"),
            )
        })?;
        // Split publishes old and new labels per aligned file row, so file-row
        // index is not the published snapshot row that owns the destination label.
        let start = snapshot
            .rows
            .iter()
            .find(|row| {
                row.file == self.selected.get()
                    && row.row_index == target_index
                    && row.side == target_side
                    && snapshot.text[row.start..row.end].starts_with(&label)
            })
            .map(|row| row.start);
        let Some(start) = start else {
            drop(snapshot);
            self.pending_navigation.replace(None);
            return self.acknowledge_pending_navigation(
                &pending,
                false,
                Some(format!("soda: native vdiff has no source line {line}.")),
            );
        };
        let Some(row) = snapshot
            .rows
            .iter()
            .copied()
            .find(|row| row.start <= start && start < row.end)
        else {
            return Ok(());
        };
        // Geometry intersection acknowledges navigation only when the destination
        // remains inside the published native visible span.
        let dest_in_view = snapshot
            .range
            .is_some_and(|(range_start, range_end)| start >= range_start && start < range_end);
        let position = (row.top * snapshot.pixels_per_dip).floor() as i32;
        let position = position.max(0);
        let document_chars = snapshot.text.len();
        let range = snapshot.range;
        let split = snapshot.split;
        let scroll_y = snapshot.scroll_y;
        let generation = snapshot.generation;
        let presentation = snapshot.presentation;
        drop(snapshot);
        let stage = if dest_in_view {
            "pending-nav-applied"
        } else {
            "pending-nav-scroll"
        };
        emit_live_observe(
            &self.diagnostic,
            LiveObserve {
                stage,
                hwnd: self.pane,
                command_id: Some(&pending.command_id),
                generation,
                presentation,
                document_chars,
                split,
                scroll_y,
                range,
                dest_start: Some(start),
                detail: None,
            },
        )?;
        if dest_in_view {
            self.pending_navigation.replace(None);
            self.acknowledge_pending_navigation(&pending, true, None)
        } else {
            self.set_scroll(position)
        }
    }

    pub(super) fn change_position(&self) -> String {
        let paint = self.measured_paint.borrow();
        let navigation = paint.as_ref().map(|paint| &paint.navigation);
        let Some(navigation) =
            navigation.filter(|navigation| !navigation.rows.is_empty() && !self.live_loading.get())
        else {
            return "0 of 0".to_owned();
        };
        let index = self
            .selected_change
            .get()
            .and_then(|row| navigation.rows.binary_search(&row).ok())
            .unwrap_or_else(|| {
                navigation
                    .positions
                    .partition_point(|(_, top)| *top <= self.scroll_y.get())
                    .saturating_sub(1)
            });
        format!("{} of {}", index + 1, navigation.rows.len())
    }

    pub(super) fn reviewed_diff_options(&self) -> crate::reviewed::ReviewedDiffOptions {
        crate::reviewed::ReviewedDiffOptions {
            all_lines: self.all_lines.get(),
            ignore_whitespace: self.ignore_whitespace.get(),
            show_whitespace: self.show_whitespace.get(),
        }
    }

    pub(super) fn selected_reviewed_key(&self) -> Option<crate::reviewed::ReviewedKey> {
        let index = self.selected.get();
        let files = self.files.borrow();
        let file = files.get(index)?;
        let identities = self.live_identities.borrow();
        let cl = identities.get(index).map_or("", |(_, cl)| cl.as_str());
        let source = self.live_source_identity.borrow();
        Some(crate::reviewed::ReviewedTracker::key_for(
            &source,
            cl,
            file,
            self.reviewed_diff_options(),
        ))
    }

    pub(super) fn file_is_reviewed(&self, index: usize) -> bool {
        let files = self.files.borrow();
        let Some(file) = files.get(index) else {
            return false;
        };
        let identities = self.live_identities.borrow();
        let changelist = identities
            .get(index)
            .map_or("default", |(_, cl)| cl.as_str());
        let source = self.live_source_identity.borrow();
        let key = crate::reviewed::ReviewedTracker::key_for(
            &source,
            changelist,
            file,
            self.reviewed_diff_options(),
        );
        self.reviewed.borrow().is_reviewed(&key)
    }

    pub(super) fn selected_is_reviewed(&self) -> bool {
        self.selected_reviewed_key()
            .is_some_and(|key| self.reviewed.borrow().is_reviewed(&key))
    }

    pub(super) fn toggle_reviewed(&self) -> windows::core::Result<()> {
        if let Some(key) = self.selected_reviewed_key() {
            let _ = self.reviewed.borrow_mut().toggle(key);
            self.rebuild_file_tree()?;
            self.publish_command_state()?;
            // SAFETY: The owned toolbar redraws the updated Reviewed label immediately.
            unsafe {
                let _ = InvalidateRect(Some(self.toolbar), None, false);
            }
        }
        Ok(())
    }

    pub(super) fn publish_command_state(&self) -> windows::core::Result<()> {
        let has_source = self
            .files
            .borrow()
            .get(self.selected.get())
            .is_some_and(|file| file.notice.is_none());
        let has_selection = self
            .visible
            .lock()
            .map_err(|error| invalid_text(error.to_string()))?
            .selection
            .is_some();
        let flags = command_availability(
            self.files.borrow().len(),
            self.selected.get(),
            has_source,
            has_selection,
        );
        let (previous_change, next_change) = self.change_targets()?;
        let (previous_file, next_file) = {
            let files = self.file_navigation.borrow();
            let position = files
                .iter()
                .position(|file| file.file == self.selected.get());
            (
                position.is_some_and(|index| index > 0),
                position.is_some_and(|index| index + 1 < files.len()),
            )
        };
        let mutable_source = self.live.is_some()
            && self.live_actions_enabled.get()
            && *self.live_source_identity.borrow() == SourceIdentity::WorkingSet
            && self.has_action_owner()
            && !self.action_in_flight.get();
        let (known, merge, chunks) = {
            let inventory = self.live_merge_files.borrow();
            let active = self.live_active.borrow();
            let merge = inventory.as_ref().and_then(|files| {
                files.iter().find(|file| {
                    active
                        .as_ref()
                        .is_some_and(|(path, cl)| file.file == *path && file.changelist == *cl)
                })
            });
            (
                inventory.is_some(),
                merge.is_some(),
                merge.is_some_and(|file| file.has_unresolved_chunks),
            )
        };
        let mutable_file = mutable_source && known && !merge;
        let mutable_merge = mutable_source && merge;
        let commands = [
            (
                BLAME_OLD_COMMAND,
                self.live.is_some() && self.has_action_owner(),
            ),
            (
                BLAME_NEW_COMMAND,
                self.live.is_some() && self.has_action_owner(),
            ),
            (
                ADD_COMMENT_COMMAND,
                self.live.is_some() && self.has_action_owner() && has_source,
            ),
            (
                COPY_ALL_NOTES_COMMAND,
                self.live.is_some() && self.has_action_owner(),
            ),
            (PREVIOUS_FILE_COMMAND, previous_file),
            (NEXT_FILE_COMMAND, next_file),
            (COPY_COMMAND, flags.copy),
            (SELECT_ALL_COMMAND, flags.select_all),
            (shell::FIND_IN_FILE, has_source),
            (
                shell::FIND_NEXT,
                has_source && !self.find.borrow().matches.is_empty(),
            ),
            (
                shell::FIND_PREVIOUS,
                has_source && !self.find.borrow().matches.is_empty(),
            ),
            (SPLIT_COMMAND, flags.split),
            (PREVIOUS_CHANGE_COMMAND, previous_change.is_some()),
            (NEXT_CHANGE_COMMAND, next_change.is_some()),
            (ASSIGN_FILE_COMMAND, mutable_file),
            (REVERT_FILE_COMMAND, mutable_file),
            (REVERT_CL_COMMAND, mutable_file),
            (SUBMIT_CL_COMMAND, mutable_file),
            (RESOLVE_FILE_COMMAND, mutable_merge),
            (RESOLVE_CHUNK_COMMAND, mutable_merge && chunks),
            (
                CONTINUE_MERGE_COMMAND,
                self.live.is_some()
                    && !self.action_in_flight.get()
                    && self
                        .live_merge_transaction
                        .borrow()
                        .as_ref()
                        .is_some_and(|tx| tx.can_continue),
            ),
            (
                ABORT_MERGE_COMMAND,
                self.live.is_some()
                    && !self.action_in_flight.get()
                    && self.live_merge_transaction.borrow().is_some(),
            ),
            (
                ASSIGN_LINE_COMMAND,
                mutable_file
                    && self
                        .files
                        .borrow()
                        .get(self.selected.get())
                        .is_some_and(|file| !file.new.text().is_empty()),
            ),
        ];
        // SAFETY: This STA owns the toolbar and frame menu. TB_ENABLEBUTTON and
        // EnableMenuItem copy the command id; no Rust borrow spans the calls.
        unsafe {
            use windows::Win32::UI::Controls::TB_ENABLEBUTTON;
            SendMessageW(
                self.toolbar,
                TB_ENABLEBUTTON,
                Some(WPARAM(shell::CHANGE_POSITION)),
                Some(LPARAM(0)),
            );
            let change_pos = self.change_position();
            let pos_changed = {
                let mut last = self.last_change_position.borrow_mut();
                if *last != change_pos {
                    *last = change_pos.clone();
                    true
                } else {
                    false
                }
            };
            let mut caption: Vec<u16> = change_pos.encode_utf16().chain([0]).collect();
            let position = windows::Win32::UI::Controls::TBBUTTONINFOW {
                cbSize: std::mem::size_of::<windows::Win32::UI::Controls::TBBUTTONINFOW>() as u32,
                dwMask: windows::Win32::UI::Controls::TBIF_TEXT,
                pszText: windows::core::PWSTR(caption.as_mut_ptr()),
                ..Default::default()
            };
            SendMessageW(
                self.toolbar,
                windows::Win32::UI::Controls::TB_SETBUTTONINFOW,
                Some(WPARAM(shell::CHANGE_POSITION)),
                Some(LPARAM(&position as *const _ as isize)),
            );
            if pos_changed {
                let mut toolbar_rect = RECT::default();
                if GetClientRect(self.toolbar, &mut toolbar_rect).is_ok()
                    && toolbar_rect.right > 0
                    && toolbar_rect.bottom > 0
                {
                    let _ = shell::layout_toolbar(
                        self.toolbar,
                        &change_pos,
                        self.review.open_note_count.get(),
                        toolbar_rect.bottom - toolbar_rect.top,
                    );
                }
                let _ = InvalidateRect(Some(self.toolbar), None, false);
            }
            for (command, target, label, file_label, shortcut) in [
                (
                    PREVIOUS_CHANGE_COMMAND,
                    previous_change,
                    "Previous change",
                    "Previous file",
                    "Shift+F7",
                ),
                (
                    NEXT_CHANGE_COMMAND,
                    next_change,
                    "Next change",
                    "Next file",
                    "F7",
                ),
            ] {
                let caption = target
                    .filter(|(file, _)| *file != self.selected.get())
                    .and_then(|(file, _)| {
                        self.files.borrow().get(file).map(|file| file.path.clone())
                    })
                    .map_or_else(
                        || format!("{label} ({shortcut})"),
                        |path| format!("{file_label}: {path} ({shortcut})"),
                    );
                let mut caption: Vec<u16> = caption.encode_utf16().chain([0]).collect();
                let info = windows::Win32::UI::Controls::TBBUTTONINFOW {
                    cbSize: std::mem::size_of::<windows::Win32::UI::Controls::TBBUTTONINFOW>()
                        as u32,
                    dwMask: windows::Win32::UI::Controls::TBIF_TEXT,
                    pszText: windows::core::PWSTR(caption.as_mut_ptr()),
                    ..Default::default()
                };
                if SendMessageW(
                    self.toolbar,
                    windows::Win32::UI::Controls::TB_SETBUTTONINFOW,
                    Some(WPARAM(command)),
                    Some(LPARAM(&info as *const _ as isize)),
                )
                .0 == 0
                {
                    return Err(invalid_text(
                        "native toolbar could not set change navigation text",
                    ));
                }
            }
            let menu = GetMenu(self.frame);
            for (command, enabled) in commands {
                if shell::TOOLBAR.iter().any(|(id, _)| *id == command)
                    && SendMessageW(
                        self.toolbar,
                        TB_ENABLEBUTTON,
                        Some(WPARAM(command)),
                        Some(LPARAM(isize::from(enabled))),
                    )
                    .0 == 0
                {
                    return Err(invalid_text(format!(
                        "native toolbar could not set availability for command {command}"
                    )));
                }
                if !menu.is_invalid() {
                    let previous = EnableMenuItem(
                        menu,
                        command as u32,
                        MF_BYCOMMAND | if enabled { MF_ENABLED } else { MF_GRAYED },
                    );
                    if previous.0 == -1 {
                        return Err(invalid_text(format!(
                            "native menu has no command {command}"
                        )));
                    }
                }
            }
            if !menu.is_invalid() {
                use windows::Win32::UI::Controls::*;
                for (command, selected, enabled) in [
                    (shell::CHANGES, !self.all_lines.get(), has_source),
                    (shell::ALL, self.all_lines.get(), has_source),
                    (shell::UNIFIED, !self.split.get(), has_source),
                    (shell::SPLIT, self.split.get(), has_source),
                    (
                        shell::IGNORE_WHITESPACE,
                        self.ignore_whitespace.get(),
                        has_source,
                    ),
                    (
                        shell::SHOW_WHITESPACE,
                        self.show_whitespace.get(),
                        has_source,
                    ),
                    (shell::REVIEWED, self.selected_is_reviewed(), has_source),
                    (
                        shell::REFRESH,
                        false,
                        self.source_command_enabled(shell::REFRESH),
                    ),
                    (shell::LIVE, self.live.is_some(), false),
                    (
                        shell::PREVIOUS_SOURCE,
                        false,
                        self.source_command_enabled(shell::PREVIOUS_SOURCE),
                    ),
                    (
                        shell::NEXT_SOURCE,
                        false,
                        self.source_command_enabled(shell::NEXT_SOURCE),
                    ),
                ] {
                    SendMessageW(
                        self.toolbar,
                        TB_ENABLEBUTTON,
                        Some(WPARAM(command)),
                        Some(LPARAM(isize::from(enabled))),
                    );
                    SendMessageW(
                        self.toolbar,
                        TB_CHECKBUTTON,
                        Some(WPARAM(command)),
                        Some(LPARAM(isize::from(selected))),
                    );
                    if command != shell::LIVE {
                        let previous = EnableMenuItem(
                            menu,
                            command as u32,
                            MF_BYCOMMAND | if enabled { MF_ENABLED } else { MF_GRAYED },
                        );
                        if previous.0 == -1 {
                            return Err(invalid_text(format!(
                                "native shell menu has no command {command}"
                            )));
                        }
                        CheckMenuItem(
                            menu,
                            command as u32,
                            (MF_BYCOMMAND | if selected { MF_CHECKED } else { MF_UNCHECKED }).0,
                        );
                    }
                }
                // Only popup submenu items changed above; do not call DrawMenuBar here
                // because redrawing the top-level menu bar causes a visible white flash.
            }
        }
        self.publish_shell_status()
    }
}

pub(super) fn format_source_entry_label(entry: &soda_ui_contract::NativeSourceEntry) -> String {
    let short = &entry.id[..entry.id.len().min(8)];
    let clean = |value: &str| value.replace(['\r', '\n'], " ").trim().to_owned();
    let label = clean(&entry.label);
    let date = entry
        .date
        .as_deref()
        .map(clean)
        .filter(|value| !value.is_empty());
    let author = entry
        .author
        .as_deref()
        .map(clean)
        .filter(|value| !value.is_empty());
    match (date, author) {
        (Some(date), Some(author)) => format!("{short} · {date} · {author} — {label}"),
        (Some(date), None) => format!("{short} · {date} — {label}"),
        (None, Some(author)) => format!("{short} · {author} — {label}"),
        (None, None) => format!("{short} {label}"),
    }
}

pub(super) fn source_combo_entries(
    sources: &[soda_ui_contract::NativeSourceEntry],
    source_identity: &SourceIdentity,
) -> (Vec<SourceIdentity>, Vec<String>, usize) {
    let mut bindings = vec![SourceIdentity::WorkingSet];
    let mut labels = vec!["Working set".to_owned()];
    for entry in sources {
        let identity = SourceIdentity::from_catalogue_id(&entry.id);
        labels.push(if matches!(identity, SourceIdentity::Sidequest { .. }) {
            entry.label.clone()
        } else {
            format_source_entry_label(entry)
        });
        bindings.push(identity);
    }
    let selected = match source_identity {
        SourceIdentity::WorkingSet => 0,
        SourceIdentity::Sidequest { name } => bindings
            .iter()
            .position(|item| item == source_identity)
            .unwrap_or_else(|| {
                bindings.push(source_identity.clone());
                labels.push(format!("Sidequest: {name}"));
                bindings.len() - 1
            }),
        SourceIdentity::History { oid } => {
            if let Some(index) = bindings.iter().position(
                |binding| matches!(binding, SourceIdentity::History { oid: id } if id == oid),
            ) {
                index
            } else {
                bindings.push(SourceIdentity::History { oid: oid.clone() });
                labels.push(format!(
                    "Pinned {} (not in catalogue)",
                    &oid[..oid.len().min(12)]
                ));
                bindings.len() - 1
            }
        }
        SourceIdentity::Unspecified => {
            bindings.push(SourceIdentity::Unspecified);
            labels.push("Unspecified source".to_owned());
            bindings.len() - 1
        }
    };
    (bindings, labels, selected)
}

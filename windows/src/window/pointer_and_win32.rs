use super::*;

impl State {
    pub(super) fn hit(
        &self,
        x: f32,
        y: f32,
        side: Option<bool>,
    ) -> windows::core::Result<(usize, bool)> {
        // Painting refreshes per-side wrapping after resize; no layout borrow spans
        // the synchronous native paint dispatch.
        // SAFETY: UpdateWindow dispatches only to the owned live pane on this STA.
        unsafe {
            UpdateWindow(self.pane).ok()?;
        }
        let x = x * 96.0 / self.dpi_x.get() as f32;
        let y = (y + self.scroll_y.get() as f32) * 96.0 / self.dpi_y.get() as f32;
        let side = if side.is_none() && self.split.get() {
            let mut rect = RECT::default();
            // SAFETY: Hit testing and painting use the same owned pane client width.
            unsafe { GetClientRect(self.pane, &mut rect)? };
            let width = rect.right as f32 * 96.0 / self.dpi_x.get() as f32;
            Some(x >= diff_layout::OVERVIEW_GUTTER + (width - diff_layout::OVERVIEW_GUTTER) / 2.0)
        } else {
            side
        };
        let layouts = self.layouts.borrow();
        let run = layouts
            .iter()
            .filter(|r| r.selectable)
            .filter(|r| side.is_none_or(|s| r.side == s))
            .min_by(|a, b| {
                let distance = |r: &LayoutRun| (r.y - y).max(0.0).max(y - r.y - r.height);
                distance(a).total_cmp(&distance(b))
            })
            .ok_or_else(unsupported)?;
        let mut trailing = Default::default();
        let mut inside = Default::default();
        let mut metrics = DWRITE_HIT_TEST_METRICS::default();
        // SAFETY: Native point hit testing uses the retained per-side STA layout.
        unsafe {
            run.layout.HitTestPoint(
                x - run.x,
                y - run.y,
                &mut trailing,
                &mut inside,
                &mut metrics,
            )?;
        }
        let position = metrics.textPosition
            + if trailing.as_bool() {
                metrics.length
            } else {
                0
            };
        let body = TextSnapshot::new(run.text.text()[run.body..].to_owned());
        let byte = body
            .to_utf8(Utf16Offset(position as usize))
            .map_err(|e| invalid_text(e.to_string()))?
            .0;
        Ok((run.start + run.body + byte.min(body.text().len()), run.side))
    }

    pub(super) fn select(&self, start: usize, end: usize, side: bool) -> windows::core::Result<()> {
        self.active_side.set(side);

        {
            let mut visible = self
                .visible
                .lock()
                .map_err(|e| invalid_text(e.to_string()))?;
            visible.selection = (start != end).then_some(Selection {
                start: start.min(end),
                end: start.max(end),
                side,
                whole_source: false,
            });
        }
        // SAFETY: Snapshot lock ends before this native repaint request.
        unsafe { InvalidateRect(Some(self.pane), None, false).ok()? };

        self.publish_command_state()
    }

    #[cfg(test)]
    pub(super) fn text_rectangles(
        &self,
        presentation: u64,
        start: usize,
        end: usize,
    ) -> windows::core::Result<Vec<f64>> {
        if presentation != self.presentation.get() {
            return Err(unavailable());
        }
        // SAFETY: This STA flushes its owned pane before reading layout geometry.
        unsafe {
            UpdateWindow(self.pane).ok()?;
        }
        let mut origin = windows::Win32::Foundation::POINT::default();
        // SAFETY: The pane and stack-owned point remain valid during this call.
        unsafe {
            windows::Win32::Graphics::Gdi::ClientToScreen(self.pane, &mut origin).ok()?;
        }
        let xscale = self.dpi_x.get() as f64 / 96.0;
        let yscale = self.dpi_y.get() as f64 / 96.0;
        let mut result = Vec::new();
        for run in self.layouts.borrow().iter() {
            for hit in run.rectangles(start, end)? {
                let left = hit.left.max(run.x);
                let right = (hit.left + hit.width).min(run.x + run.width);
                let top = (hit.top as f64 * yscale - self.scroll_y.get() as f64).max(0.0);
                let bottom = ((hit.top + hit.height) as f64 * yscale - self.scroll_y.get() as f64)
                    .min(self.page_height.get() as f64);
                if right > left && bottom > top {
                    result.extend([
                        origin.x as f64 + left as f64 * xscale,
                        origin.y as f64 + top,
                        (right - left) as f64 * xscale,
                        bottom - top,
                    ]);
                }
            }
        }
        Ok(result)
    }

    pub(super) fn pointer(
        &self,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows::core::Result<()> {
        let x = (lparam.0 as u16 as i16) as f32;
        let y = ((lparam.0 >> 16) as u16 as i16) as f32;
        let source_ready = || self.layouts.borrow().iter().any(|run| run.selectable);
        if message == WM_LBUTTONDOWN {
            // SAFETY: This STA flushes only its owned pane before using presented hit geometry.
            unsafe { UpdateWindow(self.pane).ok()? };
            let dip_x = x * 96.0 / self.dpi_x.get() as f32;
            let dip_y = y * 96.0 / self.dpi_y.get() as f32;
            let document_y = dip_y + self.scroll_y.get() as f32 * 96.0 / self.dpi_y.get() as f32;
            let hit_inline = self
                .review
                .inline_hits
                .borrow()
                .iter()
                .find(|h| {
                    dip_x >= h.left
                        && dip_x <= h.right
                        && document_y >= h.top
                        && document_y <= h.bottom
                })
                .map(|h| h.action.clone());
            if let Some(action) = hit_inline {
                return self.dispatch_inline_hit(action);
            }
            if let Some(hover) = self
                .review
                .hovered_gutter
                .get()
                .filter(|hover| {
                    dip_x >= hover.btn_left
                        && dip_x <= hover.btn_right
                        && document_y >= hover.btn_top
                        && document_y <= hover.btn_bottom
                })
                .or_else(|| {
                    self.gutter_plus_at(dip_x, document_y).filter(|hover| {
                        dip_x >= hover.btn_left
                            && dip_x <= hover.btn_right
                            && document_y >= hover.btn_top
                            && document_y <= hover.btn_bottom
                    })
                })
            {
                return self.open_inline_composer_for_line(hover.side, hover.line);
            }
            let target = self.overview.borrow().target(dip_x, dip_y);
            if let Some(target) = target {
                self.set_scroll((target.top * self.dpi_y.get() as f32 / 96.0).floor() as i32)?;
                self.selected_change.set(Some(target.row));
                return Ok(());
            }
            let fold = self
                .fold_bounds
                .borrow()
                .iter()
                .position(|fold| document_y >= fold.top && document_y < fold.bottom);
            if let Some(index) = fold {
                return self.expand_fold(index);
            }
            if !source_ready() {
                return Ok(());
            }
            let (position, side) = self.hit(x, y, None)?;

            self.anchor.set(Some((position, side)));
            self.select(position, position, side)?;
            // SetCapture's null previous window is valid; verify resulting ownership.
            // SAFETY: Capture belongs to this owned pane on its STA.
            unsafe {
                SetCapture(self.pane);
                if windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() != self.pane {
                    return Err(windows::core::Error::from_thread());
                }
            }
        } else if let Some((anchor, side)) = self.anchor.get() {
            if message == WM_MOUSEMOVE && (wparam.0 as u32 & MK_LBUTTON.0) != MK_LBUTTON.0 {
                return Ok(());
            }
            if !source_ready() {
                if message == WM_LBUTTONUP {
                    self.anchor.set(None);

                    // SAFETY: Loading can outlive the drag; release only this pane's capture.
                    unsafe {
                        if windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() == self.pane {
                            ReleaseCapture()?;
                        }
                    }
                }
                return Ok(());
            }
            let (position, _) = self.hit(x, y, Some(side))?;
            {
                self.select(anchor, position, side)?;
            }
            if message == WM_LBUTTONUP {
                self.anchor.set(None);

                // SAFETY: The matching button-down took capture for this pane.
                unsafe {
                    ReleaseCapture()?;
                }
            }
        } else if message == WM_MOUSEMOVE {
            let dip_x = x * 96.0 / self.dpi_x.get() as f32;
            let dip_y = y * 96.0 / self.dpi_y.get() as f32;
            let document_y = dip_y + self.scroll_y.get() as f32 * 96.0 / self.dpi_y.get() as f32;
            let next_hover = if self.live.is_some() && self.has_action_owner() {
                self.gutter_plus_at(dip_x, document_y)
            } else {
                None
            };
            let next_tip = self.pane_button_tooltip_at(dip_x, document_y, next_hover);
            if next_hover.is_some() || next_tip.is_some() {
                let mut tme = windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<
                        windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT,
                    >() as u32,
                    dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::TME_LEAVE,
                    hwndTrack: self.pane,
                    dwHoverTime: 0,
                };
                // SAFETY: STA owns self.pane.
                unsafe {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::TrackMouseEvent(&mut tme);
                }
            }
            if self.review.hovered_gutter.get() != next_hover {
                self.review.hovered_gutter.set(next_hover);
                // SAFETY: STA owns pane.
                unsafe {
                    let _ = InvalidateRect(Some(self.pane), None, false);
                }
            }
            self.update_pane_tooltip(next_tip);
        }
        Ok(())
    }

    pub(super) fn pane_button_tooltip_at(
        &self,
        dip_x: f32,
        document_y: f32,
        gutter_hover: Option<HoveredGutterLine>,
    ) -> Option<String> {
        let inline_tip = self
            .review
            .inline_hits
            .borrow()
            .iter()
            .find(|hit| {
                dip_x >= hit.left
                    && dip_x <= hit.right
                    && document_y >= hit.top
                    && document_y <= hit.bottom
            })
            .map(|hit| match hit.action {
                InlineHitAction::Reply { .. } => "Reply to this inline comment thread.".to_owned(),
                InlineHitAction::Resolve(_) => {
                    "Mark this inline comment thread as resolved.".to_owned()
                }
                InlineHitAction::Abandon(_) => "Delete this inline comment thread.".to_owned(),
                InlineHitAction::SubmitComposer => {
                    "Post this inline comment (Ctrl+Enter).".to_owned()
                }
                InlineHitAction::CancelComposer => "Discard this comment draft (Esc).".to_owned(),
            });
        if inline_tip.is_some() {
            return inline_tip;
        }
        gutter_hover
            .filter(|hover| {
                dip_x >= hover.btn_left
                    && dip_x <= hover.btn_right
                    && document_y >= hover.btn_top
                    && document_y <= hover.btn_bottom
            })
            .map(|hover| format!("Add an inline comment on line {}.", hover.line))
    }

    pub(super) fn update_pane_tooltip(&self, next: Option<String>) {
        let changed = *self.pane_tooltip_text.borrow() != next;
        if !changed {
            return;
        }
        self.pane_tooltip_text.replace(next);
        if let Some(tips) = self.control_tooltips.borrow().as_ref() {
            // SAFETY: STA owns control_tooltips; TTM_POP dismisses stale hover text immediately.
            unsafe {
                SendMessageW(
                    tips.window.0,
                    windows::Win32::UI::Controls::TTM_POP,
                    None,
                    None,
                );
            }
        }
    }

    pub(super) fn gutter_plus_at(&self, dip_x: f32, document_y: f32) -> Option<HoveredGutterLine> {
        let measured = self.measured_paint.borrow();
        measured.as_ref().and_then(|m| {
            m.rows.iter().find_map(|row| {
                if document_y >= row.top && document_y < row.bottom {
                    if let RowPaintKind::Source {
                        column_x,
                        column_width,
                        row_index,
                        side,
                        line_number,
                        ..
                    } = row.kind
                    {
                        if dip_x >= column_x && dip_x < column_x + column_width {
                            let btn_left = column_x + GUTTER_PLUS_LEFT;
                            // Line numbers and code draw top-aligned at row.top; center on the first
                            // text line rather than the full row height so the button never sags below
                            // the digits or into the next row.
                            let line_h = m.line_text_height.min(row.bottom - row.top);
                            let btn_top = row.top + ((line_h - GUTTER_PLUS_SIZE) * 0.5).max(0.0);
                            return Some(HoveredGutterLine {
                                row_index,
                                side,
                                line: line_number,
                                btn_left,
                                btn_top,
                                btn_right: btn_left + GUTTER_PLUS_SIZE,
                                btn_bottom: btn_top + GUTTER_PLUS_SIZE,
                            });
                        }
                    }
                }
                None
            })
        })
    }

    pub(super) fn copy_selection(&self) -> windows::core::Result<()> {
        let selected = self
            .visible
            .lock()
            .map_err(|e| invalid_text(e.to_string()))?
            .selection;
        let Some(selected) = selected else {
            return Ok(());
        };
        if selected.whole_source {
            let files = self.files.borrow();
            let file = files.get(self.selected.get()).ok_or_else(unavailable)?;
            let source = if selected.side { &file.new } else { &file.old };
            return put_clipboard(self.pane, source.text());
        }
        let text = {
            let runs = self.layouts.borrow();
            let mut text = String::new();
            for run in runs
                .iter()
                .filter(|r| r.selectable && r.side == selected.side)
            {
                let bounds = run.body_bounds();
                let start = selected.start.max(bounds.start);
                let end = selected.end.min(bounds.end);
                if start < end {
                    text.push_str(&run.text.text()[start - run.start..end - run.start]);
                    if end == bounds.end && selected.end > end {
                        text.push_str(&run.terminator);
                    }
                }
            }
            text
        };
        put_clipboard(self.pane, &text)
    }

    pub(super) fn select_all(&self) -> windows::core::Result<()> {
        // Whole-source selection uses the existing exact captured snapshot.
        // It is not reconstructed from labels: an empty line or final CRLF
        // must survive even though it has no drawn body rectangle.
        // SAFETY: The owned live pane is flushed on its publishing STA without a borrowed layout.
        unsafe {
            UpdateWindow(self.pane).ok()?;
        }
        let side = if self.split.get() {
            self.active_side.get()
        } else {
            true
        };

        let bounds = {
            let layouts = self.layouts.borrow();
            let mut runs = layouts.iter().filter(|run| run.side == side);
            runs.next().map(|first| {
                let start = first.body_bounds().start;
                let end = runs.next_back().unwrap_or(first).body_bounds().end;
                (start, end)
            })
        };
        let mut visible = self
            .visible
            .lock()
            .map_err(|e| invalid_text(e.to_string()))?;
        visible.selection = bounds.map(|(start, end)| Selection {
            start,
            end,
            side,
            whole_source: true,
        });
        drop(visible);
        // SAFETY: The snapshot lock is released before invalidating the owned pane.
        unsafe { InvalidateRect(Some(self.pane), None, false).ok()? };
        self.publish_command_state()
    }
}

pub(super) fn unavailable() -> windows::core::Error {
    windows::core::Error::from(windows::core::HRESULT(0x80004005u32 as i32))
}

pub(super) fn native_hwnd_render_target_properties() -> D2D1_RENDER_TARGET_PROPERTIES {
    D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
        usage: D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE,
        ..D2D1_RENDER_TARGET_PROPERTIES::default()
    }
}

pub(super) fn invalid_text(message: impl AsRef<str>) -> windows::core::Error {
    windows::core::Error::new(
        windows::core::HRESULT(0x80004005u32 as i32),
        message.as_ref(),
    )
}

pub(super) fn global_free(memory: HGLOBAL) -> windows::core::Result<()> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        #[link_name = "GlobalFree"]
        fn win32_global_free(hmem: HGLOBAL) -> HGLOBAL;
    }
    // SAFETY: memory is an owned GMEM_MOVEABLE HGLOBAL from GlobalAlloc on this
    // thread. Native GlobalFree consumes it. NULL means success. A leftover
    // handle means failure, and GetLastError is the native code.
    let leftover = unsafe { win32_global_free(memory) };
    if leftover.0.is_null() {
        Ok(())
    } else {
        Err(windows::core::Error::from_thread())
    }
}

#[cfg(not(test))]
pub(super) fn clipboard_opener_identity() -> String {
    // SAFETY: GetOpenClipboardWindow/GetWindowThreadProcessId read the current
    // clipboard owner. A NULL HWND is unknown, not proof that no caller holds
    // the clipboard. OpenClipboard(None) also yields NULL.
    match unsafe { GetOpenClipboardWindow() } {
        Ok(hwnd) if !hwnd.0.is_null() => {
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
            }
            format!("HWND={hwnd:?} PID={pid}")
        }
        _ => "HWND=unknown PID=unknown".to_string(),
    }
}

#[cfg(test)]
pub(super) fn put_clipboard(_hwnd: HWND, text: &str) -> windows::core::Result<()> {
    *TEST_CLIPBOARD_TEXT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = text.to_owned();
    Ok(())
}

#[cfg(not(test))]
pub(super) fn put_clipboard(_hwnd: HWND, text: &str) -> windows::core::Result<()> {
    let _clipboard = CLIPBOARD_ACCESS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let units: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let bytes = units
        .len()
        .checked_mul(2)
        .ok_or_else(|| invalid_text("clipboard allocation size overflow"))?;
    // Transfer exactly once to Windows on successful SetClipboardData. Every failure before
    // that transfer frees our allocation. CloseClipboard runs on all opened paths.
    // SAFETY: Moveable storage is filled within its allocation while locked, then transferred or freed.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes)?;
        let result = (|| {
            let pointer = GlobalLock(memory).cast::<u16>();
            if pointer.is_null() {
                let error = windows::core::Error::from_thread();
                return Err(windows::core::Error::new(
                    error.code(),
                    format!("clipboard GlobalLock failed: {error}"),
                ));
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), pointer, units.len());
            windows::Win32::Foundation::SetLastError(windows::Win32::Foundation::WIN32_ERROR(0));
            if let Err(error) = GlobalUnlock(memory) {
                if windows::Win32::Foundation::GetLastError().0 != 0 {
                    return Err(windows::core::Error::new(
                        error.code(),
                        format!("clipboard GlobalUnlock failed: {error}"),
                    ));
                }
            }
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
            loop {
                match OpenClipboard(None) {
                    Ok(()) => break,
                    Err(_error) if std::time::Instant::now() < deadline => {
                        std::thread::yield_now();
                    }
                    Err(error) => {
                        return Err(windows::core::Error::new(
                            error.code(),
                            format!("clipboard OpenClipboard failed: {error}"),
                        ));
                    }
                }
            }
            let write = EmptyClipboard().and_then(|()| {
                SetClipboardData(13, Some(windows::Win32::Foundation::HANDLE(memory.0))).map(|_| ())
            });
            let close = CloseClipboard();
            Ok((write.is_ok(), write.and(close)))
        })();
        match result {
            Ok((true, result)) => result,
            Ok((false, result)) => {
                global_free(memory)?;
                result
            }
            Err(error) => {
                let opener = clipboard_opener_identity();
                match global_free(memory) {
                    Ok(()) => Err(windows::core::Error::new(
                        error.code(),
                        format!("clipboard failed: {error}; opener {opener}; cleanup succeeded"),
                    )),
                    Err(cleanup) => Err(windows::core::Error::new(
                        error.code(),
                        format!(
                            "clipboard failed: {error}; opener {opener}; cleanup failed: {cleanup}"
                        ),
                    )),
                }
            }
        }
    }
}

pub(super) fn drawn_label(kind: RowKind, number: usize, raw: &str) -> String {
    let marker = match kind {
        RowKind::Context => " ",
        RowKind::Delete => "-",
        RowKind::Insert => "+",
    };
    // The span includes the source line terminator. DirectWrite breaks on it, so each row used two line heights.
    let line = raw.trim_end_matches(['\r', '\n']);
    format!("{number} {marker} {line}")
}

pub(super) fn unsupported() -> windows::core::Error {
    windows::core::Error::new(
        windows::core::HRESULT(0x80004005u32 as i32),
        "native text operation unsupported",
    )
}

#[cfg(test)]
pub(super) fn native_word_boundaries(text: &str) -> windows::core::Result<Rc<[usize]>> {
    let snapshot = TextSnapshot::new(text.to_owned());
    let utf16 = snapshot.utf16();
    if utf16.is_empty() {
        return Ok(Rc::from([0]));
    }

    let module = unsafe { LoadLibraryExW(w!("Msftedit.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)? };
    let hwnd = match unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            MSFTEDIT_CLASS,
            w!(""),
            WS_POPUP | WINDOW_STYLE(ES_MULTILINE as u32),
            0,
            0,
            1,
            1,
            None,
            None,
            Some(HINSTANCE(module.0)),
            None,
        )
    } {
        Ok(hwnd) => hwnd,
        Err(error) => {
            unsafe {
                let _ = FreeLibrary(module);
            }
            return Err(error);
        }
    };

    let result = (|| {
        let mut raw_ole: *mut c_void = std::ptr::null_mut();
        let message = unsafe {
            SendMessageW(
                hwnd,
                EM_GETOLEINTERFACE,
                None,
                Some(LPARAM((&mut raw_ole as *mut *mut c_void) as isize)),
            )
        };
        if message.0 == 0 || raw_ole.is_null() {
            return Err(invalid_text("RichEdit EM_GETOLEINTERFACE failed"));
        }
        let ole = unsafe { IRichEditOle::from_raw(raw_ole) };
        let document: ITextDocument = ole.cast()?;
        let mut lexical_starts = Vec::new();

        let mut process_span = |utf8_start: usize,
                                utf8_end: usize,
                                utf16_start: usize,
                                utf16_end: usize|
         -> windows::core::Result<()> {
            let span = utf16
                .get(utf16_start..utf16_end)
                .ok_or_else(|| invalid_text("RichEdit Word span exceeded source UTF-16"))?;
            let span_length = i32::try_from(span.len()).map_err(|error| {
                invalid_text(format!("RichEdit Word span length overflow: {error}"))
            })?;
            let current = unsafe { document.Range(0, 0)? };
            let current_length = unsafe { current.GetStoryLength()? };
            if current_length < 0 {
                return Err(invalid_text("RichEdit returned a negative story length"));
            }
            let target = unsafe { document.Range(0, current_length)? };
            let bstr = BSTR::from_wide(span);
            unsafe { target.SetText(&bstr)? };
            let expected_length = span_length
                .checked_add(1)
                .ok_or_else(|| invalid_text("RichEdit Word story length overflow"))?;
            let actual_length = unsafe { document.Range(0, 0)?.GetStoryLength()? };
            if actual_length != expected_length {
                return Err(invalid_text(format!(
                    "RichEdit TOM SetText story length mismatch: expected {} including the terminal story marker, got {}",
                    expected_length, actual_length
                )));
            }
            let actual_text = unsafe { document.Range(0, span_length)?.GetText()? };
            if &*actual_text != span {
                return Err(invalid_text(
                    "RichEdit TOM SetText text did not match the original counted UTF-16 span",
                ));
            }

            let mut local_start = 0usize;
            while local_start < span.len() {
                let cp = i32::try_from(local_start).map_err(|error| {
                    invalid_text(format!("RichEdit Word range start overflow: {error}"))
                })?;
                let range = unsafe { document.Range(cp, cp)? };
                let movement = unsafe { range.Move(tomWord.0, 1)? };
                if movement <= 0 {
                    return Err(invalid_text(
                        "RichEdit TOM Word movement made no forward progress",
                    ));
                }
                let raw_start = cp;
                let raw_end = unsafe { range.GetStart()? };
                if raw_start < 0 || raw_end < 0 {
                    return Err(invalid_text("RichEdit returned a negative Word range"));
                }
                let raw_start = usize::try_from(raw_start).map_err(|error| {
                    invalid_text(format!("RichEdit Word start overflow: {error}"))
                })?;
                let raw_end = usize::try_from(raw_end).map_err(|error| {
                    invalid_text(format!("RichEdit Word end overflow: {error}"))
                })?;
                if raw_start != local_start || raw_end <= raw_start || raw_end > span.len() {
                    return Err(invalid_text(
                        "RichEdit TOM Word ranges were not contiguous and in bounds",
                    ));
                }
                let absolute_start = utf16_start
                    .checked_add(raw_start)
                    .ok_or_else(|| invalid_text("RichEdit Word start offset overflow"))?;
                let absolute_end = utf16_start
                    .checked_add(raw_end)
                    .ok_or_else(|| invalid_text("RichEdit Word end offset overflow"))?;
                if absolute_end > utf16_end {
                    return Err(invalid_text("RichEdit Word range crossed its source span"));
                }
                let start = snapshot
                    .to_utf8(Utf16Offset(absolute_start))
                    .map_err(|error| {
                        invalid_text(format!(
                            "RichEdit Word start was not a scalar boundary: {error}"
                        ))
                    })?
                    .0;
                let end = snapshot
                    .to_utf8(Utf16Offset(absolute_end))
                    .map_err(|error| {
                        invalid_text(format!(
                            "RichEdit Word end was not a scalar boundary: {error}"
                        ))
                    })?
                    .0;
                if start < utf8_start || end > utf8_end || end <= start {
                    return Err(invalid_text(
                        "RichEdit Word UTF-8 range was outside its source span",
                    ));
                }
                let source = text.get(start..end).ok_or_else(|| {
                    invalid_text("RichEdit Word UTF-8 range was not a source boundary")
                })?;
                if source.chars().any(char::is_alphanumeric) {
                    lexical_starts.push(start);
                }
                local_start = raw_end;
            }
            Ok(())
        };

        let mut span_utf8_start = 0usize;
        let mut span_utf16_start = 0usize;
        for (position, character) in text.char_indices() {
            if !matches!(character, '\0' | '\n' | '\r') {
                continue;
            }
            let span_utf8_end = position;
            let span_utf16_end = snapshot
                .to_utf16(Utf8Offset(position))
                .map_err(|error| {
                    invalid_text(format!("RichEdit span boundary was invalid: {error}"))
                })?
                .0;
            if span_utf8_start < span_utf8_end {
                process_span(
                    span_utf8_start,
                    span_utf8_end,
                    span_utf16_start,
                    span_utf16_end,
                )?;
            }
            span_utf8_start = position
                .checked_add(character.len_utf8())
                .ok_or_else(|| invalid_text("RichEdit separator offset overflow"))?;
            span_utf16_start = span_utf16_end
                .checked_add(character.len_utf16())
                .ok_or_else(|| invalid_text("RichEdit separator UTF-16 offset overflow"))?;
        }
        if span_utf8_start < text.len() {
            process_span(span_utf8_start, text.len(), span_utf16_start, utf16.len())?;
        }

        let mut boundaries = vec![0];
        for start in lexical_starts.into_iter().skip(1) {
            if boundaries.last().copied() != Some(start) {
                boundaries.push(start);
            }
        }
        if boundaries.last().copied() != Some(text.len()) {
            boundaries.push(text.len());
        }
        Ok(Rc::from(boundaries))
    })();

    let destroy = unsafe { DestroyWindow(hwnd) };
    match destroy {
        Err(destroy_error) => match result {
            Ok(_) => Err(windows::core::Error::new(
                destroy_error.code(),
                format!(
                    "RichEdit Word cleanup failed: DestroyWindow failed: {destroy_error}; \
                     Msftedit.dll remains loaded because the HWND was not destroyed"
                ),
            )),
            Err(error) => Err(windows::core::Error::new(
                error.code(),
                format!(
                    "{error}; cleanup failed: DestroyWindow failed: {destroy_error}; \
                     Msftedit.dll remains loaded because the HWND was not destroyed"
                ),
            )),
        },
        Ok(()) => match (result, unsafe { FreeLibrary(module) }) {
            (Ok(boundaries), Ok(())) => Ok(boundaries),
            (Err(error), Ok(())) => Err(error),
            (Err(error), Err(cleanup)) => Err(windows::core::Error::new(
                error.code(),
                format!("{error}; cleanup failed: FreeLibrary failed: {cleanup}"),
            )),
            (Ok(_), Err(error)) => Err(error),
        },
    }
}

pub(super) fn native_line_boundaries(
    document: &str,
    runs: &[(usize, &IDWriteTextLayout, &TextSnapshot)],
) -> windows::core::Result<Vec<usize>> {
    if document.is_empty() {
        if !runs.is_empty() {
            return Err(invalid_text(
                "native line layouts were supplied for an empty document",
            ));
        }
        return Ok(vec![0]);
    }
    if runs.is_empty() {
        return Err(invalid_text(
            "native line layouts were not published for a non-empty document",
        ));
    }
    let mut boundaries = vec![0];
    for (start, layout, snapshot) in runs {
        let label = snapshot.text();
        let end = start
            .checked_add(label.len())
            .ok_or_else(|| invalid_text("native line layout offset overflowed"))?;
        if document.get(*start..end) != Some(label) {
            return Err(invalid_text(
                "native line layout text does not match its document range",
            ));
        }
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: Metrics output is this stack struct for the caller's owned layout.
        unsafe { layout.GetMetrics(&mut metrics)? };
        let count = usize::try_from(metrics.lineCount)
            .map_err(|error| invalid_text(format!("invalid native layout line count: {error}")))?;
        if count == 0 {
            return Err(invalid_text(
                "native layout reported no lines for document text",
            ));
        }
        let mut lines = vec![DWRITE_LINE_METRICS::default(); count];
        let mut actual = 0u32;
        // SAFETY: The buffer length equals the measured line count.
        unsafe { layout.GetLineMetrics(Some(&mut lines), &mut actual)? };
        if actual as usize != count {
            return Err(invalid_text(
                "native line metric count did not match GetMetrics",
            ));
        }
        let mut utf16_end = 0usize;
        for (line_index, line) in lines.iter().enumerate() {
            utf16_end = utf16_end
                .checked_add(line.length as usize)
                .ok_or_else(|| invalid_text("native line length overflowed"))?;
            let label_end = snapshot
                .to_utf8(Utf16Offset(utf16_end))
                .map_err(|error| invalid_text(error.to_string()))?
                .0;
            let mut document_end = start
                .checked_add(label_end)
                .ok_or_else(|| invalid_text("native line document offset overflowed"))?;
            if line_index + 1 == count && document.as_bytes().get(document_end) == Some(&b'\n') {
                document_end += 1;
            }
            if boundaries.last().copied() != Some(document_end) {
                boundaries.push(document_end);
            }
        }
    }
    if boundaries.last().copied() != Some(document.len()) {
        return Err(invalid_text(
            "native line metrics did not cover the document",
        ));
    }
    Ok(boundaries)
}

#[cfg(test)]
pub(super) fn moved_text_boundary(
    boundaries: &[usize],
    position: usize,
    count: i32,
) -> windows::core::Result<(usize, i32)> {
    if count == 0 || boundaries.len() == 1 {
        return Ok((position, 0));
    }
    let rank = if count > 0 {
        boundaries
            .partition_point(|boundary| *boundary <= position)
            .saturating_sub(1)
    } else {
        boundaries.partition_point(|boundary| *boundary < position)
    };
    let requested = usize::try_from(count.unsigned_abs())
        .map_err(|error| invalid_text(format!("invalid native text movement count: {error}")))?;
    let target = if count > 0 {
        rank.saturating_add(requested).min(boundaries.len() - 1)
    } else {
        rank.saturating_sub(requested)
    };
    let moved = i32::try_from(rank.abs_diff(target))
        .map_err(|error| invalid_text(format!("native text movement count overflow: {error}")))?;
    Ok((boundaries[target], if count < 0 { -moved } else { moved }))
}

use super::*;

impl State {
    pub(super) fn paint(&self) -> windows::core::Result<()> {
        // SAFETY: Pane and COM interfaces belong to this STA. Paint/rectangle buffers live through their calls.
        unsafe {
            let mut paint = PAINTSTRUCT::default();
            BeginPaint(self.pane, &mut paint);
            let result = self.draw_rows();
            let _ = EndPaint(self.pane, &paint);
            if result? {
                // EndPaint validates this frame's update region. Invalidate only
                // afterwards, with no COM slot borrow held, for the next WM_PAINT.
                InvalidateRect(Some(self.pane), None, false).ok()?;
            }
            Ok(())
        }
    }

    pub(super) fn render_failure(
        &self,
        stage: &'static str,
        error: windows::core::Error,
    ) -> windows::core::Result<bool> {
        self.target.borrow_mut().take();
        self.measured_paint.replace(None);
        self.layouts.replace(Rc::default());
        // Microsoft documents this precise HRESULT as requiring a new target.
        // A failed newly-created frame is not a successful recovery: do not
        // self-invalidate forever. A successful EndDraw re-arms this lifecycle.
        if error.code() == windows::Win32::Foundation::D2DERR_RECREATE_TARGET {
            if self.recreating.replace(true) {
                return Err(windows::core::Error::new(
                    error.code(),
                    format!("native Direct2D {stage}: recreated frame failed: {error}"),
                ));
            }
            (self.diagnostic)(&format!(
                "native Direct2D {stage}: D2DERR_RECREATE_TARGET (0x8899000C); target discarded; repaint scheduled"
            )).map_err(|message| windows::core::Error::new(
                windows::Win32::Foundation::E_FAIL,
                format!("native renderer diagnostic failed: {message}"),
            ))?;
            return Ok(true);
        }
        Err(windows::core::Error::new(
            error.code(),
            format!("native Direct2D {stage}: {error}"),
        ))
    }

    pub(super) fn observe_successful_live_presentation(&self) -> windows::core::Result<()> {
        if self.live.is_none() {
            return Ok(());
        }
        let observation = {
            let visible = self.visible.lock().map_err(|error| {
                invalid_text(format!("native presented snapshot read failed: {error}"))
            })?;
            let key = (visible.generation, visible.presentation);
            (key.0 != 0 && key.1 != 0 && self.reported_live_presentation.get() != Some(key))
                .then_some((
                    key,
                    visible.text.len(),
                    visible.split,
                    visible.scroll_y,
                    visible.range,
                ))
        };
        let Some(((generation, presentation), document_chars, split, scroll_y, range)) =
            observation
        else {
            return Ok(());
        };
        let active = self.live_active.borrow().clone();
        let source = self.live_source_identity.borrow().clone();
        let detail = format!(
            " active={} source={source:?} bodyConfirmed={}",
            live_identity_label(active.as_ref()),
            self.live_confirmed_source_body(),
        );
        emit_live_observe(
            &self.diagnostic,
            LiveObserve {
                stage: "presented",
                hwnd: self.pane,
                command_id: None,
                generation,
                presentation,
                document_chars,
                split,
                scroll_y,
                range,
                dest_start: None,
                detail: Some(&detail),
            },
        )?;
        self.reported_live_presentation
            .set(Some((generation, presentation)));
        Ok(())
    }

    pub(super) fn draw_rows(&self) -> windows::core::Result<bool> {
        // SAFETY: UI-thread-only rendering uses owned UTF16 buffers, COM objects and a live pane HWND.
        unsafe {
            let mut rect = RECT::default();
            GetClientRect(self.pane, &mut rect)?;
            let width = rect.right.max(1) as u32;
            let height = rect.bottom.max(1) as u32;
            // GetClientRect is physical pixels. DrawTextLayout uses DIPs.
            // At 120 DPI, pixel width/2 drawn as a DIP landed at x=578, not 461.
            let dip_from_px = 96.0 / self.dpi_y.get() as f32;
            let width_dip = width as f32 * 96.0 / self.dpi_x.get() as f32;
            let height_dip = height as f32 * dip_from_px;
            #[cfg(test)]
            let test_target = self.test_render_target.borrow().clone();
            #[cfg(test)]
            let using_test_target = test_target.is_some();
            #[cfg(not(test))]
            let using_test_target = false;
            let mut slot = self.target.borrow_mut();
            if !using_test_target && slot.is_none() {
                self.measured_paint.replace(None);
                *slot = Some(self.draw.CreateHwndRenderTarget(
                    &native_hwnd_render_target_properties(),
                    &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                        hwnd: self.pane,
                        pixelSize: D2D_SIZE_U { width, height },
                        presentOptions:
                            windows::Win32::Graphics::Direct2D::D2D1_PRESENT_OPTIONS_RETAIN_CONTENTS,
                    },
                )?);
            }
            let target: ID2D1RenderTarget = {
                #[cfg(test)]
                if let Some(target) = test_target {
                    target
                } else {
                    let Some(target) = slot.as_ref() else {
                        return Err(windows::core::Error::new(
                            windows::core::HRESULT(0x80004005u32 as i32),
                            "native render target initialization returned no target",
                        ));
                    };
                    target.cast()?
                }
                #[cfg(not(test))]
                {
                    let Some(target) = slot.as_ref() else {
                        return Err(windows::core::Error::new(
                            windows::core::HRESULT(0x80004005u32 as i32),
                            "native render target initialization returned no target",
                        ));
                    };
                    target.cast()?
                }
            };
            let resize_result = if using_test_target {
                Ok(())
            } else {
                let Some(target) = slot.as_ref() else {
                    return Err(windows::core::Error::new(
                        windows::core::HRESULT(0x80004005u32 as i32),
                        "native render target initialization returned no target",
                    ));
                };
                target.Resize(&D2D_SIZE_U { width, height })
            };
            #[cfg(test)]
            let resize_result = resize_result.and_then(|()| {
                if using_test_target {
                    Ok(())
                } else {
                    self.resize_fault
                        .take()
                        .map_or(Ok(()), |code| Err(windows::core::Error::from(code)))
                }
            });
            if let Err(error) = resize_result {
                drop(slot);
                return self.render_failure("Resize", error);
            }
            target.SetDpi(self.dpi_x.get() as f32, self.dpi_y.get() as f32);
            let palette = self.theme.get().palette();
            let native_color = |value: windows::Win32::Foundation::COLORREF| {
                color(
                    (value.0 & 0xff) as f32 / 255.0,
                    ((value.0 >> 8) & 0xff) as f32 / 255.0,
                    ((value.0 >> 16) & 0xff) as f32 / 255.0,
                )
            };
            let brush = target.CreateSolidColorBrush(&native_color(palette.foreground), None)?;
            target.BeginDraw();
            target.Clear(Some(&native_color(palette.background)));
            let mut measurement = None;
            let draw_result = (|| -> windows::core::Result<bool> {
                let key = PaintKey {
                    presentation: self.presentation.get(),
                    owner: self.document_owner(),
                    generation: self.live_generation.get(),
                    selected: self.selected.get(),
                    split: self.split.get(),
                    all_lines: self.all_lines.get(),
                    show_whitespace: self.show_whitespace.get(),
                    width,
                    height,
                    dpi: (self.dpi_x.get(), self.dpi_y.get()),
                    theme: self.theme.get(),
                    inline_revision: self.review.inline_revision.get(),
                };
                let cached = self.measured_paint.borrow().clone().filter(|paint| {
                    let mut previous = paint.key.clone();
                    previous.height = key.height;
                    previous == key && paint.rows.len() == self.layouts.borrow().len()
                });
                if let Some(mut paint) = cached {
                    if paint.key.height != height {
                        self.overview.borrow_mut().bottom = (height_dip
                            - diff_layout::OVERVIEW_BOTTOM)
                            .max(diff_layout::OVERVIEW_TOP);
                        let resized = Rc::make_mut(&mut paint);
                        resized.key.height = height;
                        resized.overview = self.overview_bitmap(&target, height_dip)?;
                        self.page_height.set(height as i32);
                        self.scroll_y
                            .set(self.scroll_y.get().clamp(0, self.max_scroll()));
                    }
                    self.measured_paint.replace(Some(paint));
                    let offset = self.scroll_y.get() as f32 * dip_from_px;
                    let visible_range = self.measured_paint.borrow().as_ref().and_then(|paint| {
                        viewport_visible_range(&paint.rows, &paint.layouts, offset, height_dip)
                    });
                    let mut snapshot = self.visible.lock().map_err(|error| {
                        windows::core::Error::new(
                            windows::core::HRESULT(0x80004005u32 as i32),
                            format!("native cache visible snapshot update failed: {error}"),
                        )
                    })?;
                    snapshot.range = visible_range;
                    snapshot.scroll_y = self.scroll_y.get();
                    snapshot.content_height = self.content_height.get();
                    snapshot.page_height = self.page_height.get();
                    snapshot.line_height = self.line_height.get();
                    drop(snapshot);
                    return self.draw_measured_viewport(&target, width_dip, height_dip);
                }
                let previous = self.measured_paint.borrow().clone();
                self.measured_paint.replace(None);
                let measured_at = std::time::Instant::now();
                let Some(file) = self.measurement_file(previous.as_deref()) else {
                    self.overview.replace(Overview::default());
                    self.fold_bounds.borrow_mut().clear();
                    self.layouts.replace(Rc::default());
                    let text: Vec<u16> = "No changed files".encode_utf16().collect();
                    let layout =
                        self.create_text_layout(&text, &self.format, width_dip, height_dip)?;
                    target.DrawTextLayout(
                        Vector2 { X: 0.0, Y: 0.0 },
                        &layout,
                        &brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                    let text = "No changed files".to_owned();
                    let snapshot = TextSnapshot::new(text.clone());
                    let lines = native_line_boundaries(&text, &[(0, &layout, &snapshot)])?;
                    self.publish_visible(
                        text,
                        Some((0, "No changed files".len())),
                        Vec::new(),
                        1.0 / dip_from_px,
                        height as i32,
                        lines,
                    )?;
                    return Ok(false);
                };
                if let Some(notice) = file.notice.as_ref() {
                    let retain_confirmed = self.live_loading.get()
                        && self.live_same_presented_file(self.selected.get(), self.selected.get())
                        && self.live_confirmed_source_body();
                    if !retain_confirmed {
                        self.overview.replace(Overview::default());
                        self.fold_bounds.borrow_mut().clear();
                        let layout = self.create_text_layout(
                            &notice.encode_utf16().collect::<Vec<_>>(),
                            &self.format,
                            width_dip,
                            f32::MAX,
                        )?;
                        let mut metrics = Default::default();
                        layout.GetMetrics(&mut metrics)?;
                        self.content_height
                            .set((metrics.height / dip_from_px).ceil() as i32);
                        self.page_height.set(height as i32);
                        let clamped = self.scroll_y.get().clamp(0, self.max_scroll());
                        self.scroll_y.set(clamped);
                        target.DrawTextLayout(
                            Vector2 {
                                X: 0.0,
                                Y: -(self.scroll_y.get() as f32) * dip_from_px,
                            },
                            &layout,
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                        );
                        self.layouts.replace(Rc::default());
                        let snapshot = TextSnapshot::new(notice.clone());
                        let lines = native_line_boundaries(notice, &[(0, &layout, &snapshot)])?;
                        self.publish_visible(
                            notice.clone(),
                            Some((0, notice.len())),
                            Vec::new(),
                            1.0 / dip_from_px,
                            height as i32,
                            lines,
                        )?;
                        return Ok(false);
                    }
                }
                let split = self.split.get();
                let content_width = (width_dip - diff_layout::OVERVIEW_GUTTER).max(1.0);
                let column_width = if split {
                    content_width / 2.0
                } else {
                    content_width
                };
                let offset = self.scroll_y.get() as f32 * dip_from_px;
                let mut y = diff_layout::DOCUMENT_PADDING;
                let fold_format = self.write.CreateTextFormat(
                    w!("Consolas"),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    11.0,
                    w!("en-US"),
                )?;
                let mut document = String::new();
                let mut visible_range: Option<(usize, usize)> = None;
                let mut measured_rows = Vec::new();
                let mut layouts = Vec::new();
                let mut paint_rows = Vec::new();
                let line_text_height;
                let mut fold_bounds = Vec::new();

                let mut changes = Vec::new();

                {
                    let file_index = self.selected.get();
                    let file = file.as_ref();

                    self.record_render_work(|work| {
                        work.tokenizations += 2;
                        work.token_bytes += file.old.text().len() + file.new.text().len();
                    });
                    let word_highlights = diff_layout::word_highlights(file);
                    let mut whitespace_glyphs = Vec::new();
                    if self.show_whitespace.get() {
                        for glyph in ["\u{00b7}", "\u{2192}", "\u{21b5}"] {
                            let layout = self.create_text_layout(
                                &glyph.encode_utf16().collect::<Vec<_>>(),
                                &self.format,
                                f32::MAX,
                                f32::MAX,
                            )?;
                            let mut metrics = DWRITE_TEXT_METRICS::default();
                            layout.GetMetrics(&mut metrics)?;
                            whitespace_glyphs
                                .push((layout, metrics.widthIncludingTrailingWhitespace));
                        }
                    }
                    let old_tokens = diff_layout::tokens(&file.path, file.old.text());
                    let new_tokens = diff_layout::tokens(&file.path, file.new.text());
                    let largest_number = file
                        .rows
                        .iter()
                        .flat_map(|row| [row.old, row.new])
                        .flatten()
                        .map(|span| span.number)
                        .max()
                        .unwrap_or(1);
                    let number_layout = self.create_text_layout(
                        &largest_number
                            .to_string()
                            .encode_utf16()
                            .collect::<Vec<_>>(),
                        &self.format,
                        f32::MAX,
                        f32::MAX,
                    )?;
                    let mut number_metrics = DWRITE_TEXT_METRICS::default();
                    number_layout.GetMetrics(&mut number_metrics)?;
                    line_text_height = number_metrics.height.max(GUTTER_PLUS_SIZE);
                    let gutter_width = number_metrics.widthIncludingTrailingWhitespace
                        + diff_layout::TEXT_PADDING
                        + GUTTER_PLUS_LEFT_RESERVE;
                    let gutter_width = gutter_width.max(if split {
                        diff_layout::SPLIT_GUTTER_WIDTH
                    } else {
                        diff_layout::GUTTER_WIDTH
                    });
                    let space_layout =
                        self.create_text_layout(&[b' ' as u16], &self.format, f32::MAX, f32::MAX)?;
                    let mut space_metrics = DWRITE_TEXT_METRICS::default();
                    space_layout.GetMetrics(&mut space_metrics)?;
                    let visual_rows = self.visual_rows_for(file_index, file);
                    let inline_threads = self.review.inline_threads.borrow().clone();
                    let anchored_threads = crate::inline_comments::anchor_inline_threads(
                        &visual_rows,
                        &inline_threads,
                    );
                    let inline_composer = self.review.composer.borrow().clone();
                    let composer_row_slot = inline_composer.as_ref().map(|comp| {
                        let (side, line) = match &comp.mode {
                            InlineComposerMode::NewRange(r) => (r.side, Some(r.end_line)),
                            InlineComposerMode::Reply {
                                side, anchor_line, ..
                            } => (*side, *anchor_line),
                        };
                        line.and_then(|ln| {
                            crate::inline_comments::find_visual_row_for_line(&visual_rows, side, ln)
                        })
                        .unwrap_or_else(|| visual_rows.len().saturating_sub(1))
                    });
                    let has_inline_cards =
                        !anchored_threads.is_empty() || inline_composer.is_some();
                    let (card_header_fmt, card_body_fmt, card_btn_fmt) = if has_inline_cards {
                        let header_f = self.write.CreateTextFormat(
                            w!("Segoe UI"),
                            None,
                            windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT_SEMI_BOLD,
                            DWRITE_FONT_STYLE_NORMAL,
                            DWRITE_FONT_STRETCH_NORMAL,
                            11.5,
                            w!("en-US"),
                        )?;
                        let body_f = self.write.CreateTextFormat(
                            w!("Segoe UI"),
                            None,
                            DWRITE_FONT_WEIGHT_NORMAL,
                            DWRITE_FONT_STYLE_NORMAL,
                            DWRITE_FONT_STRETCH_NORMAL,
                            12.0,
                            w!("en-US"),
                        )?;
                        let btn_f = self.write.CreateTextFormat(
                            w!("Segoe UI"),
                            None,
                            windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT_SEMI_BOLD,
                            DWRITE_FONT_STYLE_NORMAL,
                            DWRITE_FONT_STRETCH_NORMAL,
                            11.0,
                            w!("en-US"),
                        )?;
                        (Some(header_f), Some(body_f), Some(btn_f))
                    } else {
                        (None, None, None)
                    };
                    let mut inline_hits = Vec::new();
                    let mut inline_edit_rect_doc: Option<(f32, f32, f32, f32)> = None;
                    let card_left = diff_layout::OVERVIEW_GUTTER + 24.0;
                    let card_right = (width_dip - 24.0).max(card_left + 200.0);
                    let card_text_width = (card_right - card_left - 24.0).max(120.0);
                    for (visual_idx, row) in visual_rows.into_iter().enumerate() {
                        if let VisualRow::Fold(range) = row {
                            let label = diff_layout::fold_label(&range);
                            let layout = self.create_text_layout(
                                &label.encode_utf16().collect::<Vec<_>>(),
                                &fold_format,
                                (content_width
                                    - diff_layout::CONTEXT_TEXT_LEFT
                                    - diff_layout::TEXT_PADDING)
                                    .max(1.0),
                                f32::MAX,
                            )?;
                            let mut metrics = DWRITE_TEXT_METRICS::default();
                            layout.GetMetrics(&mut metrics)?;
                            let band_height = diff_layout::CONTEXT_HEIGHT.max(metrics.height);
                            let action = label
                                .find("Expand context")
                                .expect("fold label includes its action");
                            let action_range =
                                windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_RANGE {
                                    startPosition: action as u32,
                                    length: "Expand context".len() as u32,
                                };
                            layout.SetFontFamilyName(w!("Segoe UI"), action_range)?;
                            layout.SetFontSize(10.0, action_range)?;
                            let effect = target.CreateSolidColorBrush(
                                &native_color(self.theme.get().palette().accent),
                                None,
                            )?;
                            layout.SetDrawingEffect(&effect, action_range)?;
                            if !document.is_empty() {
                                document.push('\n');
                            }
                            let start = document.len();
                            document.push_str(&label);
                            if y < offset + height_dip && y + band_height > offset {
                                visible_range =
                                    Some((visible_range.map_or(start, |r| r.0), document.len()));
                            }
                            paint_rows.push(RowPaint {
                                run: layouts.len(),
                                top: y,
                                bottom: y + band_height,
                                kind: RowPaintKind::Fold(fold_bounds.len()),
                            });
                            layouts.push(LayoutRun {
                                changed_words: Vec::new(),
                                layout,
                                text: Rc::new(TextSnapshot::new(label.clone())),
                                start,
                                body: 0,
                                side: true,
                                x: diff_layout::OVERVIEW_GUTTER + diff_layout::CONTEXT_TEXT_LEFT,
                                y: y + (band_height - metrics.height) / 2.0,
                                width: content_width,
                                height: metrics.height,
                                terminator: String::new(),
                                selectable: false,
                            });
                            fold_bounds.push(FoldBounds {
                                file: file_index,
                                range,
                                top: y,
                                bottom: y + band_height,
                            });
                            y += band_height;
                            continue;
                        }
                        let VisualRow::Source { old, new } = row else {
                            unreachable!()
                        };
                        let sides = if split {
                            vec![
                                (
                                    old,
                                    &file.old,
                                    &old_tokens,
                                    diff_layout::OVERVIEW_GUTTER,
                                    false,
                                ),
                                (
                                    new,
                                    &file.new,
                                    &new_tokens,
                                    diff_layout::OVERVIEW_GUTTER + column_width,
                                    true,
                                ),
                            ]
                        } else if new.is_none() {
                            vec![(
                                old,
                                &file.old,
                                &old_tokens,
                                diff_layout::OVERVIEW_GUTTER,
                                false,
                            )]
                        } else {
                            vec![(
                                new,
                                &file.new,
                                &new_tokens,
                                diff_layout::OVERVIEW_GUTTER,
                                true,
                            )]
                        };
                        let mut row_height: f32 = 0.0;
                        let mut prepared = Vec::new();
                        for (span, source, tokens, column_x, side) in sides {
                            if let Some((row_index, span)) = span {
                                let kind = file.rows[row_index].kind;
                                let raw = source.slice(span.start, span.end).unwrap_or("");
                                let label = drawn_label(kind, span.number, raw);
                                if !document.is_empty() {
                                    document.push('\n');
                                }
                                let start = document.len();
                                document.push_str(&label);
                                let body_text = raw.trim_end_matches(['\r', '\n']);
                                let gutter = if split {
                                    gutter_width
                                } else {
                                    gutter_width * 2.0
                                };
                                let x = column_x
                                    + gutter
                                    + diff_layout::SIGN_WIDTH
                                    + diff_layout::TEXT_PADDING;
                                let body_width = (column_width
                                    - gutter
                                    - diff_layout::SIGN_WIDTH
                                    - diff_layout::TEXT_PADDING * 2.0)
                                    .max(1.0);
                                let text: Vec<u16> = body_text.encode_utf16().collect();
                                let layout = self.create_text_layout(
                                    &text,
                                    &self.format,
                                    body_width,
                                    f32::MAX,
                                )?;
                                // CSS tab-size:4, using the actual source font's measured space advance.
                                layout.SetIncrementalTabStop(
                                    space_metrics.widthIncludingTrailingWhitespace * 4.0,
                                )?;
                                let first_token =
                                    tokens.partition_point(|token| token.range.end <= span.start.0);
                                for token in tokens[first_token..].iter().take_while(|token| {
                                    token.range.start < span.start.0 + body_text.len()
                                }) {
                                    let first = token.range.start.max(span.start.0) - span.start.0;
                                    let last = token.range.end.min(span.start.0 + body_text.len())
                                        - span.start.0;
                                    let effect = target.CreateSolidColorBrush(
                                        &native_color(syntax_color(self.theme.get(), token.kind)),
                                        None,
                                    )?;
                                    let position =
                                        u32::try_from(body_text[..first].encode_utf16().count())
                                            .map_err(|e| invalid_text(e.to_string()))?;
                                    let length = u32::try_from(
                                        body_text[first..last].encode_utf16().count(),
                                    )
                                    .map_err(|e| invalid_text(e.to_string()))?;
                                    layout.SetDrawingEffect(
                                        &effect,
                                        windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_RANGE {
                                            startPosition: position,
                                            length,
                                        },
                                    )?;
                                }
                                let mut metrics = Default::default();
                                layout.GetMetrics(&mut metrics)?;
                                let run = LayoutRun {
                                    changed_words: word_highlights[row_index]
                                        .iter()
                                        .map(|range| {
                                            let base = start + label.len() - body_text.len();
                                            base + range.start - span.start.0
                                                ..base + range.end - span.start.0
                                        })
                                        .collect(),

                                    layout: layout.clone(),
                                    text: Rc::new(TextSnapshot::new(label.clone())),
                                    start,
                                    body: label.len() - body_text.len(),
                                    side,
                                    x,
                                    y,
                                    width: body_width,
                                    height: metrics.height,
                                    terminator: raw[body_text.len()..].to_owned(),
                                    selectable: true,
                                };
                                row_height =
                                    row_height.max(metrics.height).max(diff_layout::ROW_HEIGHT);
                                let note_side = if side {
                                    soda_ui_contract::NativeNoteSide::New
                                } else {
                                    soda_ui_contract::NativeNoteSide::Old
                                };
                                prepared.push((
                                    run,
                                    row_index,
                                    kind,
                                    column_x,
                                    note_side,
                                    span.number as u64,
                                ));
                            }
                        }
                        for (run, row_index, kind, column_x, note_side, line_number) in prepared {
                            let whitespace = Self::whitespace_markers(&run, &whitespace_glyphs)?;
                            if kind != RowKind::Context {
                                changes.push(ChangeBand {
                                    row: row_index,
                                    top: y,
                                    bottom: y + row_height,
                                    kind,
                                });
                            }
                            let mut gutters = Vec::new();
                            let numbers = if split {
                                vec![(if run.side { new } else { old }, column_x, gutter_width)]
                            } else {
                                vec![
                                    (old, column_x, gutter_width),
                                    (new, column_x + gutter_width, gutter_width),
                                ]
                            };
                            for (number, left, width) in numbers {
                                if let Some((_, number)) = number {
                                    let number = number
                                        .number
                                        .to_string()
                                        .encode_utf16()
                                        .collect::<Vec<_>>();
                                    let gutter = self.create_text_layout(
                                        &number,
                                        &self.format,
                                        (width - diff_layout::TEXT_PADDING).max(1.0),
                                        row_height,
                                    )?;
                                    gutter.SetTextAlignment(windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_TRAILING)?;
                                    gutters.push((gutter, left, palette.muted));
                                }
                            }
                            if kind != RowKind::Context {
                                let sign = if kind == RowKind::Insert { "+" } else { "-" };
                                let marker = self.create_text_layout(
                                    &sign.encode_utf16().collect::<Vec<_>>(),
                                    &self.format,
                                    diff_layout::SIGN_WIDTH,
                                    row_height,
                                )?;
                                marker.SetTextAlignment(windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_CENTER)?;
                                gutters.push((
                                    marker,
                                    column_x + gutter_width * if split { 1.0 } else { 2.0 },
                                    change_color(self.theme.get(), kind),
                                ));
                            }
                            self.line_height
                                .set((row_height / dip_from_px).ceil() as i32);
                            paint_rows.push(RowPaint {
                                run: layouts.len(),
                                top: y,
                                bottom: y + row_height,
                                kind: RowPaintKind::Source {
                                    kind,
                                    column_x,
                                    column_width,
                                    gutters,
                                    whitespace,
                                    row_index,
                                    side: note_side,
                                    line_number,
                                },
                            });
                            measured_rows.push(RowBounds {
                                file: file_index,
                                side: run.side,
                                row_index,
                                start: run.start,
                                end: run.start + run.text.text().len(),
                                top: y,
                            });
                            if y < offset + height_dip && y + row_height > offset {
                                visible_range = Some((
                                    visible_range.map_or(run.start, |range| range.0),
                                    run.start + run.text.text().len(),
                                ));
                            }
                            layouts.push(run);
                        }
                        y += row_height;

                        if has_inline_cards {
                            let (Some(header_fmt), Some(body_fmt), Some(btn_fmt)) = (
                                card_header_fmt.as_ref(),
                                card_body_fmt.as_ref(),
                                card_btn_fmt.as_ref(),
                            ) else {
                                continue;
                            };
                            for &(slot, thread_idx) in &anchored_threads {
                                if slot != visual_idx {
                                    continue;
                                }
                                let thread = &inline_threads[thread_idx];
                                let header_str = format!(
                                    "{} · {}",
                                    crate::inline_comments::format_thread_anchor(thread),
                                    thread
                                        .messages
                                        .first()
                                        .map(|m| m.actor.as_str())
                                        .unwrap_or("note")
                                );
                                let header_layout = self.create_text_layout(
                                    &header_str.encode_utf16().collect::<Vec<_>>(),
                                    header_fmt,
                                    card_text_width,
                                    24.0,
                                )?;
                                let mut header_metrics = DWRITE_TEXT_METRICS::default();
                                header_layout.GetMetrics(&mut header_metrics)?;
                                let body_str = if thread.messages.len() <= 1 {
                                    thread
                                        .messages
                                        .first()
                                        .map(|m| m.body.clone())
                                        .unwrap_or_default()
                                } else {
                                    thread
                                        .messages
                                        .iter()
                                        .map(|m| format!("{}: {}", m.actor, m.body))
                                        .collect::<Vec<_>>()
                                        .join("\n\n")
                                };
                                let body_layout = self.create_text_layout(
                                    &body_str.encode_utf16().collect::<Vec<_>>(),
                                    body_fmt,
                                    card_text_width,
                                    f32::MAX,
                                )?;
                                let mut body_metrics = DWRITE_TEXT_METRICS::default();
                                body_layout.GetMetrics(&mut body_metrics)?;

                                let card_top = y;
                                let body_top = card_top + 11.0 + header_metrics.height + 5.0;
                                let btn_top = body_top + body_metrics.height + 10.0;
                                let btn_h = 24.0;
                                let card_bottom = btn_top + btn_h + 14.0;

                                let anchor_line = if thread.end_line > 0 {
                                    Some(thread.end_line)
                                } else if thread.start_line > 0 {
                                    Some(thread.start_line)
                                } else {
                                    None
                                };
                                let mut buttons = Vec::new();
                                let mut bx = card_left + 12.0;
                                for (lbl, width_b, danger, action) in [
                                    (
                                        "Reply",
                                        58.0f32,
                                        false,
                                        InlineHitAction::Reply {
                                            thread_id: thread.id.clone(),
                                            side: thread.side,
                                            anchor_line,
                                        },
                                    ),
                                    (
                                        "Resolve",
                                        68.0f32,
                                        false,
                                        InlineHitAction::Resolve(thread.id.clone()),
                                    ),
                                    (
                                        "Delete",
                                        64.0f32,
                                        true,
                                        InlineHitAction::Abandon(thread.id.clone()),
                                    ),
                                ] {
                                    let l = self.create_text_layout(
                                        &lbl.encode_utf16().collect::<Vec<_>>(),
                                        btn_fmt,
                                        width_b,
                                        btn_h,
                                    )?;
                                    l.SetTextAlignment(
                                        windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_CENTER,
                                    )?;
                                    let b_right = bx + width_b;
                                    inline_hits.push(InlineHitTarget {
                                        left: bx,
                                        top: btn_top,
                                        right: b_right,
                                        bottom: btn_top + btn_h,
                                        action,
                                    });
                                    buttons.push(InlineCardButton {
                                        label: l,
                                        left: bx,
                                        top: btn_top,
                                        right: b_right,
                                        bottom: btn_top + btn_h,
                                        primary: false,
                                        danger,
                                    });
                                    bx = b_right + 8.0;
                                }

                                paint_rows.push(RowPaint {
                                    run: usize::MAX,
                                    top: card_top,
                                    bottom: card_bottom,
                                    kind: RowPaintKind::InlineThread {
                                        card_left,
                                        card_right,
                                        header: header_layout,
                                        body: body_layout,
                                        body_top,
                                        buttons,
                                    },
                                });
                                y = card_bottom;
                            }

                            if composer_row_slot == Some(visual_idx) {
                                if let Some(comp) = inline_composer.as_ref() {
                                    let header_layout = self.create_text_layout(
                                        &comp.header.encode_utf16().collect::<Vec<_>>(),
                                        header_fmt,
                                        card_text_width,
                                        24.0,
                                    )?;
                                    let mut header_metrics = DWRITE_TEXT_METRICS::default();
                                    header_layout.GetMetrics(&mut header_metrics)?;
                                    let card_top = y;
                                    let ed_left = card_left + 12.0;
                                    let ed_right = card_right - 12.0;
                                    let ed_top = card_top + 11.0 + header_metrics.height + 6.0;
                                    let ed_bottom = ed_top + 66.0;
                                    let btn_top = ed_bottom + 10.0;
                                    let btn_h = 26.0;
                                    let card_bottom = btn_top + btn_h + 14.0;
                                    inline_edit_rect_doc =
                                        Some((ed_left, ed_top, ed_right, ed_bottom));

                                    let mut buttons = Vec::new();
                                    let submit_w = 138.0f32;
                                    let cancel_w = 88.0f32;
                                    let submit_left = ed_right - submit_w;
                                    let cancel_left = submit_left - 8.0 - cancel_w;
                                    for (lbl, left_b, width_b, primary, action) in [
                                        (
                                            "Cancel  Esc",
                                            cancel_left,
                                            cancel_w,
                                            false,
                                            InlineHitAction::CancelComposer,
                                        ),
                                        (
                                            "Comment  Ctrl+Enter",
                                            submit_left,
                                            submit_w,
                                            true,
                                            InlineHitAction::SubmitComposer,
                                        ),
                                    ] {
                                        let l = self.create_text_layout(
                                            &lbl.encode_utf16().collect::<Vec<_>>(),
                                            btn_fmt,
                                            width_b,
                                            btn_h,
                                        )?;
                                        l.SetTextAlignment(
                                            windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_CENTER,
                                        )?;
                                        let right_b = left_b + width_b;
                                        inline_hits.push(InlineHitTarget {
                                            left: left_b,
                                            top: btn_top,
                                            right: right_b,
                                            bottom: btn_top + btn_h,
                                            action,
                                        });
                                        buttons.push(InlineCardButton {
                                            label: l,
                                            left: left_b,
                                            top: btn_top,
                                            right: right_b,
                                            bottom: btn_top + btn_h,
                                            primary,
                                            danger: false,
                                        });
                                    }
                                    paint_rows.push(RowPaint {
                                        run: usize::MAX,
                                        top: card_top,
                                        bottom: card_bottom,
                                        kind: RowPaintKind::InlineComposer {
                                            card_left,
                                            card_right,
                                            header: header_layout,
                                            edit_rect: (ed_left, ed_top, ed_right, ed_bottom),
                                            buttons,
                                        },
                                    });
                                    y = card_bottom;
                                }
                            }
                        }
                    }
                    self.review.inline_hits.replace(inline_hits);
                    self.review.inline_edit_rect_doc.set(inline_edit_rect_doc);
                }

                let overview = Overview {
                    left: diff_layout::OVERVIEW_LEFT,
                    top: diff_layout::OVERVIEW_TOP,
                    bottom: (height_dip - diff_layout::OVERVIEW_BOTTOM)
                        .max(diff_layout::OVERVIEW_TOP),
                    document_height: y,
                    bands: changes,
                };
                self.overview.replace(overview);
                let overview_bitmap = self.overview_bitmap(&target, height_dip)?;
                self.fold_bounds.replace(fold_bounds);

                let physical_height = (y / dip_from_px).ceil();
                if physical_height >= i32::MAX as f32 {
                    return Err(windows::core::Error::new(
                        windows::core::HRESULT(0x80070057u32 as i32),
                        "native document exceeds the Win32 scrollbar coordinate range",
                    ));
                }
                self.content_height.set(physical_height as i32);
                self.page_height.set(height as i32);
                self.layouts.replace(Rc::new(layouts));
                let retained_layouts = self.layouts.borrow().clone();
                let bodies: Vec<_> = retained_layouts
                    .iter()
                    .map(|run| TextSnapshot::new(run.text.text()[run.body..].to_owned()))
                    .collect();
                let runs: Vec<_> = retained_layouts
                    .iter()
                    .zip(&bodies)
                    .map(|(run, body)| (run.start + run.body, &run.layout, body))
                    .collect();
                self.record_render_work(|work| work.line_queries += runs.len());
                let lines = native_line_boundaries(&document, &runs)?;

                self.publish_visible(
                    document,
                    visible_range,
                    measured_rows,
                    1.0 / dip_from_px,
                    height as i32,
                    lines,
                )?;
                let navigation = {
                    let snapshot = self
                        .visible
                        .lock()
                        .map_err(|error| invalid_text(error.to_string()))?;
                    let mut positions = std::collections::BTreeMap::new();
                    for row in &snapshot.rows {
                        positions
                            .entry((row.file, row.row_index))
                            .or_insert((row.top * snapshot.pixels_per_dip).floor() as i32);
                    }
                    let mut navigation = ChangeNavigation::default();
                    for row in file.change_rows() {
                        navigation.rows.push(row);
                        if let Some(top) = positions.get(&(self.selected.get(), row)) {
                            navigation.positions.push((row, *top));
                        } else if navigation.first_missing.is_none() {
                            navigation.first_missing = Some(row);
                        }
                    }
                    navigation
                };
                let source_bytes = file.old.text().len() + file.new.text().len();
                let document_bytes = self
                    .visible
                    .lock()
                    .map_err(|error| invalid_text(error.to_string()))?
                    .text
                    .len();
                measurement = Some(format!(
                    "native measured presentation: presentation={} files={} runs={} document_bytes={} source_bytes={} elapsed_us={} work={:?}",
                    key.presentation, self.files.borrow().len(), paint_rows.len(),
                    document_bytes,
                    source_bytes, measured_at.elapsed().as_micros(), self.render_work.get(),
                ));
                self.measured_paint.replace(Some(Rc::new(MeasuredPaint {
                    key,
                    rows: paint_rows,
                    line_text_height,
                    overview: overview_bitmap,
                    navigation,
                    layouts: self.layouts.borrow().clone(),
                    file,
                })));
                self.draw_measured_viewport(&target, width_dip, height_dip)
            })();
            let end_result = target.EndDraw(None, None);
            #[cfg(test)]
            let end_result = end_result.and_then(|()| {
                self.end_draw_fault
                    .take()
                    .map_or(Ok(()), |code| Err(windows::core::Error::from(code)))
            });
            if end_result.is_err() {
                self.measured_paint.replace(None);
                self.layouts.replace(Rc::default());
                if !using_test_target {
                    *slot = None;
                }
            }
            drop(slot);
            let confirm_eligible = matches!(&draw_result, Ok(true));
            if draw_result.is_ok() && end_result.is_ok() {
                if confirm_eligible {
                    self.confirm_presented_source_body();
                }
                self.update_scrollbar()?;
            }
            // Do not let a recoverable presentation error hide an earlier
            // layout/publication failure.
            draw_result?;
            if let Err(error) = end_result {
                return self.render_failure("EndDraw", error);
            }
            let remeasured = measurement.is_some();
            if let Some(message) = measurement {
                (self.diagnostic)(&message).map_err(invalid_text)?;
            }
            if self.recreating.replace(false) {
                (self.diagnostic)(
                    "native Direct2D EndDraw: recreated frame presented successfully",
                )
                .map_err(|message| {
                    windows::core::Error::new(
                        windows::Win32::Foundation::E_FAIL,
                        format!("native renderer diagnostic failed: {message}"),
                    )
                })?;
            }
            self.observe_successful_live_presentation()?;
            if self.land_first_change()? {
                return self.draw_rows();
            }
            if remeasured && !self.toolbar.is_invalid() {
                // Re-publish commands after a fresh paint builds measured_paint so
                // change counts and arrows recover when replace_presentation ran
                // without pending_first_change (for example on same-file Refresh).
                self.publish_command_state()?;
            }
            self.sync_inline_edit_position()?;
            Ok(false)
        }
    }

    pub(super) fn whitespace_markers(
        run: &LayoutRun,
        glyphs: &[(IDWriteTextLayout, f32)],
    ) -> windows::core::Result<Vec<(IDWriteTextLayout, Vector2)>> {
        let mut marks = Vec::new();
        if glyphs.is_empty() {
            return Ok(marks);
        }
        let mut position = 0;
        let mut positions = Vec::new();
        for character in run.text.text()[run.body..].chars() {
            match character {
                ' ' => positions.push((position, 0)),
                '\t' => positions.push((position, 1)),
                _ => {}
            }
            position += character.len_utf16();
        }
        if !run.terminator.is_empty() {
            positions.push((position, 2));
        }
        for (position, glyph) in positions {
            let (mut x, mut y) = (0.0, 0.0);
            let mut hit = DWRITE_HIT_TEST_METRICS::default();
            // SAFETY: Offsets count original source UTF-16 units in this retained native layout.
            unsafe {
                run.layout.HitTestTextPosition(
                    u32::try_from(position).map_err(|error| invalid_text(error.to_string()))?,
                    false,
                    &mut x,
                    &mut y,
                    &mut hit,
                )?;
            }
            let (layout, width) = &glyphs[glyph];
            marks.push((
                layout.clone(),
                Vector2 {
                    X: run.x + x + (hit.width - width).max(0.0) / 2.0,
                    Y: run.y + y,
                },
            ));
        }
        Ok(marks)
    }
}

pub(super) fn viewport_visible_range(
    rows: &[RowPaint],
    layouts: &[LayoutRun],
    offset: f32,
    height: f32,
) -> Option<(usize, usize)> {
    let first = rows.partition_point(|row| row.bottom <= offset);
    let end = rows.partition_point(|row| row.top < offset + height);
    if first >= end {
        return None;
    }
    let mut visible_range: Option<(usize, usize)> = None;
    for row in &rows[first..end] {
        let run = &layouts[row.run];
        let start = run.start;
        let end = start + run.text.text().len();
        visible_range = Some((visible_range.map_or(start, |range| range.0), end));
    }
    visible_range
}

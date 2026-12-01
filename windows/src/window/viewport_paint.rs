use super::*;

impl State {
    pub(super) fn record_render_work(&self, update: impl FnOnce(&mut RenderWork)) {
        let mut work = self.render_work.get();
        update(&mut work);
        self.render_work.set(work);
    }

    pub(super) fn create_text_layout(
        &self,
        text: &[u16],
        format: &IDWriteTextFormat,
        width: f32,
        height: f32,
    ) -> windows::core::Result<IDWriteTextLayout> {
        self.record_render_work(|work| work.layouts += 1);
        // SAFETY: DirectWrite copies the text and retains the STA-owned format.
        unsafe { self.write.CreateTextLayout(text, format, width, height) }
    }

    pub(super) fn overview_bitmap(
        &self,
        target: &ID2D1RenderTarget,
        height: f32,
    ) -> windows::core::Result<windows::Win32::Graphics::Direct2D::ID2D1Bitmap> {
        let overview = self.overview.borrow();
        let palette = self.theme.get().palette();
        let native_color = |value: windows::Win32::Foundation::COLORREF| {
            color(
                (value.0 & 0xff) as f32 / 255.0,
                ((value.0 >> 8) & 0xff) as f32 / 255.0,
                ((value.0 >> 16) & 0xff) as f32 / 255.0,
            )
        };
        // SAFETY: The bitmap, brush and render target remain on this owning STA.
        unsafe {
            let bitmap = target.CreateCompatibleRenderTarget(
                Some(&windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F {
                    width: diff_layout::OVERVIEW_WIDTH,
                    height,
                }),
                None,
                None,
                windows::Win32::Graphics::Direct2D::D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE,
            )?;
            let brush = bitmap.CreateSolidColorBrush(&native_color(palette.border), None)?;
            bitmap.BeginDraw();
            bitmap.Clear(Some(&native_color(palette.background)));
            bitmap.FillRectangle(
                &D2D_RECT_F {
                    left: 0.0,
                    right: 1.0,
                    top: overview.top,
                    bottom: overview.bottom,
                },
                &brush,
            );
            for band in &overview.bands {
                let marker = overview.marker(band);
                brush.SetColor(&native_color(change_color(self.theme.get(), band.kind)));
                let (left, right) = if self.split.get() && band.kind == RowKind::Delete {
                    (2.0, 4.0)
                } else if self.split.get() {
                    (4.0, 7.0)
                } else {
                    (2.0, 7.0)
                };
                bitmap.FillRectangle(
                    &D2D_RECT_F {
                        left,
                        right,
                        top: marker.start,
                        bottom: marker.end,
                    },
                    &brush,
                );
            }
            bitmap.EndDraw(None, None)?;
            bitmap.GetBitmap()
        }
    }

    pub(super) fn draw_measured_viewport(
        &self,
        target: &ID2D1RenderTarget,
        width: f32,
        height: f32,
    ) -> windows::core::Result<bool> {
        let paint = self
            .measured_paint
            .borrow()
            .clone()
            .ok_or_else(|| invalid_text("native measured paint is absent"))?;
        let layouts = self.layouts.borrow().clone();
        let offset = self.scroll_y.get() as f32 * 96.0 / self.dpi_y.get() as f32;
        let first = paint.rows.partition_point(|row| row.bottom <= offset);
        let end = paint.rows.partition_point(|row| row.top < offset + height);
        let palette = self.theme.get().palette();
        let native_color = |value: windows::Win32::Foundation::COLORREF| {
            color(
                (value.0 & 0xff) as f32 / 255.0,
                ((value.0 >> 8) & 0xff) as f32 / 255.0,
                ((value.0 >> 16) & 0xff) as f32 / 255.0,
            )
        };
        let selection = self
            .visible
            .lock()
            .map_err(|e| invalid_text(e.to_string()))?
            .selection;
        let find_state = self.find.borrow();
        let show_find = find_state.open && !find_state.matches.is_empty();
        let (find_match_fill, find_active_fill, find_active_stroke) =
            if self.theme.get() == shell::Theme::Dark {
                (
                    D2D1_COLOR_F {
                        r: 0.78,
                        g: 0.56,
                        b: 0.14,
                        a: 0.34,
                    },
                    D2D1_COLOR_F {
                        r: 0.96,
                        g: 0.68,
                        b: 0.16,
                        a: 0.58,
                    },
                    D2D1_COLOR_F {
                        r: 1.0,
                        g: 0.82,
                        b: 0.34,
                        a: 0.95,
                    },
                )
            } else {
                (
                    D2D1_COLOR_F {
                        r: 0.96,
                        g: 0.80,
                        b: 0.20,
                        a: 0.42,
                    },
                    D2D1_COLOR_F {
                        r: 0.98,
                        g: 0.58,
                        b: 0.10,
                        a: 0.55,
                    },
                    D2D1_COLOR_F {
                        r: 0.80,
                        g: 0.40,
                        b: 0.04,
                        a: 0.95,
                    },
                )
            };
        let mut range: Option<(usize, usize)> = None;
        // SAFETY: The cache and its effects belong to this live STA render target.
        // No accessibility snapshot lock spans a native layout or drawing call.
        unsafe {
            let brush = target.CreateSolidColorBrush(&native_color(palette.foreground), None)?;
            brush.SetColor(&native_color(palette.surface));
            target.FillRectangle(
                &D2D_RECT_F {
                    left: 0.0,
                    right: diff_layout::OVERVIEW_GUTTER,
                    top: 0.0,
                    bottom: height,
                },
                &brush,
            );
            brush.SetColor(&native_color(palette.border));
            target.FillRectangle(
                &D2D_RECT_F {
                    left: diff_layout::OVERVIEW_GUTTER - 1.0,
                    right: diff_layout::OVERVIEW_GUTTER,
                    top: 0.0,
                    bottom: height,
                },
                &brush,
            );
            for row in &paint.rows[first..end] {
                match &row.kind {
                    RowPaintKind::InlineThread {
                        card_left,
                        card_right,
                        header,
                        body,
                        body_top,
                        buttons,
                    } => {
                        let card_rect = D2D_RECT_F {
                            left: *card_left,
                            right: *card_right,
                            top: row.top + 4.0 - offset,
                            bottom: row.bottom - 4.0 - offset,
                        };
                        let rounded = windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT {
                            rect: card_rect,
                            radiusX: 6.0,
                            radiusY: 6.0,
                        };
                        let card_bg = if self.theme.get() == shell::Theme::Dark {
                            shell::rgb(21, 28, 42)
                        } else {
                            shell::rgb(255, 251, 245)
                        };
                        let accent_amber = if self.theme.get() == shell::Theme::Dark {
                            shell::rgb(240, 163, 94)
                        } else {
                            shell::rgb(217, 119, 6)
                        };
                        brush.SetColor(&native_color(card_bg));
                        target.FillRoundedRectangle(&rounded, &brush);
                        brush.SetColor(&native_color(palette.border));
                        target.DrawRoundedRectangle(&rounded, &brush, 1.0, None);
                        brush.SetColor(&native_color(accent_amber));
                        target.FillRectangle(
                            &D2D_RECT_F {
                                left: card_rect.left,
                                right: card_rect.left + 3.0,
                                top: card_rect.top + 3.0,
                                bottom: card_rect.bottom - 3.0,
                            },
                            &brush,
                        );
                        brush.SetColor(&native_color(accent_amber));
                        target.DrawTextLayout(
                            Vector2 {
                                X: card_rect.left + 12.0,
                                Y: card_rect.top + 7.0,
                            },
                            header,
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                        );
                        brush.SetColor(&native_color(palette.foreground));
                        target.DrawTextLayout(
                            Vector2 {
                                X: card_rect.left + 12.0,
                                Y: *body_top - offset,
                            },
                            body,
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                        );
                        for btn in buttons {
                            let btn_rect = D2D_RECT_F {
                                left: btn.left,
                                right: btn.right,
                                top: btn.top - offset,
                                bottom: btn.bottom - offset,
                            };
                            let btn_round = windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT {
                                rect: btn_rect,
                                radiusX: 4.0,
                                radiusY: 4.0,
                            };
                            let fill = if btn.primary {
                                palette.accent
                            } else {
                                palette.raised
                            };
                            brush.SetColor(&native_color(fill));
                            target.FillRoundedRectangle(&btn_round, &brush);
                            brush.SetColor(&native_color(if btn.danger {
                                shell::rgb(214, 92, 92)
                            } else {
                                palette.border
                            }));
                            target.DrawRoundedRectangle(&btn_round, &brush, 1.0, None);
                            let fg = if btn.primary {
                                shell::rgb(255, 255, 255)
                            } else if btn.danger {
                                if self.theme.get() == shell::Theme::Dark {
                                    shell::rgb(245, 130, 130)
                                } else {
                                    shell::rgb(185, 28, 28)
                                }
                            } else {
                                palette.foreground
                            };
                            brush.SetColor(&native_color(fg));
                            target.DrawTextLayout(
                                Vector2 {
                                    X: btn_rect.left,
                                    Y: btn_rect.top + 3.0,
                                },
                                &btn.label,
                                &brush,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                            );
                        }
                        continue;
                    }
                    RowPaintKind::InlineComposer {
                        card_left,
                        card_right,
                        header,
                        edit_rect,
                        buttons,
                    } => {
                        let card_rect = D2D_RECT_F {
                            left: *card_left,
                            right: *card_right,
                            top: row.top + 4.0 - offset,
                            bottom: row.bottom - 4.0 - offset,
                        };
                        let rounded = windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT {
                            rect: card_rect,
                            radiusX: 6.0,
                            radiusY: 6.0,
                        };
                        let card_bg = if self.theme.get() == shell::Theme::Dark {
                            shell::rgb(21, 28, 42)
                        } else {
                            shell::rgb(246, 249, 255)
                        };
                        brush.SetColor(&native_color(card_bg));
                        target.FillRoundedRectangle(&rounded, &brush);
                        brush.SetColor(&native_color(palette.accent));
                        target.DrawRoundedRectangle(&rounded, &brush, 1.25, None);
                        target.FillRectangle(
                            &D2D_RECT_F {
                                left: card_rect.left,
                                right: card_rect.left + 3.0,
                                top: card_rect.top + 3.0,
                                bottom: card_rect.bottom - 3.0,
                            },
                            &brush,
                        );
                        brush.SetColor(&native_color(palette.accent));
                        target.DrawTextLayout(
                            Vector2 {
                                X: card_rect.left + 12.0,
                                Y: card_rect.top + 7.0,
                            },
                            header,
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                        );
                        let ed_frame = D2D_RECT_F {
                            left: edit_rect.0 - 1.0,
                            right: edit_rect.2 + 1.0,
                            top: edit_rect.1 - 1.0 - offset,
                            bottom: edit_rect.3 + 1.0 - offset,
                        };
                        brush.SetColor(&native_color(palette.border));
                        target.DrawRectangle(&ed_frame, &brush, 1.0, None);
                        for btn in buttons {
                            let btn_rect = D2D_RECT_F {
                                left: btn.left,
                                right: btn.right,
                                top: btn.top - offset,
                                bottom: btn.bottom - offset,
                            };
                            let btn_round = windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT {
                                rect: btn_rect,
                                radiusX: 4.0,
                                radiusY: 4.0,
                            };
                            let fill = if btn.primary {
                                palette.accent
                            } else {
                                palette.raised
                            };
                            brush.SetColor(&native_color(fill));
                            target.FillRoundedRectangle(&btn_round, &brush);
                            brush.SetColor(&native_color(if btn.primary {
                                palette.accent
                            } else {
                                palette.border
                            }));
                            target.DrawRoundedRectangle(&btn_round, &brush, 1.0, None);
                            brush.SetColor(&native_color(if btn.primary {
                                shell::rgb(255, 255, 255)
                            } else {
                                palette.foreground
                            }));
                            target.DrawTextLayout(
                                Vector2 {
                                    X: btn_rect.left,
                                    Y: btn_rect.top + 3.0,
                                },
                                &btn.label,
                                &brush,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                            );
                        }
                        continue;
                    }
                    _ => {}
                }
                let run = &layouts[row.run];
                let mut foreground = palette.foreground;
                match &row.kind {
                    RowPaintKind::Fold(index) => {
                        brush.SetColor(&native_color(palette.surface));
                        target.FillRectangle(
                            &D2D_RECT_F {
                                left: diff_layout::OVERVIEW_GUTTER,
                                right: width,
                                top: row.top - offset,
                                bottom: row.bottom - offset,
                            },
                            &brush,
                        );
                        foreground = if self.focused_fold.get() == Some(*index) {
                            palette.accent
                        } else if self.focused_fold.get().is_some() {
                            palette.muted
                        } else {
                            palette.faint
                        };
                        brush.SetColor(&native_color(palette.border));
                        for (top, bottom) in
                            [(row.top, row.top + 1.0), (row.bottom - 1.0, row.bottom)]
                        {
                            target.FillRectangle(
                                &D2D_RECT_F {
                                    left: diff_layout::OVERVIEW_GUTTER,
                                    right: width,
                                    top: top - offset,
                                    bottom: bottom - offset,
                                },
                                &brush,
                            );
                        }
                    }
                    RowPaintKind::Source {
                        kind,
                        row_index,
                        column_x,
                        column_width,
                        gutters,
                        whitespace,
                        ..
                    } => {
                        brush.SetColor(&native_color(row_color(self.theme.get(), *kind)));
                        target.FillRectangle(
                            &D2D_RECT_F {
                                left: *column_x,
                                right: column_x + column_width,
                                top: row.top - offset,
                                bottom: row.bottom - offset,
                            },
                            &brush,
                        );
                        brush.SetColor(&native_color(palette.gutter));
                        target.FillRectangle(
                            &D2D_RECT_F {
                                left: *column_x,
                                right: run.x
                                    - diff_layout::TEXT_PADDING
                                    - if *kind == RowKind::Context {
                                        0.0
                                    } else {
                                        diff_layout::SIGN_WIDTH
                                    },
                                top: row.top - offset,
                                bottom: row.bottom - offset,
                            },
                            &brush,
                        );
                        if *kind != RowKind::Context {
                            brush.SetColor(&native_color(change_color(self.theme.get(), *kind)));
                            target.FillRectangle(
                                &D2D_RECT_F {
                                    left: run.x
                                        - diff_layout::TEXT_PADDING
                                        - diff_layout::SIGN_WIDTH,
                                    right: run.x
                                        - diff_layout::TEXT_PADDING
                                        - diff_layout::SIGN_WIDTH
                                        + diff_layout::EDGE_WIDTH,
                                    top: row.top - offset,
                                    bottom: row.bottom - offset,
                                },
                                &brush,
                            );
                        }
                        for (gutter, left, color) in gutters {
                            brush.SetColor(&native_color(*color));
                            target.DrawTextLayout(
                                Vector2 {
                                    X: *left,
                                    Y: row.top - offset,
                                },
                                gutter,
                                &brush,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                            );
                        }
                        brush.SetColor(&native_color(word_color(self.theme.get(), *kind)));
                        for range in &run.changed_words {
                            for hit in run.rectangles(range.start, range.end)? {
                                target.FillRectangle(
                                    &D2D_RECT_F {
                                        left: hit.left.max(run.x),
                                        right: (hit.left + hit.width).min(run.x + run.width),
                                        top: (hit.top - offset).max(0.0),
                                        bottom: (hit.top + hit.height - offset).min(height),
                                    },
                                    &brush,
                                );
                            }
                        }
                        let selected = { selection.filter(|selection| selection.side == run.side) };
                        if let Some(selected) = selected {
                            brush.SetColor(&native_color(palette.selected));
                            for hit in run.rectangles(selected.start, selected.end)? {
                                let rectangle = D2D_RECT_F {
                                    left: hit.left.max(run.x),
                                    right: (hit.left + hit.width).min(run.x + run.width),
                                    top: (hit.top - offset).max(0.0),
                                    bottom: (hit.top + hit.height - offset).min(height),
                                };
                                if rectangle.left < rectangle.right
                                    && rectangle.top < rectangle.bottom
                                {
                                    target.FillRectangle(&rectangle, &brush);
                                }
                            }
                        }
                        if show_find {
                            for &match_index in find_state.row_match_indices(*row_index) {
                                let matched = &find_state.matches[match_index];
                                if !matched.applies_to(*row_index, run.side) {
                                    continue;
                                }
                                let active = find_state.active == Some(match_index);
                                let doc_start = run.start + run.body + matched.body_start;
                                let doc_end = run.start + run.body + matched.body_end;
                                for hit in run.rectangles(doc_start, doc_end)? {
                                    let rectangle = D2D_RECT_F {
                                        left: hit.left.max(run.x),
                                        right: (hit.left + hit.width).min(run.x + run.width),
                                        top: (hit.top - offset).max(0.0),
                                        bottom: (hit.top + hit.height - offset).min(height),
                                    };
                                    if rectangle.left < rectangle.right
                                        && rectangle.top < rectangle.bottom
                                    {
                                        brush.SetColor(if active {
                                            &find_active_fill
                                        } else {
                                            &find_match_fill
                                        });
                                        target.FillRectangle(&rectangle, &brush);
                                        if active {
                                            brush.SetColor(&find_active_stroke);
                                            target.DrawRectangle(&rectangle, &brush, 1.5, None);
                                        }
                                    }
                                }
                            }
                        }
                        brush.SetColor(&native_color(palette.faint));
                        for (layout, origin) in whitespace {
                            target.DrawTextLayout(
                                Vector2 {
                                    X: origin.X,
                                    Y: origin.Y - offset,
                                },
                                layout,
                                &brush,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                            );
                        }
                    }
                    RowPaintKind::InlineThread { .. } | RowPaintKind::InlineComposer { .. } => {
                        unreachable!()
                    }
                }
                brush.SetColor(&native_color(foreground));
                target.DrawTextLayout(
                    Vector2 {
                        X: run.x,
                        Y: run.y - offset,
                    },
                    &run.layout,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                range = Some((
                    range.map_or(run.start, |range| range.0),
                    run.start + run.text.text().len(),
                ));
            }
            if let Some(hover) = self.review.hovered_gutter.get() {
                if self.action_owner().is_some() {
                    let btn_rect = D2D_RECT_F {
                        left: hover.btn_left,
                        right: hover.btn_right,
                        top: hover.btn_top - offset,
                        bottom: hover.btn_bottom - offset,
                    };
                    if btn_rect.bottom > 0.0 && btn_rect.top < height {
                        let rounded = windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT {
                            rect: btn_rect,
                            radiusX: 3.0,
                            radiusY: 3.0,
                        };
                        brush.SetColor(&native_color(palette.accent));
                        target.FillRoundedRectangle(&rounded, &brush);
                        brush.SetColor(&native_color(shell::rgb(255, 255, 255)));
                        let cx = (btn_rect.left + btn_rect.right) * 0.5;
                        let cy = (btn_rect.top + btn_rect.bottom) * 0.5;
                        target.FillRectangle(
                            &D2D_RECT_F {
                                left: cx - 3.0,
                                right: cx + 3.0,
                                top: cy - 0.75,
                                bottom: cy + 0.75,
                            },
                            &brush,
                        );
                        target.FillRectangle(
                            &D2D_RECT_F {
                                left: cx - 0.75,
                                right: cx + 0.75,
                                top: cy - 3.0,
                                bottom: cy + 3.0,
                            },
                            &brush,
                        );
                    }
                }
            }
            if self.split.get() {
                let middle =
                    diff_layout::OVERVIEW_GUTTER + (width - diff_layout::OVERVIEW_GUTTER) / 2.0;
                brush.SetColor(&native_color(palette.border));
                target.FillRectangle(
                    &D2D_RECT_F {
                        left: middle,
                        right: middle + 1.0,
                        top: 0.0,
                        bottom: height,
                    },
                    &brush,
                );
            }
            let overview = self.overview.borrow();
            target.DrawBitmap(
                &paint.overview,
                Some(&D2D_RECT_F {
                    left: overview.left,
                    right: overview.left + diff_layout::OVERVIEW_WIDTH,
                    top: 0.0,
                    bottom: height,
                }),
                1.0,
                windows::Win32::Graphics::Direct2D::D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
            if overview.document_height > 0.0 {
                let track = overview.bottom - overview.top;
                if show_find {
                    brush.SetColor(&find_active_stroke);
                    let mut last_y: Option<i32> = None;
                    for row in &paint.rows {
                        let RowPaintKind::Source { row_index, .. } = row.kind else {
                            continue;
                        };
                        if find_state.row_match_indices(row_index).is_empty() {
                            continue;
                        }
                        let y = overview.top + track * row.top / overview.document_height;
                        let bucket = y.round() as i32;
                        if last_y == Some(bucket) {
                            continue;
                        }
                        last_y = Some(bucket);
                        target.FillRectangle(
                            &D2D_RECT_F {
                                left: overview.left + 1.0,
                                right: overview.left + diff_layout::OVERVIEW_WIDTH - 1.0,
                                top: y.max(overview.top),
                                bottom: (y + 3.0).min(overview.bottom),
                            },
                            &brush,
                        );
                    }
                }
                let top = overview.top + track * offset / overview.document_height;
                let bottom = (top + track * height / overview.document_height).min(overview.bottom);
                brush.SetColor(&native_color(palette.accent));
                target.DrawRectangle(
                    &D2D_RECT_F {
                        left: 4.0,
                        right: diff_layout::OVERVIEW_GUTTER - 4.0,
                        top,
                        bottom,
                    },
                    &brush,
                    1.0,
                    None,
                );
            }
        }
        let current = paint.key.presentation == self.presentation.get()
            && paint.key.owner == self.document_owner()
            && paint.key.generation == self.live_generation.get()
            && paint.key.split == self.split.get()
            && paint.key.all_lines == self.all_lines.get()
            && paint.key.dpi == (self.dpi_x.get(), self.dpi_y.get())
            && paint.key.theme == self.theme.get()
            && Rc::ptr_eq(&layouts, &self.layouts.borrow());
        if current {
            self.visible
                .lock()
                .map_err(|e| invalid_text(e.to_string()))?
                .range = range;
        }
        self.record_render_work(|work| work.painted_rows += end - first);
        Ok(current)
    }
}

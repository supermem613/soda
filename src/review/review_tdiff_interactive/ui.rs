use std::ops::Range;

use ratatui_core::layout::{Constraint, Direction, Layout, Rect};
use ratatui_core::style::{Color, Modifier, Style};
use ratatui_core::terminal::Frame;
use ratatui_core::text::{Line, Span, Text};
use ratatui_widgets::block::Block;
use ratatui_widgets::borders::Borders;
use ratatui_widgets::clear::Clear;
use ratatui_widgets::list::{List, ListItem, ListState};
use ratatui_widgets::paragraph::{Paragraph, Wrap};
use soda_ui_contract::{
    file_title, fold_label, FindMatch, NativeInlineThread, RowKind, SourceLine, SyntaxKind,
    TextFile, Token, VisualRow,
};

use crate::review_file_navigation::ReviewPathTreeFlatRow;
use crate::review_native_session::SourceIdentity;
use crate::review_tdiff::sanitize_terminal_text;

use super::app::{FocusPane, LayoutRegions, TdiffApp, TdiffModal, TdiffTheme};
use super::format_live_status;

struct Palette {
    bg: Color,
    fg: Color,
    dim: Color,
    header_bg: Color,
    header_fg: Color,
    active_border: Color,
    inactive_border: Color,
    selected_bg: Color,
    cursor_bg: Color,
    insert_bg: Color,
    insert_word_bg: Color,
    insert_fg: Color,
    delete_bg: Color,
    delete_word_bg: Color,
    delete_fg: Color,
    fold_bg: Color,
    fold_fg: Color,
    find_bg: Color,
    find_active_bg: Color,
    find_active_fg: Color,
    syntax_keyword: Color,
    syntax_string: Color,
    syntax_number: Color,
    syntax_comment: Color,
    note_bg: Color,
    note_fg: Color,
    error_fg: Color,
    warn_fg: Color,
    ok_fg: Color,
}

impl Palette {
    fn for_theme(theme: TdiffTheme) -> Self {
        match theme {
            TdiffTheme::Dark => Self {
                bg: Color::Reset,
                fg: Color::White,
                dim: Color::DarkGray,
                header_bg: Color::Rgb(28, 34, 46),
                header_fg: Color::Rgb(225, 232, 245),
                active_border: Color::Cyan,
                inactive_border: Color::DarkGray,
                selected_bg: Color::Rgb(46, 86, 138),
                cursor_bg: Color::Rgb(42, 48, 62),
                insert_bg: Color::Rgb(22, 48, 30),
                insert_word_bg: Color::Rgb(42, 98, 58),
                insert_fg: Color::Rgb(115, 224, 140),
                delete_bg: Color::Rgb(58, 24, 28),
                delete_word_bg: Color::Rgb(118, 44, 52),
                delete_fg: Color::Rgb(245, 130, 140),
                fold_bg: Color::Rgb(30, 34, 42),
                fold_fg: Color::Rgb(135, 155, 190),
                find_bg: Color::Rgb(110, 88, 24),
                find_active_bg: Color::Rgb(230, 180, 35),
                find_active_fg: Color::Black,
                syntax_keyword: Color::Rgb(125, 180, 255),
                syntax_string: Color::Rgb(225, 190, 120),
                syntax_number: Color::Rgb(205, 150, 245),
                syntax_comment: Color::Rgb(125, 135, 150),
                note_bg: Color::Rgb(34, 42, 64),
                note_fg: Color::Rgb(190, 215, 255),
                error_fg: Color::Rgb(255, 110, 110),
                warn_fg: Color::Rgb(245, 200, 90),
                ok_fg: Color::Rgb(115, 224, 140),
            },
            TdiffTheme::Light => Self {
                bg: Color::White,
                fg: Color::Black,
                dim: Color::DarkGray,
                header_bg: Color::Rgb(232, 238, 248),
                header_fg: Color::Rgb(25, 35, 50),
                active_border: Color::Blue,
                inactive_border: Color::Gray,
                selected_bg: Color::Rgb(178, 212, 252),
                cursor_bg: Color::Rgb(235, 240, 248),
                insert_bg: Color::Rgb(230, 250, 234),
                insert_word_bg: Color::Rgb(176, 232, 188),
                insert_fg: Color::Rgb(20, 115, 45),
                delete_bg: Color::Rgb(255, 232, 234),
                delete_word_bg: Color::Rgb(245, 180, 186),
                delete_fg: Color::Rgb(175, 30, 45),
                fold_bg: Color::Rgb(238, 242, 248),
                fold_fg: Color::Rgb(70, 90, 120),
                find_bg: Color::Rgb(255, 238, 150),
                find_active_bg: Color::Rgb(255, 185, 45),
                find_active_fg: Color::Black,
                syntax_keyword: Color::Rgb(15, 75, 175),
                syntax_string: Color::Rgb(155, 85, 15),
                syntax_number: Color::Rgb(125, 35, 155),
                syntax_comment: Color::Rgb(105, 115, 125),
                note_bg: Color::Rgb(232, 240, 255),
                note_fg: Color::Rgb(25, 50, 105),
                error_fg: Color::Rgb(190, 25, 35),
                warn_fg: Color::Rgb(165, 105, 0),
                ok_fg: Color::Rgb(20, 125, 50),
            },
        }
    }
}

/// Renders one complete `sd tdiff` frame to any `ratatui` backend (`CrosstermBackend` or `TestBackend`).
pub fn render_app(frame: &mut Frame<'_>, app: &mut TdiffApp) {
    let area = frame.area();
    if area.width == 0 || area.height == 0 {
        return;
    }
    let palette = Palette::for_theme(app.theme);
    let mut regions = LayoutRegions::default();

    let show_bar = app.filter_open || app.find.open;
    let show_threads = app.thread_drawer_open && area.height >= 12;

    let mut constraints = vec![Constraint::Length(1)];
    if show_bar {
        constraints.push(Constraint::Length(1));
    }
    constraints.push(Constraint::Min(3));
    if show_threads {
        constraints.push(Constraint::Length(7));
    }
    constraints.push(Constraint::Length(1));

    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(area);

    let mut slot = 0usize;
    render_top_bar(frame, vertical[slot], app, &palette);
    slot += 1;

    if show_bar {
        render_input_bar(frame, vertical[slot], app, &palette);
        slot += 1;
    }

    let body_area = vertical[slot];
    slot += 1;

    let show_sidebar = app.sidebar_visible && body_area.width >= 60;
    if show_sidebar {
        let sidebar_width = (body_area.width / 3).clamp(24, 38);
        let horizontal = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(sidebar_width), Constraint::Min(20)])
            .split(body_area);
        regions.sidebar = horizontal[0];
        render_sidebar(frame, horizontal[0], app, &palette);
        render_diff_pane(frame, horizontal[1], app, &palette, &mut regions);
    } else {
        render_diff_pane(frame, body_area, app, &palette, &mut regions);
    }

    if show_threads {
        regions.thread_drawer = vertical[slot];
        render_thread_drawer(frame, vertical[slot], app, &palette);
        slot += 1;
    }

    render_status_bar(frame, vertical[slot], app, &palette);
    app.set_regions(regions);

    if let Some(modal) = app.modal.clone() {
        render_modal(frame, area, &modal, &palette);
    }
}

fn render_top_bar(frame: &mut Frame<'_>, area: Rect, app: &TdiffApp, palette: &Palette) {
    let base = Style::default().bg(palette.header_bg).fg(palette.header_fg);
    let mut spans = vec![
        Span::styled(
            " sd tdiff ",
            base.add_modifier(Modifier::BOLD).fg(palette.active_border),
        ),
        Span::styled(
            format!("│ {} ", sanitize_terminal_text(app.source_label())),
            base,
        ),
    ];

    let total_files = app.files().len();
    let position = if total_files == 0 {
        "0/0".to_owned()
    } else {
        format!("{}/{}", app.selected_index() + 1, total_files)
    };
    spans.push(Span::styled(format!("│ {position} files "), base));

    let mode_pill = if app.split { "Split" } else { "Unified" };
    let ctx_pill = if app.all_lines { "All" } else { "Changes" };
    spans.push(Span::styled(
        format!("│ [{mode_pill}] [{ctx_pill}] "),
        base.fg(palette.ok_fg),
    ));

    if app.ignore_whitespace {
        spans.push(Span::styled("[IgnoreWS] ", base.fg(palette.warn_fg)));
    }
    if app.show_whitespace {
        spans.push(Span::styled("[ShowWS] ", base.fg(palette.warn_fg)));
    }

    if let Some(tx) = app.merge_transaction() {
        spans.push(Span::styled(
            format!(
                "│ MERGE {} ({} left) ",
                tx.target_ref, tx.remaining_conflicts
            ),
            base.fg(palette.error_fg).add_modifier(Modifier::BOLD),
        ));
    }

    let open_notes = app.notes_snapshot().open_note_count;
    if open_notes > 0 {
        spans.push(Span::styled(
            format!("│ ● {open_notes} note(s) "),
            base.fg(palette.warn_fg),
        ));
    }

    let live_text = format_live_status(&app.live_snapshot());
    spans.push(Span::styled(
        format!("│ {live_text} "),
        base.fg(palette.dim),
    ));
    spans.push(Span::styled("│ [?] Help ", base.fg(palette.active_border)));

    let bar = Paragraph::new(Line::from(spans)).style(base);
    frame.render_widget(bar, area);
}

fn render_input_bar(frame: &mut Frame<'_>, area: Rect, app: &TdiffApp, palette: &Palette) {
    let base = Style::default().bg(palette.selected_bg).fg(palette.fg);
    let line = if app.filter_open {
        Line::from(vec![
            Span::styled(" Filter files (/): ", base.add_modifier(Modifier::BOLD)),
            Span::styled(sanitize_terminal_text(&app.filter_input), base),
            Span::styled("▌  (Enter keep · Esc clear)", base.fg(palette.dim)),
        ])
    } else {
        let case_badge = if app.find.case_sensitive { "Aa" } else { "aa" };
        let status = app.find.status_text();
        Line::from(vec![
            Span::styled(" Find (Ctrl+F): ", base.add_modifier(Modifier::BOLD)),
            Span::styled(sanitize_terminal_text(&app.find.query), base),
            Span::styled("▌ ", base.fg(palette.active_border)),
            Span::styled(
                format!("[{case_badge}] {status} "),
                base.fg(palette.warn_fg),
            ),
            Span::styled(
                "(Enter/F3 next · Shift+F3 prev · Alt+C case · Esc close)",
                base.fg(palette.dim),
            ),
        ])
    };
    frame.render_widget(Paragraph::new(line).style(base), area);
}

fn render_sidebar(frame: &mut Frame<'_>, area: Rect, app: &TdiffApp, palette: &Palette) {
    let focused = app.focus == FocusPane::Files;
    let border_color = if focused {
        palette.active_border
    } else {
        palette.inactive_border
    };
    let filter_tag = if app.navigation().query().is_empty() {
        String::new()
    } else {
        format!(" [/{}]", sanitize_terminal_text(app.navigation().query()))
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border_color))
        .title(format!(" Files ({}){filter_tag} ", app.files().len()));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let Ok(projection) = app.navigation().project(
        app.tree_records(),
        app.selection(),
        usize::from(inner.height),
    ) else {
        return;
    };

    let mut items = Vec::with_capacity(usize::from(inner.height));
    for row_idx in 0..usize::from(inner.height) {
        let flat_idx = projection.scroll_offset + row_idx;
        let Some(row) = projection.rows.get(flat_idx) else {
            break;
        };
        let is_selected = projection.selected_row == Some(flat_idx);
        let row_style = if is_selected {
            Style::default()
                .bg(palette.selected_bg)
                .fg(palette.fg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().bg(palette.bg).fg(palette.fg)
        };
        let sel_gutter = if is_selected {
            Span::styled(
                "▌",
                row_style
                    .fg(palette.active_border)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(" ", row_style)
        };

        let line = match row {
            ReviewPathTreeFlatRow::Dir {
                depth,
                name,
                expanded,
                file_count,
                ..
            } => {
                let indent = " ".repeat((*depth).min(6) * 2);
                let marker = if *expanded { "▾" } else { "▸" };
                Line::from(vec![
                    sel_gutter,
                    Span::styled(
                        format!("{indent}{marker} {}/ ", sanitize_terminal_text(name)),
                        row_style.fg(palette.active_border),
                    ),
                    Span::styled(format!("({file_count})"), row_style.fg(palette.dim)),
                ])
            }
            ReviewPathTreeFlatRow::File { depth, entry, .. } => {
                let indent = " ".repeat((*depth).min(6) * 2);
                let summary = app
                    .summaries()
                    .iter()
                    .find(|item| item.path == entry.path && item.cl == entry.cl);
                let (badge, badge_color) = match summary {
                    Some(item) if item.conflicted => ("!", palette.error_fg),
                    Some(item) if item.action == "add" => ("+", palette.insert_fg),
                    Some(item) if item.action == "delete" => ("-", palette.delete_fg),
                    _ => ("~", palette.warn_fg),
                };
                let reviewed_mark = if summary.is_some_and(|item| item.reviewed) {
                    "✓ "
                } else {
                    "  "
                };
                let leaf = entry.path.rsplit('/').next().unwrap_or(&entry.path);
                let mut spans = vec![
                    sel_gutter,
                    Span::styled(
                        format!("{indent}{reviewed_mark}"),
                        row_style.fg(palette.ok_fg),
                    ),
                    Span::styled(format!("{badge} "), row_style.fg(badge_color)),
                    Span::styled(sanitize_terminal_text(leaf), row_style),
                ];
                if entry.cl != "default" {
                    spans.push(Span::styled(
                        format!(" [{}]", sanitize_terminal_text(&entry.cl)),
                        row_style.fg(palette.dim),
                    ));
                }
                if let Some(item) = summary {
                    if item.open_notes > 0 {
                        spans.push(Span::styled(
                            format!(" ●{}", item.open_notes),
                            row_style.fg(palette.warn_fg),
                        ));
                    }
                    if item.additions > 0 || item.deletions > 0 {
                        spans.push(Span::styled(
                            format!(" +{}", item.additions),
                            row_style.fg(palette.insert_fg),
                        ));
                        spans.push(Span::styled(
                            format!(" -{}", item.deletions),
                            row_style.fg(palette.delete_fg),
                        ));
                    }
                }
                Line::from(spans)
            }
        };
        items.push(ListItem::new(line).style(row_style));
    }

    frame.render_widget(List::new(items), inner);
}

fn render_diff_pane(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &mut TdiffApp,
    palette: &Palette,
    regions: &mut LayoutRegions,
) {
    let focused = app.focus == FocusPane::Diff;
    let border_color = if focused {
        palette.active_border
    } else {
        palette.inactive_border
    };

    let title = match app.selected_file() {
        Some(file) => {
            let file_title = sanitize_terminal_text(&file_title(file));
            let cl = app
                .selected_identity()
                .map_or("default", |(_, cl)| cl.as_str());
            let reviewed = if app.is_selected_reviewed() {
                " [✓ Reviewed]"
            } else {
                ""
            };
            let conflict = if app.is_selected_conflicted() {
                " [CONFLICT: press M to resolve]"
            } else {
                ""
            };
            format!(" {file_title} [{cl}]{reviewed}{conflict} ")
        }
        None => " No files in review ".to_owned(),
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border_color))
        .title(title);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    regions.diff = area;
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    app.set_last_diff_height(usize::from(inner.height));

    let Some(file) = app.selected_file().cloned() else {
        let empty =
            Paragraph::new("No changed files to display.").style(Style::default().fg(palette.dim));
        frame.render_widget(empty, inner);
        return;
    };

    if let Some(notice) = file.notice.as_deref() {
        let paragraph = Paragraph::new(sanitize_terminal_text(notice))
            .style(Style::default().fg(palette.warn_fg))
            .wrap(Wrap { trim: false });
        frame.render_widget(paragraph, inner);
        return;
    }

    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(1), Constraint::Min(10)])
        .split(inner);
    regions.overview = columns[0];
    let diff_area = columns[1];

    render_overview_lane(frame, columns[0], app, palette);

    let use_split = app.split && diff_area.width >= 72;
    let lines = build_diff_lines(
        app,
        &file,
        diff_area.width,
        diff_area.height,
        use_split,
        palette,
    );
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(palette.bg)),
        diff_area,
    );
}

fn render_overview_lane(frame: &mut Frame<'_>, area: Rect, app: &TdiffApp, palette: &Palette) {
    let height = usize::from(area.height);
    if height == 0 {
        return;
    }
    let overview = app.overview_for_height(area.height);
    let mut cell_kind: Vec<Option<RowKind>> = vec![None; height];
    for band in &overview.bands {
        let range = overview.marker(band);
        let start = (range.start.floor().max(0.0) as usize).min(height - 1);
        let end = (range.end.ceil().max(1.0) as usize).clamp(start + 1, height);
        for slot in &mut cell_kind[start..end] {
            if *slot != Some(RowKind::Insert) {
                *slot = Some(band.kind);
            }
        }
    }

    let total_rows = app.cache().visual_rows.len().max(1);
    let thumb_start = (app.scroll_y * height) / total_rows;
    let thumb_end =
        (((app.scroll_y + height) * height) / total_rows).clamp(thumb_start + 1, height);

    let mut lines = Vec::with_capacity(height);
    for (row, kind) in cell_kind.into_iter().enumerate() {
        let in_thumb = row >= thumb_start && row < thumb_end;
        let (glyph, color) = match kind {
            Some(RowKind::Insert) => (if in_thumb { "█" } else { "▓" }, palette.insert_fg),
            Some(RowKind::Delete) => (if in_thumb { "█" } else { "▓" }, palette.delete_fg),
            _ if in_thumb => ("┃", palette.active_border),
            _ => ("│", palette.dim),
        };
        lines.push(Line::from(Span::styled(glyph, Style::default().fg(color))));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

fn build_diff_lines(
    app: &TdiffApp,
    file: &TextFile,
    width: u16,
    height: u16,
    use_split: bool,
    palette: &Palette,
) -> Vec<Line<'static>> {
    let cache = app.cache();
    let max_lines = usize::from(height);
    let mut out = Vec::with_capacity(max_lines);
    let file_threads: Vec<&NativeInlineThread> = app.selected_file_threads();
    let active_find = app.find.active;

    let ctx = RowRenderCtx {
        app,
        file,
        active_find,
        palette,
    };

    let mut visual_idx = app.scroll_y;
    while out.len() < max_lines && visual_idx < cache.visual_rows.len() {
        let is_cursor = visual_idx == app.cursor_row;
        let visual_row = &cache.visual_rows[visual_idx];
        match visual_row {
            VisualRow::Fold(range) => {
                let label = fold_label(range);
                let style = if is_cursor {
                    Style::default()
                        .bg(palette.selected_bg)
                        .fg(palette.active_border)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().bg(palette.fold_bg).fg(palette.fold_fg)
                };
                out.push(Line::from(Span::styled(
                    pad_to_width(&format!(" ⋯ {label} (Enter/click)"), usize::from(width)),
                    style,
                )));
            }
            VisualRow::Source { old, new } => {
                if use_split {
                    out.push(render_split_row(&ctx, *old, *new, width, is_cursor));
                } else {
                    out.push(render_unified_row(&ctx, *old, *new, width, is_cursor));
                }
            }
        }

        for &(anchor_row, thread_idx) in &cache.inline_anchors {
            if anchor_row == visual_idx && out.len() < max_lines {
                if let Some(thread) = file_threads.get(thread_idx) {
                    let preview = thread
                        .messages
                        .first()
                        .map(|msg| format!("{}: {}", msg.actor, msg.body))
                        .unwrap_or_else(|| "note".to_owned());
                    let card = format!(
                        "   💬 [L{}-L{}] {} ({} msg)",
                        thread.start_line,
                        thread.end_line,
                        sanitize_terminal_text(&preview),
                        thread.messages.len(),
                    );
                    out.push(Line::from(Span::styled(
                        pad_to_width(&card, usize::from(width)),
                        Style::default().bg(palette.note_bg).fg(palette.note_fg),
                    )));
                }
            }
        }

        visual_idx += 1;
    }
    out
}

struct RowRenderCtx<'a> {
    app: &'a TdiffApp,
    file: &'a TextFile,
    active_find: Option<usize>,
    palette: &'a Palette,
}

struct LineStyleCtx<'a> {
    tokens: &'a [Token],
    word_ranges: &'a [Range<usize>],
    find_matches: &'a [(FindMatch, bool)],
    line_bg: Color,
    word_bg: Color,
    palette: &'a Palette,
}

fn render_split_row(
    ctx: &RowRenderCtx<'_>,
    old: Option<(usize, SourceLine)>,
    new: Option<(usize, SourceLine)>,
    total_width: u16,
    is_cursor: bool,
) -> Line<'static> {
    let half = usize::from(total_width.saturating_sub(1)) / 2;
    let right_width = usize::from(total_width).saturating_sub(half + 1);
    let mut spans = Vec::new();
    spans.extend(render_side_cell(ctx, old, false, half, is_cursor));
    spans.push(Span::styled(
        "│",
        Style::default().fg(if is_cursor {
            ctx.palette.active_border
        } else {
            ctx.palette.dim
        }),
    ));
    spans.extend(render_side_cell(ctx, new, true, right_width, is_cursor));
    Line::from(spans)
}

fn render_side_cell(
    ctx: &RowRenderCtx<'_>,
    side_line: Option<(usize, SourceLine)>,
    is_new: bool,
    cell_width: usize,
    is_cursor: bool,
) -> Vec<Span<'static>> {
    let palette = ctx.palette;
    let Some((row_index, line)) = side_line else {
        let bg = if is_cursor {
            palette.cursor_bg
        } else {
            palette.bg
        };
        return vec![Span::styled(
            " ".repeat(cell_width),
            Style::default().bg(bg),
        )];
    };

    let row_kind = ctx
        .app
        .cache()
        .effective_rows
        .get(row_index)
        .map_or(RowKind::Context, |row| row.kind);
    let (sign, line_bg, word_bg, gutter_fg) = match row_kind {
        RowKind::Insert if is_new => (
            "+",
            palette.insert_bg,
            palette.insert_word_bg,
            palette.insert_fg,
        ),
        RowKind::Delete if !is_new => (
            "-",
            palette.delete_bg,
            palette.delete_word_bg,
            palette.delete_fg,
        ),
        _ => (
            " ",
            if is_cursor {
                palette.cursor_bg
            } else {
                palette.bg
            },
            palette.selected_bg,
            palette.dim,
        ),
    };

    let gutter = format!("{:>4} {sign} ", line.number);
    let gutter_len = gutter.chars().count();
    let text_budget = cell_width.saturating_sub(gutter_len);
    let mut spans = vec![Span::styled(
        gutter,
        Style::default().bg(line_bg).fg(if is_cursor {
            palette.active_border
        } else {
            gutter_fg
        }),
    )];

    let snapshot = if is_new { &ctx.file.new } else { &ctx.file.old };
    let tokens = if is_new {
        &ctx.app.cache().new_tokens
    } else {
        &ctx.app.cache().old_tokens
    };
    let word_ranges = ctx
        .app
        .cache()
        .word_highlights
        .get(row_index)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let find_matches = collect_row_find_matches(ctx.app, row_index, is_new, ctx.active_find);
    let style_ctx = LineStyleCtx {
        tokens,
        word_ranges,
        find_matches: &find_matches,
        line_bg,
        word_bg,
        palette,
    };

    spans.extend(compose_styled_line(
        snapshot.text(),
        line,
        &style_ctx,
        ctx.app.show_whitespace,
        ctx.app.scroll_x,
        text_budget,
    ));
    spans
}

fn render_unified_row(
    ctx: &RowRenderCtx<'_>,
    old: Option<(usize, SourceLine)>,
    new: Option<(usize, SourceLine)>,
    total_width: u16,
    is_cursor: bool,
) -> Line<'static> {
    let palette = ctx.palette;
    let (row_index, line, is_new) = match (old, new) {
        (Some((idx, old_line)), None) => (idx, old_line, false),
        (_, Some((idx, new_line))) => (idx, new_line, true),
        (None, None) => return Line::from(""),
    };

    let row_kind = ctx
        .app
        .cache()
        .effective_rows
        .get(row_index)
        .map_or(RowKind::Context, |row| row.kind);
    let (sign, line_bg, word_bg, sign_fg) = match row_kind {
        RowKind::Insert => (
            "+",
            palette.insert_bg,
            palette.insert_word_bg,
            palette.insert_fg,
        ),
        RowKind::Delete => (
            "-",
            palette.delete_bg,
            palette.delete_word_bg,
            palette.delete_fg,
        ),
        RowKind::Context => (
            " ",
            if is_cursor {
                palette.cursor_bg
            } else {
                palette.bg
            },
            palette.selected_bg,
            palette.dim,
        ),
    };

    let old_num = old
        .map(|(_, l)| format!("{:>4}", l.number))
        .unwrap_or_else(|| "    ".to_owned());
    let new_num = new
        .map(|(_, l)| format!("{:>4}", l.number))
        .unwrap_or_else(|| "    ".to_owned());
    let gutter = format!("{old_num} {new_num} {sign} ");
    let gutter_len = gutter.chars().count();
    let text_budget = usize::from(total_width).saturating_sub(gutter_len);

    let mut spans = vec![Span::styled(
        gutter,
        Style::default().bg(line_bg).fg(if is_cursor {
            palette.active_border
        } else {
            sign_fg
        }),
    )];

    let snapshot = if is_new { &ctx.file.new } else { &ctx.file.old };
    let tokens = if is_new {
        &ctx.app.cache().new_tokens
    } else {
        &ctx.app.cache().old_tokens
    };
    let word_ranges = ctx
        .app
        .cache()
        .word_highlights
        .get(row_index)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let find_matches = collect_row_find_matches(ctx.app, row_index, is_new, ctx.active_find);
    let style_ctx = LineStyleCtx {
        tokens,
        word_ranges,
        find_matches: &find_matches,
        line_bg,
        word_bg,
        palette,
    };

    spans.extend(compose_styled_line(
        snapshot.text(),
        line,
        &style_ctx,
        ctx.app.show_whitespace,
        ctx.app.scroll_x,
        text_budget,
    ));
    Line::from(spans)
}

fn collect_row_find_matches(
    app: &TdiffApp,
    row_index: usize,
    is_new: bool,
    active_find: Option<usize>,
) -> Vec<(FindMatch, bool)> {
    app.find
        .row_match_indices(row_index)
        .iter()
        .filter_map(|&idx| {
            let item = *app.find.matches.get(idx)?;
            item.applies_to(row_index, is_new)
                .then_some((item, active_find == Some(idx)))
        })
        .collect()
}

fn compose_styled_line(
    full_text: &str,
    line: SourceLine,
    style_ctx: &LineStyleCtx<'_>,
    show_whitespace: bool,
    scroll_x: usize,
    budget: usize,
) -> Vec<Span<'static>> {
    if budget == 0 {
        return Vec::new();
    }
    let raw = full_text
        .get(line.start.0..line.end.0)
        .unwrap_or("")
        .trim_end_matches(['\r', '\n']);

    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut current_style: Option<Style> = None;
    let mut current_buf = String::new();
    let mut col = 0usize;
    let mut emitted = 0usize;

    let first_tok = style_ctx
        .tokens
        .partition_point(|tok| tok.range.end <= line.start.0);

    for (rel_byte, ch) in raw.char_indices() {
        let abs_byte = line.start.0 + rel_byte;
        let style = style_for_offset(
            abs_byte,
            rel_byte,
            &style_ctx.tokens[first_tok..],
            style_ctx,
        );

        let rendered: String = match ch {
            '\t' => {
                let width = 4 - (col % 4);
                if show_whitespace {
                    let mut s = String::with_capacity(width);
                    s.push('→');
                    for _ in 1..width {
                        s.push(' ');
                    }
                    s
                } else {
                    " ".repeat(width)
                }
            }
            ' ' if show_whitespace => "·".to_owned(),
            c if c.is_control() => "?".to_owned(),
            c => c.to_string(),
        };

        for out_ch in rendered.chars() {
            if col >= scroll_x && emitted < budget {
                if current_style != Some(style) {
                    if !current_buf.is_empty() {
                        if let Some(prev) = current_style {
                            spans.push(Span::styled(std::mem::take(&mut current_buf), prev));
                        }
                    }
                    current_style = Some(style);
                }
                current_buf.push(out_ch);
                emitted += 1;
            }
            col += 1;
        }
        if emitted >= budget {
            break;
        }
    }

    if !current_buf.is_empty() {
        if let Some(prev) = current_style {
            spans.push(Span::styled(current_buf, prev));
        }
    }
    if emitted < budget {
        spans.push(Span::styled(
            " ".repeat(budget - emitted),
            Style::default().bg(style_ctx.line_bg),
        ));
    }
    spans
}

fn style_for_offset(
    abs_byte: usize,
    rel_byte: usize,
    tokens: &[Token],
    ctx: &LineStyleCtx<'_>,
) -> Style {
    for &(matched, is_active) in ctx.find_matches {
        if rel_byte >= matched.body_start && rel_byte < matched.body_end {
            return if is_active {
                Style::default()
                    .bg(ctx.palette.find_active_bg)
                    .fg(ctx.palette.find_active_fg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().bg(ctx.palette.find_bg).fg(ctx.palette.fg)
            };
        }
    }

    let bg = if ctx
        .word_ranges
        .iter()
        .any(|range| abs_byte >= range.start && abs_byte < range.end)
    {
        ctx.word_bg
    } else {
        ctx.line_bg
    };

    let mut fg = ctx.palette.fg;
    for tok in tokens {
        if tok.range.start > abs_byte {
            break;
        }
        if abs_byte < tok.range.end {
            fg = match tok.kind {
                SyntaxKind::Keyword => ctx.palette.syntax_keyword,
                SyntaxKind::String => ctx.palette.syntax_string,
                SyntaxKind::Number => ctx.palette.syntax_number,
                SyntaxKind::Comment => ctx.palette.syntax_comment,
            };
            break;
        }
    }

    Style::default().bg(bg).fg(fg)
}

fn render_thread_drawer(frame: &mut Frame<'_>, area: Rect, app: &TdiffApp, palette: &Palette) {
    let threads = app.selected_file_threads();
    let title = format!(
        " Review Notes ({}) — n new · m reply · y resolve · d abandon · Y export · t hide ",
        threads.len()
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.warn_fg))
        .title(title);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if threads.is_empty() {
        frame.render_widget(
            Paragraph::new("No inline notes on this file. Press n to add one at the cursor line.")
                .style(Style::default().fg(palette.dim)),
            inner,
        );
        return;
    }

    let items: Vec<ListItem<'_>> = threads
        .iter()
        .enumerate()
        .map(|(idx, thread)| {
            let state = if thread.resolved { "CLOSED" } else { "OPEN" };
            let latest = thread
                .messages
                .last()
                .map(|msg| format!("{}: {}", msg.actor, msg.body))
                .unwrap_or_default();
            let line = format!(
                "[{state}] {} L{}-L{} — {}",
                thread.id,
                thread.start_line,
                thread.end_line,
                sanitize_terminal_text(&latest)
            );
            let style = if idx == app.selected_thread {
                Style::default()
                    .bg(palette.selected_bg)
                    .fg(palette.fg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(palette.fg)
            };
            ListItem::new(line).style(style)
        })
        .collect();
    frame.render_widget(List::new(items), inner);
}

fn render_status_bar(frame: &mut Frame<'_>, area: Rect, app: &TdiffApp, palette: &Palette) {
    let base = Style::default().bg(palette.header_bg).fg(palette.header_fg);
    let msg_color = if app.status_is_error {
        palette.error_fg
    } else {
        palette.warn_fg
    };
    let line = Line::from(vec![
        Span::styled(
            format!(" {} ", sanitize_terminal_text(&app.status)),
            base.fg(msg_color),
        ),
        Span::styled(
            "│ j/k files  }/{ hunk  v split  A all  f find  / filter  V review  h src  b blame  a/c/r/K/R/s act  t/n notes  ? help  q quit",
            base.fg(palette.dim),
        ),
    ]);
    frame.render_widget(Paragraph::new(line).style(base), area);
}

fn render_modal(frame: &mut Frame<'_>, area: Rect, modal: &TdiffModal, palette: &Palette) {
    match modal {
        TdiffModal::SourcePicker { items, selected } => {
            let mut rect = centered_rect(area, 76, 65);
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(palette.active_border))
                .title(" Switch Source / History (Enter select · Esc close) ");
            let available = block.inner(rect);

            let mut rows = Vec::new();
            let mut state = ListState::default();
            let mut last_heading = None;
            for (idx, item) in items.iter().enumerate() {
                let heading = match item.identity {
                    SourceIdentity::WorkingSet => "WORKING CHANGES",
                    SourceIdentity::Sidequest { .. } => "SIDEQUESTS",
                    SourceIdentity::History { .. } | SourceIdentity::Unspecified => "HISTORY",
                };
                if last_heading != Some(heading) {
                    rows.push(
                        ListItem::new(heading).style(
                            Style::default()
                                .fg(palette.active_border)
                                .add_modifier(Modifier::BOLD),
                        ),
                    );
                    last_heading = Some(heading);
                }
                if idx == *selected {
                    state.select(Some(rows.len()));
                }
                let label = sanitize_terminal_text(&item.label);
                let detail = sanitize_terminal_text(&item.detail);
                let sidequest = matches!(item.identity, SourceIdentity::Sidequest { .. });
                // Ratatui omits an entire list item if it is taller than the viewport.
                let text = if sidequest && available.height > 1 {
                    Text::from(format!("  {label}\n    {detail}"))
                } else {
                    Text::from(format!("  {label}  [{detail}]"))
                };
                if sidequest && text.width() > usize::from(available.width) {
                    rect.x = area.x;
                    rect.width = area.width;
                }
                rows.push(ListItem::new(text));
            }
            let inner = block.inner(rect);
            frame.render_widget(Clear, rect);
            frame.render_widget(block, rect);
            let list = List::new(rows)
                .style(Style::default().fg(palette.fg))
                .highlight_style(
                    Style::default()
                        .bg(palette.selected_bg)
                        .add_modifier(Modifier::BOLD),
                );
            frame.render_stateful_widget(list, inner, &mut state);
        }

        TdiffModal::AssignPicker {
            context,
            choices,
            selected,
            custom_input,
            editing_custom,
        } => {
            let rect = centered_rect(area, 64, 55);
            frame.render_widget(Clear, rect);
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(palette.active_border))
                .title(format!(
                    " Assign {} to Changelist (Tab custom · Enter apply · Esc cancel) ",
                    sanitize_terminal_text(&context.file)
                ));
            let inner = block.inner(rect);
            frame.render_widget(block, rect);

            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(3), Constraint::Length(3)])
                .split(inner);

            let list_items: Vec<ListItem<'_>> = choices
                .iter()
                .enumerate()
                .map(|(idx, cl)| {
                    let style = if !editing_custom && idx == *selected {
                        Style::default()
                            .bg(palette.selected_bg)
                            .fg(palette.fg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(palette.fg)
                    };
                    ListItem::new(sanitize_terminal_text(cl)).style(style)
                })
                .collect();
            frame.render_widget(List::new(list_items), chunks[0]);

            let input_block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(if *editing_custom {
                    palette.active_border
                } else {
                    palette.inactive_border
                }))
                .title(" Or type new changelist name ");
            frame.render_widget(
                Paragraph::new(sanitize_terminal_text(custom_input)).block(input_block),
                chunks[1],
            );
        }

        TdiffModal::ChunkPicker {
            context,
            choices,
            selected,
            custom_input,
            line_input,
            focus_field,
        } => {
            let rect = centered_rect(area, 66, 60);
            frame.render_widget(Clear, rect);
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(palette.active_border))
                .title(format!(
                    " Move Chunk in {} (Tab field · Enter apply · Esc cancel) ",
                    sanitize_terminal_text(&context.file)
                ));
            let inner = block.inner(rect);
            frame.render_widget(block, rect);

            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Min(3),
                    Constraint::Length(3),
                    Constraint::Length(3),
                ])
                .split(inner);

            let list_items: Vec<ListItem<'_>> = choices
                .iter()
                .enumerate()
                .map(|(idx, cl)| {
                    let style = if *focus_field == 0 && idx == *selected {
                        Style::default()
                            .bg(palette.selected_bg)
                            .fg(palette.fg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(palette.fg)
                    };
                    ListItem::new(sanitize_terminal_text(cl)).style(style)
                })
                .collect();
            frame.render_widget(List::new(list_items), chunks[0]);

            let cl_block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(if *focus_field == 1 {
                    palette.active_border
                } else {
                    palette.inactive_border
                }))
                .title(" Custom target CL (optional) ");
            frame.render_widget(
                Paragraph::new(sanitize_terminal_text(custom_input)).block(cl_block),
                chunks[1],
            );

            let line_block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(if *focus_field == 2 {
                    palette.active_border
                } else {
                    palette.inactive_border
                }))
                .title(" Worktree line number ");
            frame.render_widget(
                Paragraph::new(sanitize_terminal_text(line_input)).block(line_block),
                chunks[2],
            );
        }

        TdiffModal::Confirm { title, body, .. } => {
            let rect = centered_rect(area, 60, 28);
            frame.render_widget(Clear, rect);
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(palette.warn_fg))
                .title(format!(" {} ", sanitize_terminal_text(title)));
            let text = format!(
                "{}\n\nPress y / Enter to confirm, or n / Esc to cancel.",
                sanitize_terminal_text(body)
            );
            frame.render_widget(
                Paragraph::new(text)
                    .block(block)
                    .style(Style::default().fg(palette.fg))
                    .wrap(Wrap { trim: false }),
                rect,
            );
        }

        TdiffModal::Blame {
            title,
            lines,
            scroll,
        } => {
            let rect = centered_rect(area, 86, 80);
            frame.render_widget(Clear, rect);
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(palette.active_border))
                .title(format!(
                    " {} (↑/↓/PgUp/PgDn scroll · Esc close) ",
                    sanitize_terminal_text(title)
                ));
            let inner = block.inner(rect);
            frame.render_widget(block, rect);

            let visible: Vec<Line<'_>> = lines
                .iter()
                .skip(*scroll)
                .take(usize::from(inner.height))
                .map(|line| Line::from(Span::styled(line.clone(), Style::default().fg(palette.fg))))
                .collect();
            frame.render_widget(Paragraph::new(visible), inner);
        }

        TdiffModal::NoteCompose { range, body } => {
            let rect = centered_rect(area, 68, 30);
            frame.render_widget(Clear, rect);
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(palette.active_border))
                .title(format!(
                    " New Inline Note (L{}-L{}) — Enter post · Esc cancel ",
                    range.start_line, range.end_line
                ));
            frame.render_widget(
                Paragraph::new(format!("{}▌", sanitize_terminal_text(body)))
                    .block(block)
                    .wrap(Wrap { trim: false }),
                rect,
            );
        }

        TdiffModal::NoteReply { thread_id, body } => {
            let rect = centered_rect(area, 68, 30);
            frame.render_widget(Clear, rect);
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(palette.active_border))
                .title(format!(
                    " Reply to {} — Enter post · Esc cancel ",
                    sanitize_terminal_text(thread_id)
                ));
            frame.render_widget(
                Paragraph::new(format!("{}▌", sanitize_terminal_text(body)))
                    .block(block)
                    .wrap(Wrap { trim: false }),
                rect,
            );
        }

        TdiffModal::ConflictResolver {
            context,
            draft,
            chunk_index,
            preview,
            preview_scroll,
        } => {
            let rect = centered_rect(area, 94, 88);
            frame.render_widget(Clear, rect);
            let unresolved = draft.unresolved_chunk_ids().len();
            let scope = match chunk_index {
                Some(idx) => format!("Chunk {}/{}", idx + 1, context.merge_chunks.len()),
                None => "Whole file".to_owned(),
            };
            let title = format!(
                " Conflict Resolver — {} [{scope} · {unresolved} unresolved] ",
                sanitize_terminal_text(&context.file)
            );
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(palette.error_fg))
                .title(title);
            let inner = block.inner(rect);
            frame.render_widget(block, rect);

            let rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Percentage(52),
                    Constraint::Min(5),
                    Constraint::Length(2),
                ])
                .split(inner);

            let panes = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Ratio(1, 3),
                    Constraint::Ratio(1, 3),
                    Constraint::Ratio(1, 3),
                ])
                .split(rows[0]);

            for (pane_rect, pane_title, body) in [
                (panes[0], " [1] Ours (Current) ", &preview.ours),
                (panes[1], " [3] Base ", &preview.base),
                (panes[2], " [2] Theirs (Incoming) ", &preview.theirs),
            ] {
                let pane_block = Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(palette.inactive_border))
                    .title(pane_title);
                let text = sanitize_terminal_text(&body.replace("\r\n", "\n"));
                frame.render_widget(
                    Paragraph::new(text)
                        .block(pane_block)
                        .scroll((u16::try_from(*preview_scroll).unwrap_or(u16::MAX), 0)),
                    pane_rect,
                );
            }

            let staged_title = if draft.is_complete() {
                " Staged Result Preview [READY — press Enter/A to Apply] "
            } else {
                " Staged Result Preview [Incomplete — pick every chunk or whole file] "
            };
            let staged_block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(if draft.is_complete() {
                    palette.ok_fg
                } else {
                    palette.warn_fg
                }))
                .title(staged_title);
            let staged_preview =
                sanitize_terminal_text(&draft.render_preview().replace("\r\n", "\n"));
            frame.render_widget(
                Paragraph::new(staged_preview)
                    .block(staged_block)
                    .scroll((u16::try_from(*preview_scroll).unwrap_or(u16::MAX), 0)),
                rows[1],
            );

            let help = Paragraph::new(
                "1 Ours · 2 Theirs · 3 Base · 4 Both(O+T) · 5 Both(T+O) · Tab next chunk · 0 whole file · u undo · D discard · Enter/A Apply · Esc close",
            )
            .style(Style::default().fg(palette.active_border));
            frame.render_widget(help, rows[2]);
        }

        TdiffModal::Help { scroll } => {
            let rect = centered_rect(area, 76, 82);
            frame.render_widget(Clear, rect);
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(palette.active_border))
                .title(" sd tdiff Keybindings (↑/↓ scroll · ?/Esc close) ");
            let lines = help_lines();
            let visible: Vec<Line<'_>> = lines
                .into_iter()
                .skip(*scroll)
                .map(|line| Line::from(Span::styled(line, Style::default().fg(palette.fg))))
                .collect();
            frame.render_widget(Paragraph::new(visible).block(block), rect);
        }
    }
}

fn help_lines() -> Vec<&'static str> {
    vec![
        "NAVIGATION & LAYOUT",
        "  j / k              Next / previous file",
        "  ↑ / ↓ / PgUp/PgDn  Scroll diff (or step files when Files pane focused)",
        "  ← / →              Scroll horizontally",
        "  Home / End         Jump to top / bottom of diff",
        "  } / {  or  F7      Jump to next / previous change hunk (crosses files)",
        "  Alt+↓ / Alt+↑      Jump to next / previous change hunk",
        "  Tab / Shift+Tab    Switch focus between Files sidebar and Diff pane",
        "  \\  or  Ctrl+B      Toggle Files sidebar",
        "  [ / ]              Collapse / expand selected directory",
        "  /                  Filter files by path",
        "  Mouse              Click files/dirs/folds/overview; wheel scrolls pane",
        "",
        "VIEW OPTIONS (SHARED WITH sd vdiff)",
        "  v                  Toggle Split (side-by-side) / Unified diff view",
        "  A                  Toggle Changes-only (folded) / All lines",
        "  Enter / Space      Expand folded context block at cursor",
        "  e                  Expand / collapse all context folds in file",
        "  W                  Toggle Ignore whitespace",
        "  w                  Toggle Show whitespace markers (· and →)",
        "  T                  Toggle Dark / Light theme",
        "  V                  Toggle Reviewed mark on current file",
        "  f  or  Ctrl+F      Find in file (Enter/F3 next, Shift+F3 prev, Alt+C case)",
        "",
        "SOURCES, REFRESH & ATTRIBUTION",
        "  h                  Open Source / History picker",
        "  u  or  F5          Reload review",
        "  L                  Toggle Live filesystem watch",
        "  b / B              Blame new side / old side",
        "",
        "SODA ACTIONS & CONFLICT RESOLUTION",
        "  a                  Assign file to changelist",
        "  c                  Move chunk at cursor to changelist",
        "  r                  Revert file (with confirmation)",
        "  K                  Revert changed chunk at cursor (with confirmation)",
        "  R                  Revert entire changelist (with confirmation)",
        "  s                  Submit changelist (with confirmation)",
        "  M / o / x          Open 3-pane Staged Conflict Resolver",
        "  C / X              Continue / Abort active merge transaction",
        "",
        "INLINE REVIEW NOTES",
        "  t                  Toggle Review Notes drawer",
        "  n                  Compose new inline note at cursor line",
        "  m                  Reply to selected thread",
        "  y / d              Resolve / Abandon selected thread",
        "  Y                  Export unresolved notes summary",
        "",
        "GENERAL",
        "  ?  or  F1          Show / hide this help",
        "  q / Esc / Ctrl+C   Close drawer/modal or exit sd tdiff",
    ]
}

fn centered_rect(area: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1])[1]
}

fn pad_to_width(text: &str, width: usize) -> String {
    let mut out = String::with_capacity(width);
    let mut count = 0usize;
    for ch in text.chars() {
        if count >= width {
            break;
        }
        out.push(ch);
        count += 1;
    }
    while count < width {
        out.push(' ');
        count += 1;
    }
    out
}

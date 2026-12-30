//! Private Windows binding boundary. No platform handles cross its public API.
// Rebuilds this crate when another checkout reuses its target directory. See .cargo/config.toml.
#[cfg(test)]
const _: Option<&str> = option_env!("SODA_WORKSPACE_ROOT");

pub mod cow;
pub mod dpk_association;
pub mod file_id;
pub mod process;

#[cfg(windows)]
pub(crate) mod conflict_draft {
    pub use soda_ui_contract::ConflictDraft;
}
#[cfg(windows)]
pub(crate) mod conflict_preview {
    pub use soda_ui_contract::{build_three_pane_preview, three_pane_columns};
}

#[cfg(windows)]
mod dialogs;

#[cfg(windows)]
pub(crate) mod diff_layout {
    pub use soda_ui_contract::{
        file_title, fold_label, layout_rows as rows, syntax_tokens as tokens,
        whitespace_comparison, word_highlights, ChangeBand, Overview, SyntaxKind, VisualRow,
        CONTEXT_HEIGHT, CONTEXT_RADIUS, CONTEXT_TEXT_LEFT, DOCUMENT_PADDING, EDGE_WIDTH,
        GUTTER_WIDTH, OVERVIEW_BOTTOM, OVERVIEW_GUTTER, OVERVIEW_LEFT, OVERVIEW_TOP,
        OVERVIEW_WIDTH, ROW_HEIGHT, SIGN_WIDTH, SPLIT_GUTTER_WIDTH, TEXT_PADDING,
    };
}

#[cfg(windows)]
pub(crate) mod find_in_file {
    pub use soda_ui_contract::FindState;
}

#[cfg(windows)]
pub(crate) mod inline_comments {
    pub use soda_ui_contract::{
        anchor_inline_threads, copy_all_badge_text, find_chunk_span_at_row,
        find_visual_row_for_line, format_range_label, format_thread_anchor,
    };
}

#[cfg(windows)]
mod picker;

#[cfg(windows)]
pub(crate) mod reviewed {
    pub use soda_ui_contract::{
        ContractSourceIdentity as SourceIdentity, ReviewedDiffOptions, ReviewedKey, ReviewedTracker,
    };
}

#[cfg(windows)]
mod window;

#[cfg(windows)]
mod window_placement;

#[cfg(windows)]
pub use soda_ui_contract::NativeSourceEntry;

#[cfg(windows)]
pub use window::{
    capture_owned_modal_entered, current_ui_thread, ensure_ui_message_queue,
    request_owned_context_menu, run, run_captured, run_captured_with_placement, run_live_sources,
    run_live_sources_supervised, run_live_sources_with_options, run_live_sources_with_repository,
    run_with_placement, wake_ui_thread, LiveWindowOptions, NativeActionOwner, NativeActionReply,
    NativeContextReply, SourceIdentity, SourceLiveCommand, SourceRuntime, SourceViewerAdopt,
};

#[cfg(windows)]
pub use window_placement::{WindowPlacement, WindowPlacementPersistence, WindowPlacementSaver};

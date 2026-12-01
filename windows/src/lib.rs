//! Private Windows binding boundary. No platform handles cross its public API.
pub mod cow;
pub mod file_id;
pub mod process;

#[cfg(windows)]
mod conflict_draft;
mod conflict_preview;

#[cfg(windows)]
mod dialogs;

#[cfg(windows)]
mod diff_layout;

#[cfg(windows)]
mod find_in_file;

#[cfg(windows)]
mod inline_comments;

#[cfg(windows)]
mod picker;

#[cfg(windows)]
mod reviewed;

#[cfg(windows)]
mod window;

#[cfg(windows)]
mod window_placement;

#[cfg(windows)]
pub use soda_ui_contract::NativeSourceEntry;

#[cfg(windows)]
pub use window::{
    capture_owned_modal_entered, current_ui_thread, ensure_ui_message_queue,
    request_owned_context_menu, run, run_captured, run_captured_with_placement, run_live,
    run_live_sources, run_live_sources_supervised, run_live_sources_with_options,
    run_live_sources_with_repository, run_live_supervised, run_with_placement, wake_ui_thread,
    LiveCommand, LiveRuntime, LiveWindowOptions, NativeActionOwner, NativeActionReply,
    NativeContextReply, SourceIdentity, SourceLiveCommand, SourceRuntime, SourceViewerAdopt,
};

#[cfg(windows)]
pub use window_placement::{WindowPlacement, WindowPlacementPersistence, WindowPlacementSaver};

//! Private Windows binding boundary. No platform handles cross its public API.
pub mod cow;
pub mod process;

#[cfg(windows)]
mod conflict_draft;
mod conflict_preview;

#[cfg(windows)]
mod diff_layout;

#[cfg(windows)]
mod inline_comments;

#[cfg(windows)]
mod picker;

#[cfg(windows)]
mod reviewed;

#[cfg(windows)]
mod window;

#[cfg(windows)]
pub use soda_ui_contract::NativeSourceEntry;

#[cfg(windows)]
pub use window::{
    capture_owned_modal_entered, current_ui_thread, ensure_ui_message_queue,
    request_owned_context_menu, run, run_captured, run_live, run_live_sources,
    run_live_sources_supervised, run_live_sources_with_repository, run_live_supervised,
    wake_ui_thread, LiveCommand, LiveRuntime, NativeActionOwner, NativeActionReply,
    NativeContextReply, SourceIdentity, SourceLiveCommand, SourceRuntime, SourceViewerAdopt,
};

//! Private Windows binding boundary. No platform handles cross its public API.
#[cfg(windows)]
mod diff_layout;

#[cfg(windows)]
mod window;

#[cfg(windows)]
pub use window::{
    capture_owned_modal_entered, current_ui_thread, ensure_ui_message_queue,
    request_owned_context_menu, request_owned_source_details, run, run_captured, run_live,
    run_live_sources, run_live_sources_supervised, run_live_sources_with_repository,
    run_live_supervised, wake_ui_thread, FileBodyOwner, FileBodyReply, LiveCommand, LiveRuntime,
    NativeActionOwner, NativeActionReply, NativeContextReply, SourceIdentity, SourceLiveCommand,
    SourceRuntime, SourceViewerAdopt,
};

#![cfg(windows)]

#[path = "live_probe.rs"]
mod live_probe;
#[path = "test_resource.rs"]
mod resource;

pub use live_probe::{
    click_pane_text_for_pid, close_review_frame, current_history_source_label_for_pid,
    document_text_for_pid, frame_title_for_pid, history_combo_labels_for_pid,
    history_source_center_delta_for_pid, invoke_review_button_for_pid, launched_viewer_identity,
    probe_pane_text, real_click_pane_text_for_pid, refresh_source_for_pid,
    review_action_input_for_pid, review_action_status_for_pid, review_button_enabled_for_pid,
    review_context_for_pid, review_merge_preview_for_pid, select_file_and_document_text,
    select_history_source_for_pid, select_review_merge_target_for_pid,
    select_review_thread_for_pid, send_split_command_for_pid, send_tree_selchanged,
    set_review_action_input_for_pid, set_review_action_line_for_pid, set_review_note_for_pid,
    tree_item_count, visible_text_for_pid, wait_document_contains, LaunchedViewerIdentity,
    OwnedProcessQuery,
};
pub use resource::ActiveDesktop;

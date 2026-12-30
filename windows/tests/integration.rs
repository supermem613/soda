#![cfg(windows)]

// Rebuilds this crate when another checkout reuses its target directory. See .cargo/config.toml.
const _: Option<&str> = option_env!("SODA_WORKSPACE_ROOT");

#[path = "support/test_resource.rs"]
mod test_resource;

#[path = "cases/native_diff_renderer.rs"]
mod native_diff_renderer;
#[path = "cases/native_prerequisites.rs"]
mod native_prerequisites;
#[path = "cases/native_row_layout.rs"]
mod native_row_layout;
#[path = "cases/native_single_file.rs"]
mod native_single_file;
#[path = "cases/native_usability_shell.rs"]
mod native_usability_shell;
#[path = "cases/native_vdiff_shell.rs"]
mod native_vdiff_shell;
#[path = "cases/native_visual_shell/mod.rs"]
mod native_visual_shell;

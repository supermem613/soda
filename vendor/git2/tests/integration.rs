#[path = "cases/add_extensions.rs"]
mod add_extensions;
#[path = "cases/end_to_end.rs"]
mod end_to_end;
#[path = "cases/get_extensions.rs"]
mod get_extensions;
#[path = "cases/global_state.rs"]
mod global_state;
#[path = "cases/remove_extensions.rs"]
mod remove_extensions;
#[path = "cases/soda_checkout.rs"]
mod soda_checkout;

pub fn git2_test_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

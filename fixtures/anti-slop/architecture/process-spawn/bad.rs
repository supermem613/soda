use std::process::Command;

fn run_git() {
    let _ = Command::new("git").status();
}

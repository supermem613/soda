use std::path::Path;
use std::process::ExitCode;

#[path = "../vcs.rs"]
mod vcs;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> ExitCode {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if matches!(args.as_slice(), [flag] if flag == "--help" || flag == "-h") {
        println!("Usage: soda-vcs-mode [--cwd <path>] [--sd <native-sd>]");
        return ExitCode::SUCCESS;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("tool crate has a repository parent");
    match vcs::run(root, &args) {
        Ok((value, code)) => {
            println!("{value}");
            ExitCode::from(code)
        }
        Err(error) => {
            println!(
                "{}",
                serde_json::json!({ "ok": false, "error": error.to_string() })
            );
            ExitCode::FAILURE
        }
    }
}

use std::io::{self, Write};
use std::process::ExitCode;

use soda_rs::render;

fn main() -> ExitCode {
    let output = render(std::env::args().skip(1));
    let exit_code = output.exit_code;
    match io::stdout().lock().write_all(output.stdout.as_bytes()) {
        Ok(()) => ExitCode::from(exit_code),
        Err(_) => ExitCode::from(1),
    }
}

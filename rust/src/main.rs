use std::process::ExitCode;

use soda_rs::render;

fn main() -> ExitCode {
    let output = render(std::env::args().skip(1));
    print!("{}", output.stdout);
    ExitCode::from(output.exit_code)
}

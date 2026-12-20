use std::io;
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let base = match args.as_slice() {
        [] => "origin/main",
        [base] if !base.starts_with('-') && !base.is_empty() => base,
        _ => {
            eprintln!("Usage: cargo ci-main [base]");
            return ExitCode::from(2);
        }
    };
    match run_preflight(base, |args| {
        Command::new("cargo")
            .arg("xtask")
            .args(args)
            .status()
            .map(|status| status.success())
    }) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("ci-main: could not run cargo xtask: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run_preflight(base: &str, mut run: impl FnMut(&[&str]) -> io::Result<bool>) -> io::Result<bool> {
    if !run(&["check-golden-paths", "--protect-guards", "--base", base])? {
        return Ok(false);
    }
    run(&["ci"])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_outgoing_range_stops_before_full_ci() -> io::Result<()> {
        let base = "origin/main";
        let mut ran_ci = false;
        let passed = run_preflight(base, |args| match args {
            ["check-golden-paths", "--protect-guards", "--base", "origin/main"] => Ok(false),
            ["ci"] => {
                ran_ci = true;
                Ok(true)
            }
            _ => panic!("unexpected xtask arguments: {args:?}"),
        })?;
        assert_eq!((passed, ran_ci), (false, false));
        Ok(())
    }

    #[test]
    fn passing_pinned_range_runs_full_ci_and_returns_its_result() -> io::Result<()> {
        let mut checked_range = false;
        let mut ran_ci = false;
        let passed = run_preflight("previous-push", |args| match args {
            ["check-golden-paths", "--protect-guards", "--base", "previous-push"] => {
                checked_range = true;
                Ok(true)
            }
            ["ci"] if checked_range => {
                ran_ci = true;
                Ok(false)
            }
            _ => panic!("unexpected xtask arguments or order: {args:?}"),
        })?;
        assert_eq!((passed, ran_ci), (false, true));
        Ok(())
    }
}

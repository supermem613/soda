use std::process::{Command, Stdio};

use serde::Deserialize;

use crate::update::{CommandInvocation, UpdateRunner};

pub(crate) struct SystemUpdateRunner;

#[derive(Deserialize)]
struct CliFailureEnvelope {
    error: Option<String>,
}

fn process_failure_detail(stdout: &[u8], stderr: &[u8]) -> String {
    if let Ok(envelope) = serde_json::from_slice::<CliFailureEnvelope>(stdout) {
        if let Some(error) = envelope.error {
            return error;
        }
    }
    let stdout = String::from_utf8_lossy(stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(stderr).trim().to_owned();
    match (stdout.is_empty(), stderr.is_empty()) {
        (false, false) => format!("stdout: {stdout}; stderr: {stderr}"),
        (false, true) => stdout,
        (true, false) => stderr,
        (true, true) => "no diagnostic output".to_owned(),
    }
}

impl UpdateRunner for SystemUpdateRunner {
    fn run(&mut self, invocation: &CommandInvocation) -> Result<(), String> {
        let output = Command::new(&invocation.program)
            .args(&invocation.args)
            .current_dir(&invocation.cwd)
            .stdin(Stdio::inherit())
            .output()
            .map_err(|error| {
                format!(
                    "could not launch {}: {error}",
                    invocation.program.to_string_lossy()
                )
            })?;
        if output.status.success() {
            return Ok(());
        }
        let detail = process_failure_detail(&output.stdout, &output.stderr);
        match output.status.code() {
            Some(code) => Err(format!("exited with code {code}: {detail}")),
            None => Err(format!("terminated without an exit code: {detail}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::process_failure_detail;

    #[test]
    fn child_cli_failure_message_is_preserved() {
        let stdout = br#"{"ok":false,"error":"TLS is unavailable"}"#;

        assert_eq!(process_failure_detail(stdout, b""), "TLS is unavailable");
    }

    #[test]
    fn build_failure_preserves_plain_output() {
        assert_eq!(
            process_failure_detail(b"compiler output", b"cargo error"),
            "stdout: compiler output; stderr: cargo error"
        );
    }
}

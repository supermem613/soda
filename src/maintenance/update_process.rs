use std::ffi::OsString;
#[cfg(any(windows, test))]
use std::path::Path;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde::Deserialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UpdateStage {
    Sync,
    Build,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CommandInvocation {
    pub(crate) stage: UpdateStage,
    pub(crate) program: OsString,
    pub(crate) args: Vec<OsString>,
    pub(crate) cwd: PathBuf,
}

pub(crate) trait UpdateRunner {
    fn run(&mut self, invocation: &CommandInvocation) -> Result<(), String>;
}

pub(crate) struct SystemUpdateRunner;

pub(crate) fn build_command() -> (OsString, Vec<OsString>) {
    (
        OsString::from("cargo"),
        [
            "install", "--path", ".", "--locked", "--bin", "sd", "--force",
        ]
        .into_iter()
        .map(OsString::from)
        .collect(),
    )
}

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
        #[cfg(windows)]
        if invocation.stage == UpdateStage::Build {
            prepare_windows_install()?;
        }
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
            #[cfg(windows)]
            if invocation.stage == UpdateStage::Build {
                let executable = std::env::current_exe().map_err(|error| {
                    format!("could not locate the installed executable after build: {error}")
                })?;
                verify_installed_executable(&executable)?;
            }
            return Ok(());
        }
        let detail = process_failure_detail(&output.stdout, &output.stderr);
        match output.status.code() {
            Some(code) => Err(format!("exited with code {code}: {detail}")),
            None => Err(format!("terminated without an exit code: {detail}")),
        }
    }
}

#[cfg(any(windows, test))]
fn verify_installed_executable(executable: &Path) -> Result<(), String> {
    let metadata = std::fs::metadata(executable).map_err(|error| {
        format!(
            "installed Soda executable is missing at {}: {error}",
            executable.display()
        )
    })?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(format!(
            "installed Soda executable at {} is empty or not a regular file",
            executable.display()
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn prepare_windows_install() -> Result<(), String> {
    use std::{fs, io};

    let executable = std::env::current_exe()
        .map_err(|error| format!("could not locate the running executable: {error}"))?;
    let snapshot = executable.with_file_name(format!(".sd-update-{}.exe", uuid::Uuid::new_v4()));
    fs::copy(&executable, &snapshot)
        .map_err(|error| format!("could not preserve the running executable: {error}"))?;

    // Cargo cannot replace a mapped Windows executable. Keep identical bytes at its path
    // while self-replace moves the running image aside and cleans it up after exit.
    if let Err(error) = self_replace::self_replace(&snapshot) {
        let restore = (|| -> io::Result<()> {
            let mut source = fs::File::open(&snapshot)?;
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&executable)
            {
                Ok(mut destination) => {
                    io::copy(&mut source, &mut destination)?;
                    destination.sync_all()
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
                Err(error) => Err(error),
            }
        })();
        if let Err(restore_error) = restore {
            return Err(format!(
                "could not prepare the running executable: {error}; could not restore it: \
                 {restore_error}; preserved backup: {}",
                snapshot.display()
            ));
        }
        fs::remove_file(&snapshot).map_err(|cleanup_error| {
            format!("could not prepare the running executable: {error}; backup cleanup failed: {cleanup_error}")
        })?;
        return Err(format!("could not prepare the running executable: {error}"));
    }
    fs::remove_file(&snapshot).map_err(|error| {
        format!(
            "could not remove executable snapshot {}: {error}",
            snapshot.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::process_failure_detail;

    #[cfg(windows)]
    #[test]
    fn install_replaces_the_running_windows_executable() {
        windows_install_fixture(false);
    }

    #[cfg(windows)]
    #[test]
    fn failed_install_keeps_the_windows_executable_runnable() {
        windows_install_fixture(true);
    }

    #[cfg(windows)]
    fn windows_install_fixture(fail_install: bool) {
        use super::SystemUpdateRunner;
        use crate::test_support::Required;
        use crate::update::{CommandInvocation, UpdateRunner, UpdateStage};
        use std::{fs, process::Command};

        let current = std::env::current_exe().required("locate test executable");
        let test_name = if fail_install {
            "maintenance::update_process::tests::failed_install_keeps_the_windows_executable_runnable"
        } else {
            "maintenance::update_process::tests::install_replaces_the_running_windows_executable"
        };
        let installed_name = "update-installed.exe";
        let writer_name = "update-writer.exe";
        let replacement = b"installed replacement bytes";
        match current.file_name().and_then(|name| name.to_str()) {
            Some("update-writer.exe") => {
                if fail_install {
                    std::process::exit(7);
                }
                let staged = current.with_file_name("staged-update.exe");
                fs::write(&staged, replacement).required("stage replacement executable");
                fs::rename(staged, current.with_file_name(installed_name))
                    .required("replace running installed executable");
            }
            Some("update-installed.exe") => {
                let result = SystemUpdateRunner.run(&CommandInvocation {
                    stage: UpdateStage::Build,
                    program: current.with_file_name(writer_name).into_os_string(),
                    args: ["--exact", test_name].map(Into::into).to_vec(),
                    cwd: current
                        .parent()
                        .required("locate fixture root")
                        .to_path_buf(),
                });
                if fail_install {
                    assert_eq!(result, Err("exited with code 7: running 1 test".to_owned()));
                    let output = Command::new(&current)
                        .arg("--list")
                        .output()
                        .required("run preserved executable after installation failure");
                    assert!(output.status.success());
                    assert!(String::from_utf8_lossy(&output.stdout).contains(test_name));
                } else {
                    result.required("install replacement while the original is running");
                }
            }
            _ => {
                let root = std::env::temp_dir()
                    .join(format!("soda-update-install-{}", uuid::Uuid::new_v4()));
                fs::create_dir(&root).required("create install fixture");
                let installed = root.join(installed_name);
                fs::copy(&current, &installed).required("copy installed executable fixture");
                fs::copy(&current, root.join(writer_name)).required("copy installer fixture");
                let output = Command::new(&installed)
                    .args(["--exact", test_name])
                    .current_dir(&root)
                    .output()
                    .required("run installed executable fixture");
                let actual = fs::read(&installed).required("read installed replacement");
                let expected = if fail_install {
                    fs::read(&current).required("read original executable")
                } else {
                    replacement.to_vec()
                };
                fs::remove_dir_all(&root).required("remove install fixture");
                assert_eq!(
                    (output.status.code(), actual == expected),
                    (Some(0), true),
                    "{}{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
            }
        }
    }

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

    #[test]
    fn verify_installed_executable_rejects_missing_and_empty_files() {
        use super::verify_installed_executable;
        use crate::test_support::Required;
        use std::fs;

        let root =
            std::env::temp_dir().join(format!("soda-update-verify-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).required("create verify fixture directory");

        let missing = root.join("missing.exe");
        assert!(verify_installed_executable(&missing).is_err());

        let empty = root.join("empty.exe");
        fs::write(&empty, b"").required("write empty executable");
        assert!(verify_installed_executable(&empty).is_err());

        let valid = root.join("sd.exe");
        fs::write(&valid, b"binary-bytes").required("write non-empty executable");
        assert_eq!(verify_installed_executable(&valid), Ok(()));

        fs::remove_dir_all(&root).required("remove verify fixture directory");
    }
}

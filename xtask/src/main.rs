use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

mod capture;
mod catalogs;
mod golden;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(0) => ExitCode::SUCCESS,
        Ok(2) => ExitCode::from(2),
        Ok(_) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("xtask: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Vec<String>) -> Result<i32> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("xtask has no repository parent")?;
    let Some((command, rest)) = args.split_first() else {
        help();
        return Ok(0);
    };
    match command.as_str() {
        "ci" if rest.is_empty() => ci(root, false),
        "ci" if rest.len() == 1 && rest[0] == "--github-actions" => ci(root, true),
        "lint" if rest.is_empty() => lint(root),
        "check-catalogs" if rest.is_empty() => {
            let commands = catalogs::check(root)?;
            println!("Validated {commands} native command contracts.");
            Ok(0)
        }
        "check-test-targets" if rest.is_empty() => {
            let _ = check_test_targets(root)?;
            println!("Validated workspace integration-test targets.");
            Ok(0)
        }
        "test-affected" => Ok(golden::run_test_affected(root, rest)?),
        "check-golden-paths" => Ok(golden::run_check_golden_paths(root, rest)?),
        "capture-cli-reference" => {
            println!(
                "{}",
                serde_json::to_string_pretty(&capture::run(root, rest)?)?
            );
            Ok(0)
        }
        "-h" | "--help" | "help" if rest.is_empty() => {
            help();
            Ok(0)
        }
        _ => Err(format!("unknown command or arguments: {}", args.join(" ")).into()),
    }
}

fn help_text() -> &'static str {
    "Usage: cargo xtask <command>\n\n  ci    Run all native Rust CI checks\n  lint    Run fmt, Clippy, catalogs, test-target checks, and soda-lints without tests\n  check-catalogs    Validate the native schema and command contracts\n  check-test-targets    Reject direct workspace integration-test targets\n  test-affected [--base <ref>] [--files <csv>] [--dry-run]    Run tests selected by the golden registry\n  check-golden-paths [--base <ref>] [--files <csv>] [--protect-guards]    Validate the golden registry and detect spec drift\n  capture-cli-reference <reference-executable> --write [--reference-arg <arg>] [--output <json>]"
}

fn help() {
    println!("{}", help_text());
}

fn validate_test_targets(metadata: &serde_json::Value) -> std::result::Result<(), String> {
    let packages = metadata["packages"]
        .as_array()
        .ok_or_else(|| "cargo metadata missing packages".to_string())?;
    let approved = [
        ("soda-rs", "integration"),
        ("soda-lints", "integration"),
        ("soda-windows", "integration"),
        ("git2", "integration"),
    ];

    for package in packages {
        let package_name = package["name"].as_str().unwrap_or("<unknown>");
        let test_targets: Vec<_> = package["targets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|target| {
                target["kind"]
                    .as_array()
                    .is_some_and(|kind| kind.iter().any(|value| value == "test"))
            })
            .collect();
        if test_targets.is_empty() {
            continue;
        }
        let approved_name = approved
            .iter()
            .find_map(|(name, target)| (*name == package_name).then_some(*target));
        let Some(approved_name) = approved_name else {
            return Err(format!(
                "workspace package {package_name} owns direct test targets outside an approved umbrella"
            ));
        };
        if test_targets.len() != 1 {
            return Err(format!(
                "workspace package {package_name} owns {} test targets; expected one {approved_name}",
                test_targets.len()
            ));
        }
        let target = test_targets[0];
        if target["name"].as_str() != Some(approved_name) {
            return Err(format!(
                "workspace package {package_name} test target must be named {approved_name}"
            ));
        }
        let src_path = target["src_path"].as_str().unwrap_or("");
        let normalized = src_path.replace('\\', "/");
        if !normalized.ends_with("/tests/integration.rs") {
            return Err(format!(
                "workspace package {package_name} test target must use tests/integration.rs"
            ));
        }
    }
    Ok(())
}

const CARGO_RUN_PACKAGE_ENV_VARS: &[&str] = &[
    "CARGO_BIN_NAME",
    "CARGO_CRATE_NAME",
    "CARGO_MANIFEST_DIR",
    "CARGO_MANIFEST_LINKS",
    "CARGO_MANIFEST_PATH",
    "CARGO_PKG_AUTHORS",
    "CARGO_PKG_DESCRIPTION",
    "CARGO_PKG_HOMEPAGE",
    "CARGO_PKG_LICENSE",
    "CARGO_PKG_LICENSE_FILE",
    "CARGO_PKG_NAME",
    "CARGO_PKG_README",
    "CARGO_PKG_REPOSITORY",
    "CARGO_PKG_RUST_VERSION",
    "CARGO_PKG_VERSION",
    "CARGO_PKG_VERSION_MAJOR",
    "CARGO_PKG_VERSION_MINOR",
    "CARGO_PKG_VERSION_PATCH",
    "CARGO_PKG_VERSION_PRE",
    "CARGO_PRIMARY_PACKAGE",
    "OUT_DIR",
];

fn clean_cargo_command() -> Command {
    // Strip package env vars injected by `cargo run` (`cargo xtask`) so build scripts
    // that emit `rerun-if-env-changed` (such as `ring`) record identical fingerprints
    // whether CI invokes `cargo xtask ci` or `target/debug/xtask.exe ci` directly.
    let mut command = Command::new("cargo");
    for var in CARGO_RUN_PACKAGE_ENV_VARS {
        command.env_remove(var);
    }
    command.env_remove("RUSTC_WORKSPACE_WRAPPER");
    command.env_remove("CLIPPY_ARGS");
    command
}

fn ci_clippy_args() -> &'static str {
    "-Dwarnings"
}

fn clippy_driver_path() -> Result<PathBuf> {
    let output = Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()?;
    if !output.status.success() {
        return Err(format!("rustc --print sysroot failed: {}", output.status).into());
    }
    let sysroot = String::from_utf8(output.stdout)?;
    let bin_name = if cfg!(windows) {
        "clippy-driver.exe"
    } else {
        "clippy-driver"
    };
    let driver = PathBuf::from(sysroot.trim()).join("bin").join(bin_name);
    if !driver.is_file() {
        return Err(format!(
            "clippy-driver not found at {}; install the rustup clippy component",
            driver.display()
        )
        .into());
    }
    Ok(driver)
}

fn check_test_targets(root: &Path) -> std::result::Result<PathBuf, Box<dyn std::error::Error>> {
    let output = clean_cargo_command()
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(root)
        .output()?;
    if !output.status.success() {
        return Err(format!("cargo metadata failed: {}", output.status).into());
    }
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    validate_test_targets(&metadata).map_err(std::io::Error::other)?;
    let target_dir = metadata["target_directory"]
        .as_str()
        .map(PathBuf::from)
        .ok_or("cargo metadata missing target_directory")?;

    let approved_roots = [
        (root.to_path_buf(), "soda-rs"),
        (root.join("tools").join("soda-lints"), "soda-lints"),
        (root.join("windows"), "soda-windows"),
        (root.join("vendor").join("git2"), "git2"),
    ];
    for (package_root, package_name) in approved_roots {
        let tests = package_root.join("tests");
        let mut direct_rs = std::fs::read_dir(&tests)?
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| {
                let path = entry.path();
                (path.is_file() && path.extension().is_some_and(|ext| ext == "rs")).then(|| {
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string()
                })
            })
            .collect::<Vec<_>>();
        direct_rs.sort();
        if direct_rs != ["integration.rs"] {
            return Err(format!(
                "package {package_name} must own only tests/integration.rs; found {direct_rs:?}"
            )
            .into());
        }
    }

    let windows_tests = root.join("windows").join("tests");
    for entry in std::fs::read_dir(windows_tests)? {
        let path = entry?.path();
        if path.is_file()
            && path.extension().is_some_and(|ext| ext == "rs")
            && path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("native_"))
        {
            let source = std::fs::read_to_string(&path)?;
            let test_count = source.matches("#[test]").count();
            let reservation_count = source.matches("ActiveDesktop::reserve").count();
            if test_count > 0 && reservation_count == 0 {
                return Err(format!(
                    "native GUI test file {} is missing ActiveDesktop::reserve serialization",
                    path.display()
                )
                .into());
            }
        }
    }
    Ok(target_dir)
}

fn available_cpus() -> usize {
    std::thread::available_parallelism()
        .map(|cpus| cpus.get())
        .unwrap_or(1)
}

fn ci_thread_counts(available_cpus: usize) -> (usize, usize) {
    // Measured on 2-CPU Windows (dpk_sidequest, 47 unit tests): 1t=66.0s, 2t=36.9s, 4t=34.2s, 6t=37.7s, 8t=40.3s.
    // Measured on 2-CPU Windows (native_branch_workflows, 18 integration tests): 1t=22.2s, 2t=13.7s, 4t=12.1s, 6t=12.2s.
    // Measured on 4-CPU pinned Windows (soda-rs --lib --skip review_vdiff, 1,149 tests): 4t=81.51s, 6t=72.07s, 8t=75.45s.
    // Measured on 22-CPU Windows (soda-rs --lib): 4t=59.2s, 8t=42.1s, 12t=52.8s, 16t=57.5s.
    const MIN_CI_TEST_THREADS: usize = 4;
    const MAX_UNIT_TEST_THREADS: usize = 8;
    const MAX_INTEGRATION_TEST_THREADS: usize = 8;

    let threads = if available_cpus <= 1 {
        1
    } else {
        ((available_cpus * 3) / 2).max(MIN_CI_TEST_THREADS)
    };
    (
        threads.min(MAX_UNIT_TEST_THREADS),
        threads.min(MAX_INTEGRATION_TEST_THREADS),
    )
}

fn owned_args(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

fn ci_lint_commands() -> Vec<Vec<String>> {
    // Clippy runs in a single pass via `RUSTC_WORKSPACE_WRAPPER=clippy-driver` during
    // `build_workspace_test_binaries` so dependency crates compile once instead of twice.
    vec![owned_args(&["fmt", "--all", "--", "--check"])]
}

fn ci_build_test_args() -> &'static [&'static str] {
    // Build all unit and integration test targets plus bin artifacts (sd, soda-lints)
    // in one unified workspace graph so feature resolution stays identical and cold
    // targets never recompile between lints, unit tests, and integration tests.
    // Name only bins that have unit tests (soda-lints, xtask) instead of --bins, which
    // overrides `test = false` on `sd` and builds an extra 0-test binary; `sd.exe` is
    // still built automatically for `integration` tests via `CARGO_BIN_EXE_sd`.
    &[
        "--lib",
        "--bin",
        "soda-lints",
        "--bin",
        "xtask",
        "--test",
        "integration",
    ]
}

fn run_cargo_commands(root: &Path, commands: &[Vec<String>]) -> Result<()> {
    for args in commands {
        eprintln!("cargo {}", args.join(" "));
        let status = clean_cargo_command()
            .args(args)
            .current_dir(root)
            .status()?;
        if !status.success() {
            return Err(format!("cargo {} failed: {status}", args.join(" ")).into());
        }
    }
    Ok(())
}

fn run_soda_lints(root: &Path, target_dir: &Path) -> Result<()> {
    // Run the soda-lints binary directly instead of `cargo run --package soda-lints`,
    // which breaks workspace feature unification and recompiles soda-lints on cold targets (~12s).
    let soda_lints = soda_lints_binary(target_dir);
    for args in ci_soda_lints_commands() {
        eprintln!("{} {}", soda_lints.display(), args.join(" "));
        let status = Command::new(&soda_lints)
            .args(&args)
            .current_dir(root)
            .status()?;
        if !status.success() {
            return Err(format!("soda-lints {} failed: {status}", args.join(" ")).into());
        }
    }
    Ok(())
}

fn run_lawgiver(root: &Path) -> Result<()> {
    let args = ["enforce"];
    eprintln!("lawgiver {}", args.join(" "));
    let status = Command::new("lawgiver")
        .args(args)
        .current_dir(root)
        .status()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "lawgiver executable not found on PATH; install via https://github.com/supermem613/lawgiver/releases/latest",
                )
            } else {
                error
            }
        })?;
    if !status.success() {
        return Err(format!("lawgiver {} failed: {status}", args.join(" ")).into());
    }
    Ok(())
}

fn ci_soda_lints_commands() -> Vec<Vec<String>> {
    vec![
        owned_args(&[
            "check-ci",
            "src",
            "tests",
            "windows",
            "ui-contract",
            "xtask",
            "tools",
        ]),
        owned_args(&["check-structure", "src", "windows", "ui-contract", "xtask"]),
        owned_args(&[
            "check-policy",
            "src",
            "tests",
            "windows",
            "ui-contract",
            "xtask",
            "tools",
        ]),
    ]
}

fn soda_lints_binary(target_dir: &Path) -> PathBuf {
    target_dir.join("debug").join(if cfg!(windows) {
        "soda-lints.exe"
    } else {
        "soda-lints"
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct CompiledTestBinary {
    package_name: String,
    target_name: String,
    target_kinds: Vec<String>,
    manifest_dir: PathBuf,
    executable: PathBuf,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct TestInvocation {
    label: String,
    executable: PathBuf,
    manifest_dir: PathBuf,
    args: Vec<String>,
}

fn is_integration_test(binary: &CompiledTestBinary) -> bool {
    binary.target_kinds.iter().any(|kind| kind == "test")
}

fn is_lib_test(binary: &CompiledTestBinary) -> bool {
    binary.target_kinds.iter().any(|kind| kind == "lib")
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct CiTestLanes {
    gui_lane: Vec<TestInvocation>,
    main_non_gui: Vec<TestInvocation>,
    shared_aux: Vec<TestInvocation>,
}

const SODA_LIB_WORK_STEAL_MODULES: &[&str] = &["dpk_sidequest::", "remote_sync::", "git_engine::"];

fn plan_ci_test_lanes(
    binaries: &[CompiledTestBinary],
    unit_threads: usize,
    integration_threads: usize,
    windows_dual_lane: bool,
) -> CiTestLanes {
    let mut gui_lane = Vec::new();
    let mut fast_non_gui = Vec::new();
    let mut main_non_gui = Vec::new();
    let mut soda_lib_work_steal = Vec::new();

    for binary in binaries {
        let threads = if is_integration_test(binary) {
            integration_threads
        } else {
            unit_threads
        };
        if windows_dual_lane && binary.package_name == "soda-windows" {
            // Every soda-windows target serializes on ActiveDesktop::reserve; isolate it
            // onto the 1-thread desktop lane so it overlaps with CPU/IO non-GUI tests.
            gui_lane.push(TestInvocation {
                label: format!("{} ({})", binary.package_name, binary.target_name),
                executable: binary.executable.clone(),
                manifest_dir: binary.manifest_dir.clone(),
                args: owned_args(&["--test-threads", "1"]),
            });
            continue;
        }
        if windows_dual_lane && binary.package_name == "soda-rs" && is_lib_test(binary) {
            gui_lane.push(TestInvocation {
                label: format!(
                    "{} ({}) [review_vdiff]",
                    binary.package_name, binary.target_name
                ),
                executable: binary.executable.clone(),
                manifest_dir: binary.manifest_dir.clone(),
                args: owned_args(&["review_vdiff", "--test-threads", "1"]),
            });
            // Split the three slowest disjoint unit-test modules into the shared work-stealing
            // queue so whichever lane finishes first absorbs them instead of idling (~15s win).
            let chunk_threads = threads.min(2).to_string();
            for module in SODA_LIB_WORK_STEAL_MODULES {
                soda_lib_work_steal.push(TestInvocation {
                    label: format!(
                        "{} ({}) [{module}]",
                        binary.package_name, binary.target_name
                    ),
                    executable: binary.executable.clone(),
                    manifest_dir: binary.manifest_dir.clone(),
                    args: vec![
                        (*module).to_owned(),
                        "--skip".to_owned(),
                        "review_vdiff".to_owned(),
                        "--test-threads".to_owned(),
                        chunk_threads.clone(),
                    ],
                });
            }
            let mut main_args = vec!["--skip".to_owned(), "review_vdiff".to_owned()];
            for module in SODA_LIB_WORK_STEAL_MODULES {
                main_args.push("--skip".to_owned());
                main_args.push((*module).to_owned());
            }
            main_args.push("--test-threads".to_owned());
            main_args.push(threads.to_string());
            main_non_gui.push(TestInvocation {
                label: format!("{} ({}) [non-gui]", binary.package_name, binary.target_name),
                executable: binary.executable.clone(),
                manifest_dir: binary.manifest_dir.clone(),
                args: main_args,
            });
            continue;
        }
        if windows_dual_lane
            && binary.package_name == "soda-rs"
            && binary.target_name == "integration"
            && is_integration_test(binary)
        {
            gui_lane.push(TestInvocation {
                label: format!(
                    "{} ({}) [review_native_live]",
                    binary.package_name, binary.target_name
                ),
                executable: binary.executable.clone(),
                manifest_dir: binary.manifest_dir.clone(),
                args: owned_args(&["review_native_live", "--test-threads", "1"]),
            });
            main_non_gui.push(TestInvocation {
                label: format!("{} ({}) [non-gui]", binary.package_name, binary.target_name),
                executable: binary.executable.clone(),
                manifest_dir: binary.manifest_dir.clone(),
                args: vec![
                    "--skip".to_owned(),
                    "review_native_live".to_owned(),
                    "--test-threads".to_owned(),
                    threads.to_string(),
                ],
            });
            continue;
        }
        let is_main_soda = binary.package_name == "soda-rs"
            && (is_lib_test(binary) || is_integration_test(binary));
        // On Windows dual-lane, shared auxiliary crates run via work-stealing once either
        // primary lane finishes; cap at 2 threads so they finish quickly without starving
        // whichever primary lane is still running.
        let invocation_threads = if windows_dual_lane && !is_main_soda {
            threads.min(2)
        } else {
            threads
        };
        let invocation = TestInvocation {
            label: format!("{} ({})", binary.package_name, binary.target_name),
            executable: binary.executable.clone(),
            manifest_dir: binary.manifest_dir.clone(),
            args: vec!["--test-threads".to_owned(), invocation_threads.to_string()],
        };
        if is_main_soda {
            main_non_gui.push(invocation);
        } else {
            fast_non_gui.push(invocation);
        }
    }

    if windows_dual_lane {
        fast_non_gui.extend(soda_lib_work_steal);
        CiTestLanes {
            gui_lane,
            main_non_gui,
            shared_aux: fast_non_gui,
        }
    } else {
        // Run fast auxiliary workspace crates before the long soda-rs suites so
        // lint, contract, and xtask regressions fail fast.
        fast_non_gui.extend(main_non_gui);
        CiTestLanes {
            gui_lane,
            main_non_gui: fast_non_gui,
            shared_aux: Vec::new(),
        }
    }
}

fn verify_expected_test_binaries(
    binaries: &[CompiledTestBinary],
    windows_dual_lane: bool,
) -> std::result::Result<(), String> {
    let has_soda_lib = binaries
        .iter()
        .any(|b| b.package_name == "soda-rs" && is_lib_test(b));
    let has_soda_integration = binaries.iter().any(|b| {
        b.package_name == "soda-rs" && b.target_name == "integration" && is_integration_test(b)
    });
    let has_git2_integration = binaries.iter().any(|b| {
        b.package_name == "git2" && b.target_name == "integration" && is_integration_test(b)
    });
    if !has_soda_lib {
        return Err("expected compiled soda-rs lib test binary".to_owned());
    }
    if !has_soda_integration {
        return Err("expected compiled soda-rs integration test binary".to_owned());
    }
    if !has_git2_integration {
        return Err("expected compiled git2 integration test binary".to_owned());
    }
    if windows_dual_lane {
        let has_windows_integration = binaries.iter().any(|b| {
            b.package_name == "soda-windows"
                && b.target_name == "integration"
                && is_integration_test(b)
        });
        if !has_windows_integration {
            return Err("expected compiled soda-windows integration test binary".to_owned());
        }
    }
    Ok(())
}

#[cfg(test)]
fn vendor_git2_integration_source(root: &Path) -> PathBuf {
    root.join("vendor")
        .join("git2")
        .join("tests")
        .join("integration.rs")
}

fn build_workspace_test_binaries(
    root: &Path,
    extra_args: &[&str],
) -> Result<Vec<CompiledTestBinary>> {
    let clippy_driver = clippy_driver_path()?;
    let mut args = vec!["test", "--workspace"];
    args.extend_from_slice(extra_args);
    args.extend_from_slice(&["--no-run", "--message-format=json-render-diagnostics"]);
    eprintln!(
        "cargo {} (RUSTC_WORKSPACE_WRAPPER={}, CLIPPY_ARGS={})",
        args.join(" "),
        clippy_driver.display(),
        ci_clippy_args()
    );
    let output = clean_cargo_command()
        .args(&args)
        .current_dir(root)
        .env("RUSTC_WORKSPACE_WRAPPER", &clippy_driver)
        .env("CLIPPY_ARGS", ci_clippy_args())
        .output()?;
    if !output.stderr.is_empty() {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
    }
    if !output.status.success() {
        return Err(format!("cargo {} failed: {}", args.join(" "), output.status).into());
    }
    let stdout = String::from_utf8(output.stdout)?;
    let mut binaries = Vec::new();
    for line in stdout.lines() {
        let Ok(message) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if message["reason"].as_str() != Some("compiler-artifact") {
            continue;
        }
        if message["profile"]["test"].as_bool() != Some(true) {
            continue;
        }
        let Some(executable) = message["executable"].as_str() else {
            continue;
        };
        let Some(manifest_path) = message["manifest_path"].as_str() else {
            continue;
        };
        let Some(manifest_dir) = Path::new(manifest_path).parent() else {
            continue;
        };
        let target_name = message["target"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let target_kinds = message["target"]["kind"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        let package_name = message["package_id"]
            .as_str()
            .and_then(package_name_from_package_id)
            .unwrap_or_else(|| target_name.clone());
        binaries.push(CompiledTestBinary {
            package_name,
            target_name,
            target_kinds,
            manifest_dir: manifest_dir.to_path_buf(),
            executable: PathBuf::from(executable),
        });
    }
    binaries.sort_by(|left, right| {
        left.package_name
            .cmp(&right.package_name)
            .then_with(|| left.target_name.cmp(&right.target_name))
            .then_with(|| left.executable.cmp(&right.executable))
    });
    binaries.dedup_by(|left, right| left.executable == right.executable);
    Ok(binaries)
}

fn package_name_from_package_id(package_id: &str) -> Option<String> {
    // Cargo package_id formats:
    // - opaque URL spec (Cargo 1.77+): `path+file:///.../soda#soda-rs@1.9.0` or `path+file:///.../xtask#0.1.0`
    // - legacy space-separated: `soda-rs 1.9.0 (path+file:///...)`
    if let Some((_, fragment)) = package_id.split_once('#') {
        if let Some((name, _)) = fragment.split_once('@') {
            return Some(name.to_owned());
        }
        let base = package_id.split('#').next().unwrap_or("");
        return base.rsplit('/').next().map(str::to_owned);
    }
    package_id.split_whitespace().next().map(str::to_owned)
}

fn pop_shared_aux(
    queue: &std::sync::Mutex<std::collections::VecDeque<TestInvocation>>,
) -> Option<TestInvocation> {
    queue.lock().ok().and_then(|mut guard| guard.pop_front())
}

fn run_streaming_invocation(
    invocation: &TestInvocation,
    failures: &mut Vec<String>,
) -> std::result::Result<(), String> {
    eprintln!("running {} {}", invocation.label, invocation.args.join(" "));
    let status = Command::new(&invocation.executable)
        .args(&invocation.args)
        .current_dir(&invocation.manifest_dir)
        .env("CARGO_MANIFEST_DIR", &invocation.manifest_dir)
        .status()
        .map_err(|error| format!("failed to launch {}: {error}", invocation.label))?;
    if !status.success() {
        failures.push(format!("{} ({status})", invocation.label));
    }
    Ok(())
}

fn run_streaming_lane(
    invocations: &[TestInvocation],
    shared_aux: &std::sync::Mutex<std::collections::VecDeque<TestInvocation>>,
) -> std::result::Result<Vec<String>, String> {
    let mut failures = Vec::new();
    for invocation in invocations {
        run_streaming_invocation(invocation, &mut failures)?;
    }
    while let Some(invocation) = pop_shared_aux(shared_aux) {
        run_streaming_invocation(&invocation, &mut failures)?;
    }
    Ok(failures)
}

struct BufferedLaneOutcome {
    logs: Vec<String>,
    failures: Vec<String>,
}

fn run_buffered_invocation(
    invocation: &TestInvocation,
    logs: &mut Vec<String>,
    failures: &mut Vec<String>,
) -> std::result::Result<(), String> {
    let output = Command::new(&invocation.executable)
        .args(&invocation.args)
        .current_dir(&invocation.manifest_dir)
        .env("CARGO_MANIFEST_DIR", &invocation.manifest_dir)
        .output()
        .map_err(|error| format!("failed to launch {}: {error}", invocation.label))?;
    let mut combined = String::new();
    combined.push_str(&format!(
        "running [gui-lane] {} {}\n",
        invocation.label,
        invocation.args.join(" ")
    ));
    combined.push_str(&String::from_utf8_lossy(&output.stdout));
    if !output.stderr.is_empty() {
        combined.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    if !output.status.success() {
        failures.push(format!("{} ({})", invocation.label, output.status));
    }
    logs.push(combined);
    Ok(())
}

fn run_buffered_lane(
    invocations: &[TestInvocation],
    shared_aux: &std::sync::Mutex<std::collections::VecDeque<TestInvocation>>,
) -> std::result::Result<BufferedLaneOutcome, String> {
    let mut logs = Vec::with_capacity(invocations.len());
    let mut failures = Vec::new();
    for invocation in invocations {
        run_buffered_invocation(invocation, &mut logs, &mut failures)?;
    }
    while let Some(invocation) = pop_shared_aux(shared_aux) {
        run_buffered_invocation(&invocation, &mut logs, &mut failures)?;
    }
    Ok(BufferedLaneOutcome { logs, failures })
}

fn ci_soda_lints_invocations(root: &Path, target_dir: &Path) -> Vec<TestInvocation> {
    let executable = soda_lints_binary(target_dir);
    ci_soda_lints_commands()
        .into_iter()
        .map(|args| TestInvocation {
            label: format!("soda-lints {}", args.join(" ")),
            executable: executable.clone(),
            manifest_dir: root.to_path_buf(),
            args,
        })
        .collect()
}

// Measured on 2-vCPU GitHub Actions windows-latest (`46345565299` / `46347167114`):
// balanced dual lanes finish within 0.01s; >20s skew leaves one lane idle and risks pushing
// warm runs past the 4-minute billing cliff.
const CI_LANE_SKEW_WARN_SECS: f64 = 20.0;

fn ci_lane_skew_warning(non_gui_secs: f64, gui_secs: f64) -> Option<String> {
    let skew = (non_gui_secs - gui_secs).abs();
    if skew <= CI_LANE_SKEW_WARN_SECS {
        return None;
    }
    let slower = if non_gui_secs >= gui_secs {
        "non-gui-lane"
    } else {
        "gui-lane"
    };
    Some(format!(
        "CI dual-lane skew {skew:.1}s exceeds {CI_LANE_SKEW_WARN_SECS:.0}s threshold (non_gui={non_gui_secs:.1}s, gui={gui_secs:.1}s; {slower} is the bottleneck)"
    ))
}

struct StaticCiGates {
    target_dir: PathBuf,
    binaries: Vec<CompiledTestBinary>,
    build_secs: f64,
}

fn run_static_ci_gates(root: &Path) -> Result<StaticCiGates> {
    let target_dir = check_test_targets(root)?;
    catalogs::check(root)?;
    golden::validate_registry(root)?;
    run_lawgiver(root)?;
    let build_start = std::time::Instant::now();
    let lint_commands = ci_lint_commands();
    let (fmt_result, build_result) = std::thread::scope(|scope| {
        let fmt_handle = scope
            .spawn(|| run_cargo_commands(root, &lint_commands).map_err(|error| error.to_string()));
        let build_result = build_workspace_test_binaries(root, ci_build_test_args())
            .map_err(|error| error.to_string());
        let fmt_result = match fmt_handle.join() {
            Ok(result) => result,
            Err(_) => Err("cargo fmt thread panicked".to_owned()),
        };
        (fmt_result, build_result)
    });
    let build_secs = build_start.elapsed().as_secs_f64();
    fmt_result.map_err(std::io::Error::other)?;
    let binaries = build_result.map_err(std::io::Error::other)?;
    verify_expected_test_binaries(&binaries, cfg!(windows)).map_err(std::io::Error::other)?;
    Ok(StaticCiGates {
        target_dir,
        binaries,
        build_secs,
    })
}

fn lint(root: &Path) -> Result<i32> {
    let gates = run_static_ci_gates(root)?;
    run_soda_lints(root, &gates.target_dir)?;
    Ok(0)
}

fn ci(root: &Path, github_actions: bool) -> Result<i32> {
    let StaticCiGates {
        target_dir,
        binaries,
        build_secs,
    } = run_static_ci_gates(root)?;
    let windows_dual_lane = cfg!(windows);
    if !windows_dual_lane {
        run_soda_lints(root, &target_dir)?;
    }

    let (unit_threads, integration_threads) = ci_thread_counts(available_cpus());
    let lanes = plan_ci_test_lanes(
        &binaries,
        unit_threads,
        integration_threads,
        windows_dual_lane,
    );
    let mut shared_aux = std::collections::VecDeque::new();
    if windows_dual_lane {
        shared_aux.extend(ci_soda_lints_invocations(root, &target_dir));
    }
    shared_aux.extend(lanes.shared_aux);
    let shared_aux = std::sync::Mutex::new(shared_aux);

    let has_gui_lane = !lanes.gui_lane.is_empty();
    let (gui_result, non_gui_result, gui_secs, non_gui_secs) = std::thread::scope(|scope| {
        let gui_handle = has_gui_lane.then(|| {
            scope.spawn(|| {
                let start = std::time::Instant::now();
                let outcome = run_buffered_lane(&lanes.gui_lane, &shared_aux);
                (outcome, start.elapsed().as_secs_f64())
            })
        });
        let non_gui_start = std::time::Instant::now();
        let non_gui_result = run_streaming_lane(&lanes.main_non_gui, &shared_aux);
        let non_gui_secs = non_gui_start.elapsed().as_secs_f64();
        let (gui_result, gui_secs) = match gui_handle {
            Some(handle) => match handle.join() {
                Ok(joined) => joined,
                Err(_) => (Err("gui test lane panicked".to_owned()), 0.0),
            },
            None => (
                Ok(BufferedLaneOutcome {
                    logs: Vec::new(),
                    failures: Vec::new(),
                }),
                0.0,
            ),
        };
        (gui_result, non_gui_result, gui_secs, non_gui_secs)
    });

    let gui_outcome = gui_result.map_err(std::io::Error::other)?;
    for log in gui_outcome.logs {
        eprint!("{log}");
    }
    let non_gui_failures = non_gui_result.map_err(std::io::Error::other)?;

    if windows_dual_lane && has_gui_lane {
        let skew = (non_gui_secs - gui_secs).abs();
        eprintln!(
            "ci-timing: build={build_secs:.1}s non_gui_lane={non_gui_secs:.1}s gui_lane={gui_secs:.1}s lane_skew={skew:.1}s"
        );
        if let Some(warning) = ci_lane_skew_warning(non_gui_secs, gui_secs) {
            if github_actions {
                println!("::warning::{warning}");
            }
            eprintln!("warning: {warning}");
        }
    } else {
        eprintln!("ci-timing: build={build_secs:.1}s test_lane={non_gui_secs:.1}s");
    }

    let mut all_failures = non_gui_failures;
    all_failures.extend(gui_outcome.failures);
    if !all_failures.is_empty() {
        return Err(format!("CI test failures: {}", all_failures.join(", ")).into());
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;
    use tempfile::tempdir;

    #[test]
    fn quality_ci_rejects_warning() {
        let fixture = tempdir().expect("temporary warning fixture");
        fs::write(
            fixture.path().join("Cargo.toml"),
            "[package]\nname = \"lint-warning-fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .expect("write warning fixture manifest");
        fs::create_dir(fixture.path().join("src"))
            .expect("create warning fixture source directory");
        // Exercise a warn-by-default Clippy lint (`clippy::needless_return`) to prove
        // single-pass `RUSTC_WORKSPACE_WRAPPER=clippy-driver` + `CLIPPY_ARGS=-Dwarnings`
        // enforces Clippy warnings as errors during `cargo test --no-run`.
        fs::write(
            fixture.path().join("src").join("lib.rs"),
            "pub fn lint_probe(value: i32) -> i32 { return value + 1; }\n",
        )
        .expect("write warning fixture source");

        let clippy_driver = super::clippy_driver_path().expect("resolve clippy-driver");
        let cargo = PathBuf::from("cargo");
        let warning_status = Command::new(cargo)
            .arg("test")
            .arg("--manifest-path")
            .arg(fixture.path().join("Cargo.toml"))
            .arg("--target-dir")
            .arg(fixture.path().join("target"))
            .arg("--no-run")
            .arg("--config")
            .arg("build.rustflags=[]")
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env("RUSTC_WORKSPACE_WRAPPER", &clippy_driver)
            .env("CLIPPY_ARGS", super::ci_clippy_args())
            .env("CARGO_HOME", fixture.path())
            .status()
            .expect("run warning fixture");
        assert!(
            !warning_status.success(),
            "warning fixture must fail under single-pass clippy-driver -Dwarnings"
        );
    }

    #[test]
    fn ci_covers_workspace_and_native_semantic_gate() {
        let commands = super::ci_lint_commands();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask has a repository parent");
        let cargo_config = fs::read_to_string(root.join(".cargo").join("config.toml"))
            .expect("repository Cargo config");
        assert!(
            !cargo_config
                .lines()
                .any(|line| line.trim_start().starts_with("rustflags")),
            "repository rustflags must not cap Clippy warnings"
        );
        assert_eq!(commands, vec![vec!["fmt", "--all", "--", "--check"]]);
        assert_eq!(super::ci_clippy_args(), "-Dwarnings");
        assert!(
            super::clippy_driver_path()
                .expect("clippy-driver must be installed")
                .is_file(),
            "clippy-driver executable must exist"
        );
        let git2_manifest = fs::read_to_string(root.join("vendor").join("git2").join("Cargo.toml"))
            .expect("read vendored git2 Cargo.toml");
        assert!(
            git2_manifest.contains("[lints.clippy]"),
            "vendored git2 must opt out of workspace Clippy gating for single-pass builds"
        );
        assert_eq!(
            super::ci_build_test_args(),
            [
                "--lib",
                "--bin",
                "soda-lints",
                "--bin",
                "xtask",
                "--test",
                "integration",
            ]
        );
        let lint_commands = super::ci_soda_lints_commands();
        assert_eq!(
            lint_commands,
            vec![
                vec![
                    "check-ci",
                    "src",
                    "tests",
                    "windows",
                    "ui-contract",
                    "xtask",
                    "tools"
                ],
                vec!["check-structure", "src", "windows", "ui-contract", "xtask"],
                vec![
                    "check-policy",
                    "src",
                    "tests",
                    "windows",
                    "ui-contract",
                    "xtask",
                    "tools",
                ],
            ]
        );
        assert!(
            super::vendor_git2_integration_source(root).is_file(),
            "vendored git2 integration suite must exist for CI compilation"
        );
        assert!(
            root.join("vendor")
                .join("git2")
                .join("tests")
                .join("cases")
                .join("soda_checkout.rs")
                .is_file(),
            "vendored git2 soda_checkout test cases must exist"
        );
    }

    #[test]
    fn ci_rejects_direct_integration_test_targets() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask has a repository parent");
        let _ =
            super::check_test_targets(root).expect("workspace integration targets must be grouped");
    }

    #[test]
    fn ci_serializes_every_native_live_test() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask has a repository parent");
        let source = fs::read_to_string(
            root.join("tests")
                .join("cases")
                .join("review_native_live.rs"),
        )
        .expect("read native live integration tests");
        let mut missing = Vec::new();
        let lines = source.lines().collect::<Vec<_>>();
        let mut i = 0;
        while i < lines.len() {
            if lines[i].trim() == "#[test]" {
                let mut j = i + 1;
                while j < lines.len() && !lines[j].trim().starts_with("fn ") {
                    j += 1;
                }
                if j < lines.len() {
                    let name = lines[j]
                        .trim()
                        .strip_prefix("fn ")
                        .and_then(|rest| rest.split(['(', '<']).next())
                        .unwrap_or("<unknown>")
                        .to_owned();
                    let mut k = j + 1;
                    while k < lines.len() && lines[k].trim() != "#[test]" {
                        k += 1;
                    }
                    let block = lines[j..k].join("\n");
                    if !block.contains("ActiveDesktop::reserve") {
                        missing.push(name);
                    }
                    i = k;
                    continue;
                }
            }
            i += 1;
        }
        assert!(
            missing.is_empty(),
            "native live tests missing ActiveDesktop::reserve: {missing:?}"
        );
    }

    #[test]
    fn test_target_guard_accepts_approved_umbrella_shapes() {
        let metadata = serde_json::json!({
            "workspace_members": ["soda-rs"],
            "packages": [{
                "id": "soda-rs",
                "name": "soda-rs",
                "targets": [{
                    "kind": ["test"],
                    "name": "integration",
                    "src_path": "C:\\repo\\tests\\integration.rs"
                }]
            }]
        });
        assert_eq!(super::validate_test_targets(&metadata), Ok(()));
    }

    #[test]
    fn test_target_guard_rejects_direct_test_shapes() {
        let metadata = serde_json::json!({
            "workspace_members": ["soda-rs"],
            "packages": [{
                "id": "soda-rs",
                "name": "soda-rs",
                "targets": [
                    {
                        "kind": ["test"],
                        "name": "first",
                        "src_path": "C:\\repo\\tests\\first.rs"
                    },
                    {
                        "kind": ["test"],
                        "name": "second",
                        "src_path": "C:\\repo\\tests\\second.rs"
                    }
                ]
            }]
        });
        let error = super::validate_test_targets(&metadata).expect_err("direct targets must fail");
        assert!(error.contains("2 test targets"));
    }

    #[test]
    fn ci_scales_threads_for_measured_cpu_counts() {
        let actual = [1, 2, 3, 4, 5, 6, 16, 32].map(super::ci_thread_counts);
        assert_eq!(
            actual,
            [
                (1, 1),
                (4, 4),
                (4, 4),
                (6, 6),
                (7, 7),
                (8, 8),
                (8, 8),
                (8, 8),
            ]
        );
    }

    #[test]
    fn ci_dual_lane_plan_partitions_gui_and_non_gui_disjointly() {
        let binaries = vec![
            super::CompiledTestBinary {
                package_name: "soda-rs".to_owned(),
                target_name: "soda_rs".to_owned(),
                target_kinds: vec!["lib".to_owned()],
                manifest_dir: PathBuf::from("C:\\repo"),
                executable: PathBuf::from("C:\\repo\\target\\soda_rs.exe"),
            },
            super::CompiledTestBinary {
                package_name: "soda-rs".to_owned(),
                target_name: "sd".to_owned(),
                target_kinds: vec!["bin".to_owned()],
                manifest_dir: PathBuf::from("C:\\repo"),
                executable: PathBuf::from("C:\\repo\\target\\sd_test.exe"),
            },
            super::CompiledTestBinary {
                package_name: "soda-rs".to_owned(),
                target_name: "integration".to_owned(),
                target_kinds: vec!["test".to_owned()],
                manifest_dir: PathBuf::from("C:\\repo"),
                executable: PathBuf::from("C:\\repo\\target\\integration.exe"),
            },
            super::CompiledTestBinary {
                package_name: "soda-windows".to_owned(),
                target_name: "soda_windows".to_owned(),
                target_kinds: vec!["lib".to_owned()],
                manifest_dir: PathBuf::from("C:\\repo\\windows"),
                executable: PathBuf::from("C:\\repo\\target\\soda_windows.exe"),
            },
            super::CompiledTestBinary {
                package_name: "soda-windows".to_owned(),
                target_name: "integration".to_owned(),
                target_kinds: vec!["test".to_owned()],
                manifest_dir: PathBuf::from("C:\\repo\\windows"),
                executable: PathBuf::from("C:\\repo\\target\\windows_integration.exe"),
            },
            super::CompiledTestBinary {
                package_name: "git2".to_owned(),
                target_name: "integration".to_owned(),
                target_kinds: vec!["test".to_owned()],
                manifest_dir: PathBuf::from("C:\\repo\\vendor\\git2"),
                executable: PathBuf::from("C:\\repo\\target\\git2_integration.exe"),
            },
            super::CompiledTestBinary {
                package_name: "xtask".to_owned(),
                target_name: "xtask".to_owned(),
                target_kinds: vec!["bin".to_owned()],
                manifest_dir: PathBuf::from("C:\\repo\\xtask"),
                executable: PathBuf::from("C:\\repo\\target\\xtask.exe"),
            },
        ];

        assert_eq!(
            super::verify_expected_test_binaries(&binaries, true),
            Ok(())
        );
        let without_git2: Vec<_> = binaries
            .iter()
            .filter(|binary| binary.package_name != "git2")
            .cloned()
            .collect();
        assert!(
            super::verify_expected_test_binaries(&without_git2, true).is_err(),
            "CI must fail if vendored git2 integration tests disappear from the workspace build"
        );

        let lanes = super::plan_ci_test_lanes(&binaries, 6, 6, true);
        assert_eq!(
            lanes.gui_lane.len(),
            4,
            "Windows GUI lane must own only the 4 desktop targets"
        );
        assert_eq!(
            lanes.gui_lane[0].args,
            ["review_vdiff", "--test-threads", "1"]
        );
        assert_eq!(
            lanes.gui_lane[1].args,
            ["review_native_live", "--test-threads", "1"]
        );
        assert_eq!(lanes.gui_lane[2].args, ["--test-threads", "1"]);
        assert_eq!(lanes.gui_lane[3].args, ["--test-threads", "1"]);

        assert_eq!(
            lanes.shared_aux.len(),
            6,
            "Windows shared work-stealing queue must own auxiliary workspace targets and split soda-rs unit modules"
        );
        assert_eq!(lanes.shared_aux[0].label, "soda-rs (sd)");
        assert_eq!(lanes.shared_aux[0].args, ["--test-threads", "2"]);
        assert_eq!(lanes.shared_aux[1].label, "git2 (integration)");
        assert_eq!(lanes.shared_aux[1].args, ["--test-threads", "2"]);
        assert_eq!(lanes.shared_aux[2].label, "xtask (xtask)");
        assert_eq!(lanes.shared_aux[2].args, ["--test-threads", "2"]);
        assert_eq!(
            lanes.shared_aux[3].args,
            [
                "dpk_sidequest::",
                "--skip",
                "review_vdiff",
                "--test-threads",
                "2"
            ]
        );
        assert_eq!(
            lanes.shared_aux[4].args,
            [
                "remote_sync::",
                "--skip",
                "review_vdiff",
                "--test-threads",
                "2"
            ]
        );
        assert_eq!(
            lanes.shared_aux[5].args,
            [
                "git_engine::",
                "--skip",
                "review_vdiff",
                "--test-threads",
                "2"
            ]
        );

        assert_eq!(
            lanes.main_non_gui.len(),
            2,
            "Windows non-GUI lane must own only disjoint soda-rs lib and integration"
        );
        assert_eq!(
            lanes.main_non_gui[0].args,
            [
                "--skip",
                "review_vdiff",
                "--skip",
                "dpk_sidequest::",
                "--skip",
                "remote_sync::",
                "--skip",
                "git_engine::",
                "--test-threads",
                "6"
            ]
        );
        assert_eq!(
            lanes.main_non_gui[1].args,
            ["--skip", "review_native_live", "--test-threads", "6"]
        );

        let non_win = super::plan_ci_test_lanes(&binaries, 6, 6, false);
        assert!(non_win.gui_lane.is_empty());
        assert!(non_win.shared_aux.is_empty());
        assert_eq!(non_win.main_non_gui.len(), binaries.len());
    }

    #[test]
    fn ci_runs_the_test_sleep_source_lint() {
        let commands = super::ci_soda_lints_commands();
        let expected = [
            "check-ci",
            "src",
            "tests",
            "windows",
            "ui-contract",
            "xtask",
            "tools",
        ];
        let actual = commands
            .iter()
            .find(|command| command.iter().any(|arg| arg == "check-ci"));
        assert_eq!(
            actual.map(|command| command.iter().map(String::as_str).collect::<Vec<_>>()),
            Some(expected.to_vec())
        );
    }

    #[test]
    fn ci_workflow_runs_windows_and_linux_jobs_with_xtask_and_extensions() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask has a repository parent");
        let workflow = fs::read_to_string(root.join(".github").join("workflows").join("ci.yml"))
            .expect("read CI workflow");
        let job_headers = workflow
            .lines()
            .filter(|line| {
                line.starts_with("  ")
                    && !line.starts_with("   ")
                    && line.trim_end().ends_with(':')
                    && !line.trim_start().starts_with('#')
            })
            .collect::<Vec<_>>();
        // Top-level indented keys appear under `on:` (push/pull_request), `concurrency:`,
        // `permissions:`, and `jobs:`. Verify both the Windows and Linux jobs exist under `jobs:`.
        let jobs_section = workflow
            .split_once("\njobs:")
            .expect("CI workflow must declare jobs:")
            .1;
        let declared_jobs = jobs_section
            .lines()
            .filter(|line| {
                line.starts_with("  ") && !line.starts_with("   ") && line.trim_end().ends_with(':')
            })
            .collect::<Vec<_>>();
        assert_eq!(
            declared_jobs,
            vec!["  windows:", "  linux:"],
            "CI workflow must run Windows and Linux jobs, found {declared_jobs:?} (all indented headers: {job_headers:?})"
        );
        let linux_section = jobs_section
            .split_once("\n  linux:")
            .expect("CI workflow must declare linux job")
            .1;
        assert!(
            linux_section.contains("runs-on: ubuntu-latest"),
            "Linux CI job must run on ubuntu-latest"
        );
        assert!(
            linux_section.contains("cargo xtask ci"),
            "Linux CI job must run `cargo xtask ci`"
        );
        assert!(
            linux_section.contains("check-golden-paths")
                && linux_section.contains("--protect-guards"),
            "Linux CI job must run protected golden-path checks"
        );
        let windows_section = jobs_section
            .split_once("\n  windows:")
            .expect("CI workflow must declare windows job")
            .1
            .split_once("\n  linux:")
            .expect("CI workflow must declare linux job after windows")
            .0;
        assert!(
            windows_section.contains("xtask.exe ci") || windows_section.contains("cargo xtask ci"),
            "Windows CI job must run xtask CI"
        );
        assert!(
            windows_section.contains("check-golden-paths")
                && windows_section.contains("--protect-guards"),
            "Windows CI job must run protected golden-path checks"
        );
        assert!(
            linux_section.contains("bash extensions/copilot-cli/test/git-safety.smoke.sh"),
            "Linux CI job must run the bash git-safety smoke suite"
        );
        let before_steps = jobs_section
            .split_once("\n    steps:")
            .expect("CI job must declare steps:")
            .0;
        assert!(
            !before_steps.contains("runner."),
            "GitHub Actions disallows `runner.*` context in job-level env before steps:"
        );
        assert!(
            workflow.contains("cargo xtask ci"),
            "CI workflow must run `cargo xtask ci`"
        );
        assert!(
            workflow.contains("extensions/obsidian") && workflow.contains("extensions/vscode"),
            "CI workflow must test both Obsidian and VS Code extensions"
        );
        assert!(
            workflow.contains("timeout-minutes: 10"),
            "CI workflow must preserve the 10-minute cold-build timeout ceiling"
        );
        assert!(
            workflow.contains("-C link-arg=/DEBUG:NONE"),
            "CI workflow must disable linker PDB emission via /DEBUG:NONE"
        );
        assert!(
            workflow.contains(
                "CARGO_INCREMENTAL: ${{ steps.rust-cache.outputs.cache-matched-key != '' && '1' || '0' }}"
            ),
            "CI workflow must gate CARGO_INCREMENTAL on a base rust-cache hit"
        );
        assert!(
            workflow.contains("schedule:") && workflow.contains("cold-run:"),
            "CI workflow must include the weekly cold empty-cache canary and cold-run dispatch input"
        );
        assert!(
            workflow.contains("GITHUB_STEP_SUMMARY") && workflow.contains("$warmWarnSec = 240.0"),
            "CI workflow must emit the timing scorecard and warm 4-minute billing guard"
        );
        assert!(
            workflow.contains("key: windows-cargo-reg-${{ steps.env.outputs.cargo-reg-hash }}"),
            "Cargo registry cache key must use normalized cargo-reg-hash so soda-rs version bumps stay a hit"
        );
        assert!(
            workflow.contains("$incrPayload = @(\"manifest\", \"vendor\\git2\", \"windows\", \"ui-contract\")"),
            "incr-deps-hash must cover the inputs of soda-rs without its version, which is fixed in this job"
        );
        assert!(
            workflow.contains(
                "$env:RUST_CACHE_HIT -eq \"true\" -and $env:INCR_CACHE_HIT -eq \"true\""
            ),
            "CI scorecard must classify warm-full only when both target and incremental caches are exact primary hits"
        );
        let reg_restore = workflow
            .split_once("name: Restore Cargo registry cache")
            .expect("CI workflow must declare Restore Cargo registry cache")
            .1
            .split_once("name: Restore Rust build target cache")
            .expect("Restore Rust build target cache follows registry restore")
            .0;
        let reg_paths = reg_restore
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("~/.cargo/"))
            .collect::<Vec<_>>();
        assert_eq!(
            reg_paths,
            vec!["~/.cargo/registry/cache", "~/.cargo/registry/index"],
            "Cargo registry cache must store compressed archives + index only (excluding registry/src)"
        );
        let cache_keys = workflow
            .lines()
            .map(str::trim)
            .filter_map(|line| line.strip_prefix("key: "))
            .collect::<Vec<_>>();
        assert!(
            cache_keys.len() >= 4,
            "expected tiered cache keys in ci.yml, found {cache_keys:?}"
        );
        for key in &cache_keys {
            assert!(
                (key.starts_with("windows-") || key.starts_with("linux-")) && key.contains("${{"),
                "cache key `{key}` must be content-addressed under windows-* or linux-*"
            );
            let has_manual_version = key.split('-').any(|seg| {
                seg.starts_with('v')
                    && seg.len() >= 2
                    && seg[1..].bytes().all(|b| b.is_ascii_digit())
            });
            assert!(
                !has_manual_version,
                "cache key `{key}` must use content hashes instead of manual -vN suffixes"
            );
        }
    }

    // Guards against the CI regression on run 46450395354 where bumping `soda-rs`
    // from 1.9.2 to 1.10.0 produced an unchanged `incr-deps-hash`, causing a false
    // primary-key hit on the stale 1.9.2 incremental cache (0% reuse, +104s compile)
    // and skipping incremental cache save, while the scorecard treated a partial
    // incremental match as `warm-full`.
    #[cfg(windows)]
    #[test]
    fn ci_cache_hashes_and_scorecard_handle_soda_version_bumps() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask has a repository parent");
        let workflow = fs::read_to_string(root.join(".github").join("workflows").join("ci.yml"))
            .expect("read CI workflow")
            .replace("\r\n", "\n");

        let hash_start = workflow
            .find("          function Get-NormalizedTreeHash")
            .expect("locate Get-NormalizedTreeHash in ci.yml");
        let hash_end = workflow[hash_start..]
            .find("          $runExtensions = \"true\"")
            .expect("locate end of cache hash block in ci.yml")
            + hash_start;
        let hash_script = workflow[hash_start..hash_end]
            .lines()
            .map(|line| line.strip_prefix("          ").unwrap_or(line))
            .collect::<Vec<_>>()
            .join("\n");

        let run_hash_block = |version: &str| -> std::collections::BTreeMap<String, String> {
            let repo = tempdir().expect("temp repo for hash check");
            for dir in [
                "vendor/git2",
                "windows",
                "tools",
                "ui-contract",
                "xtask",
                ".cargo",
            ] {
                fs::create_dir_all(repo.path().join(dir)).expect("create fixture dir");
                fs::write(repo.path().join(dir).join("marker.txt"), "unchanged\n")
                    .expect("write fixture marker");
            }
            fs::write(
                repo.path().join(".cargo/config.toml"),
                "[alias]\nxtask = \"run --package xtask --\"\n",
            )
            .expect("write cargo config");
            fs::write(
                repo.path().join("Cargo.toml"),
                format!(
                    "[package]\nname = \"soda-rs\"\nversion = \"{version}\"\nedition = \"2021\"\n"
                ),
            )
            .expect("write Cargo.toml");
            fs::write(
                repo.path().join("Cargo.lock"),
                format!(
                    "version = 4\n\n[[package]]\nname = \"soda-rs\"\nversion = \"{version}\"\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.219\"\n"
                ),
            )
            .expect("write Cargo.lock");

            let out_file = repo.path().join("github-output.txt");
            let script_file = repo.path().join("run-hashes.ps1");
            fs::write(
                &script_file,
                format!("$fastTemp = $env:TEMP\n{hash_script}\n"),
            )
            .expect("write hash runner script");

            let output = Command::new("pwsh")
                .current_dir(repo.path())
                .args(["-NoProfile", "-NonInteractive", "-File"])
                .arg(&script_file)
                .env("GITHUB_OUTPUT", &out_file)
                .output()
                .expect("execute ci.yml hash block in pwsh");
            assert!(
                output.status.success(),
                "ci.yml hash block failed:\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            // The build must see one version, so that a release keeps the incremental cache.
            for (file, expected) in [
                (
                    "Cargo.toml",
                    "[package]\nname = \"soda-rs\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
                ),
                (
                    "Cargo.lock",
                    "version = 4\n\n[[package]]\nname = \"soda-rs\"\nversion = \"0.0.0\"\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.219\"\n",
                ),
            ] {
                let built = fs::read_to_string(repo.path().join(file)).expect("read built manifest");
                assert_eq!(built, expected, "{file} must use the fixed CI version");
            }
            let raw = fs::read_to_string(&out_file).expect("read GITHUB_OUTPUT");
            raw.lines()
                .filter_map(|line| line.split_once('='))
                .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
                .collect()
        };

        let outputs_192 = run_hash_block("1.9.2");
        let outputs_193 = run_hash_block("1.9.3");
        let outputs_1100 = run_hash_block("1.10.0");

        assert_eq!(
            outputs_192.get("deps-hash"),
            outputs_1100.get("deps-hash"),
            "deps-hash must stay stable across root soda-rs version bumps"
        );
        let reg_192 = outputs_192
            .get("cargo-reg-hash")
            .expect("ci.yml must emit cargo-reg-hash");
        let reg_1100 = outputs_1100
            .get("cargo-reg-hash")
            .expect("ci.yml must emit cargo-reg-hash");
        assert_eq!(
            reg_192, reg_1100,
            "cargo-reg-hash must stay stable when only root soda-rs version changes in Cargo.lock"
        );
        assert_eq!(
            outputs_192.get("incr-deps-hash"),
            outputs_1100.get("incr-deps-hash"),
            "incr-deps-hash must stay stable because the build always sees the fixed version"
        );
        let refresh = |outputs: &std::collections::BTreeMap<String, String>| {
            outputs.get("incr-refresh").cloned()
        };
        assert_eq!(refresh(&outputs_192).as_deref(), Some("1.9"));
        assert_eq!(refresh(&outputs_193).as_deref(), Some("1.9"));
        assert_eq!(refresh(&outputs_1100).as_deref(), Some("1.10"));
        let incr_key = "windows-rust-incr-${{ steps.env.outputs.rustc-hash }}-${{ steps.env.outputs.incr-deps-hash }}-";
        let full_key = format!("key: {incr_key}${{{{ steps.env.outputs.incr-refresh }}}}\n");
        assert_eq!(
            workflow.matches(&full_key).count(),
            2,
            "restore and save must use the same incremental cache key"
        );
        assert!(
            workflow.contains(&format!("restore-keys: |\n            {incr_key}\n")),
            "a minor release must start from the previous incremental cache"
        );

        let scorecard_marker = "- name: CI timing scorecard and warm budget check";
        let scorecard_step = workflow
            .split_once(scorecard_marker)
            .expect("locate scorecard step in ci.yml")
            .1;
        let scorecard_body = scorecard_step
            .split_once("        run: |\n")
            .expect("locate scorecard run block in ci.yml")
            .1;
        let scorecard_script = scorecard_body
            .lines()
            .take_while(|line| line.is_empty() || line.starts_with("          "))
            .map(|line| line.strip_prefix("          ").unwrap_or(line))
            .collect::<Vec<_>>()
            .join("\n");

        let scratch = tempdir().expect("temp dir for scorecard check");
        let scorecard_file = scratch.path().join("scorecard.ps1");
        fs::write(&scorecard_file, &scorecard_script).expect("write scorecard script");

        let run_scorecard = |incr_hit: &str, incr_matched: &str| {
            let summary_file = scratch.path().join(format!("summary-{incr_hit}.md"));
            let output = Command::new("pwsh")
                .args(["-NoProfile", "-NonInteractive", "-File"])
                .arg(&scorecard_file)
                .env("JOB_START_UTC", "2020-01-01T00:00:00Z")
                .env("CPU_NAME", "AMD EPYC 7763 64-Core Processor")
                .env("COLD_RUN", "false")
                .env("RUN_EXTENSIONS", "false")
                .env("CARGO_REG_HIT", "true")
                .env("RUST_CACHE_HIT", "true")
                .env("RUST_CACHE_MATCHED", "windows-target-abc")
                .env("INCR_CACHE_HIT", incr_hit)
                .env("INCR_CACHE_MATCHED", incr_matched)
                .env("CI_RUN_OUTCOME", "success")
                .env("GITHUB_STEP_SUMMARY", &summary_file)
                .output()
                .expect("execute ci.yml scorecard script in pwsh");
            (
                output.status.success(),
                String::from_utf8_lossy(&output.stdout).into_owned(),
            )
        };

        let (semi_ok, semi_out) = run_scorecard("false", "windows-rust-incr-stale");
        assert!(
            semi_ok && semi_out.contains("| Mode | `semi-warm` |"),
            "partial/missed incremental cache must classify as semi-warm and pass; got ok={semi_ok}, stdout:\n{semi_out}"
        );

        let (warm_ok, warm_out) = run_scorecard("true", "windows-rust-incr-exact");
        assert!(
            !warm_ok
                && warm_out.contains("| Mode | `warm-full` |")
                && warm_out.contains("::error::Warm CI regression:"),
            "exact target + incremental cache hits above the hard cap must classify as warm-full and fail; got ok={warm_ok}, stdout:\n{warm_out}"
        );
    }

    fn parse_lockfile_package_versions(lockfile: &str) -> Vec<(String, String)> {
        let normalized = lockfile.replace("\r\n", "\n");
        let mut packages = Vec::new();
        for block in normalized.split("\n[[package]]\n").skip(1) {
            let mut name = None;
            let mut version = None;
            for line in block.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("name = \"") {
                    name = rest.strip_suffix('"').map(str::to_owned);
                } else if let Some(rest) = trimmed.strip_prefix("version = \"") {
                    version = rest.strip_suffix('"').map(str::to_owned);
                }
                if name.is_some() && version.is_some() {
                    break;
                }
            }
            if let (Some(name), Some(version)) = (name, version) {
                packages.push((name, version));
            }
        }
        packages
    }

    #[test]
    fn xtask_dependency_graph_stays_lightweight_and_proc_macro_free() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask has a repository parent");
        let output = Command::new("cargo")
            .current_dir(root)
            .args([
                "tree",
                "-p",
                "xtask",
                "--edges",
                "normal,build",
                "--prefix",
                "none",
                "--locked",
                "--offline",
            ])
            .output()
            .expect("run cargo tree -p xtask");
        assert!(
            output.status.success(),
            "cargo tree -p xtask failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).expect("cargo tree output is UTF-8");
        let crates = stdout
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .collect::<std::collections::BTreeSet<_>>();
        // Measured baseline on commit 918e6d7: 20 unique crates (including xtask) in
        // `cargo tree -p xtask --edges normal,build --prefix none` (zero proc-macros so
        // cold serial `cargo xtask ci` startup stays fast).
        assert!(
            crates.len() <= 25,
            "xtask resolved dependency graph grew to {} crates (cap 25): {crates:?}",
            crates.len()
        );
        for heavy in ["syn", "quote", "proc-macro2", "serde_derive"] {
            assert!(
                !crates.contains(heavy),
                "xtask must stay free of proc-macro crate `{heavy}` to keep cold CI startup fast"
            );
        }
    }

    #[test]
    fn cargo_lock_duplicate_crate_versions_stay_within_measured_cap() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask has a repository parent");
        let lockfile = fs::read_to_string(root.join("Cargo.lock")).expect("read Cargo.lock");
        let packages = parse_lockfile_package_versions(&lockfile);
        let mut versions_by_name: std::collections::BTreeMap<
            String,
            std::collections::BTreeSet<String>,
        > = std::collections::BTreeMap::new();
        for (name, version) in packages {
            versions_by_name.entry(name).or_default().insert(version);
        }
        let duplicates = versions_by_name
            .into_iter()
            .filter(|(_, versions)| versions.len() > 1)
            .collect::<Vec<_>>();
        // Measured baseline on commit 918e6d7: 15 duplicate crate names in Cargo.lock
        // (bitflags, defmt, getrandom, syn, wasi, windows-sys, windows-targets, 8 windows_* import libs).
        const MAX_CARGO_LOCK_DUPLICATE_CRATES: usize = 15;
        assert!(
            duplicates.len() <= MAX_CARGO_LOCK_DUPLICATE_CRATES,
            "Cargo.lock duplicate crate count {} exceeds cap {MAX_CARGO_LOCK_DUPLICATE_CRATES}; inspect with `cargo tree -d --depth 1`: {duplicates:?}",
            duplicates.len()
        );
    }

    #[test]
    fn ci_lane_skew_warning_triggers_only_above_threshold() {
        assert_eq!(super::ci_lane_skew_warning(101.9, 102.0), None);
        assert_eq!(super::ci_lane_skew_warning(120.0, 100.0), None);
        let non_gui_warn =
            super::ci_lane_skew_warning(130.5, 100.0).expect("30.5s skew must trigger warning");
        assert!(
            non_gui_warn.contains("non-gui-lane") && non_gui_warn.contains("30.5s"),
            "unexpected non-gui skew warning: {non_gui_warn}"
        );
        let gui_warn =
            super::ci_lane_skew_warning(95.0, 121.0).expect("26.0s skew must trigger warning");
        assert!(
            gui_warn.contains("gui-lane") && gui_warn.contains("26.0s"),
            "unexpected gui skew warning: {gui_warn}"
        );
    }

    #[test]
    fn package_name_from_package_id_handles_opaque_and_legacy_specs() {
        assert_eq!(
            super::package_name_from_package_id("path+file:///C:/repo/soda#soda-rs@1.9.0"),
            Some("soda-rs".to_owned())
        );
        assert_eq!(
            super::package_name_from_package_id("path+file:///C:/repo/soda/xtask#0.1.0"),
            Some("xtask".to_owned())
        );
        assert_eq!(
            super::package_name_from_package_id(
                "soda-windows 0.1.0 (path+file:///C:/repo/windows)"
            ),
            Some("soda-windows".to_owned())
        );
    }

    #[test]
    fn clean_cargo_command_strips_inherited_cargo_run_package_env_vars() {
        let cmd = super::clean_cargo_command();
        let removed: Vec<&std::ffi::OsStr> = cmd
            .get_envs()
            .filter_map(|(key, value)| value.is_none().then_some(key))
            .collect();
        for expected in [
            "CARGO_PKG_NAME",
            "CARGO_MANIFEST_DIR",
            "CARGO_PKG_VERSION_MAJOR",
            "CARGO_MANIFEST_LINKS",
            "OUT_DIR",
        ] {
            assert!(
                removed.contains(&std::ffi::OsStr::new(expected)),
                "clean_cargo_command must strip {expected} to keep build-script fingerprints stable"
            );
        }
    }

    #[test]
    fn windows_integration_tests_are_cfg_windows_gated() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask has a repository parent");
        for relative in [
            "windows/tests/integration.rs",
            "windows/tests/support/test_resource.rs",
        ] {
            let content = fs::read_to_string(root.join(relative))
                .unwrap_or_else(|error| panic!("read {relative}: {error}"));
            let has_gate = content
                .lines()
                .any(|line| line.trim() == "#![cfg(windows)]");
            assert!(
                has_gate,
                "{relative} must declare `#![cfg(windows)]` so Linux CI can compile workspace tests (guards run 46708998126)"
            );
        }
    }

    #[test]
    fn lint_subcommand_is_documented_in_help_and_copilot_instructions() {
        assert!(
            super::help_text().contains("lint    "),
            "xtask help must list the fast static lint subcommand"
        );
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask has a repository parent");
        let instructions = fs::read_to_string(root.join(".github").join("copilot-instructions.md"))
            .expect("read .github/copilot-instructions.md");
        assert!(
            instructions.contains("cargo xtask lint") && instructions.contains("cargo xtask ci"),
            ".github/copilot-instructions.md must require cargo xtask lint before submit and cargo xtask ci before push (guards run 46902620193)"
        );
    }
}

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

mod capture;
mod catalogs;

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
        "ci" if rest.is_empty() => ci(root),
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

fn help() {
    println!(
        "Usage: cargo xtask <command>\n\n  ci    Run all native Rust CI checks\n  check-catalogs    Validate the native schema and command contracts\n  check-test-targets    Reject direct workspace integration-test targets\n  capture-cli-reference <reference-executable> --write [--reference-arg <arg>] [--output <json>]"
    );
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

fn ci_soda_lints_commands() -> Vec<Vec<String>> {
    // Parse each workspace Rust file once across env, source, UI, and test-sleep lints.
    vec![vec![
        "check-ci",
        "src",
        "tests",
        "windows",
        "ui-contract",
        "xtask",
    ]]
    .into_iter()
    .map(|args| args.into_iter().map(str::to_owned).collect())
    .collect()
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
    if !has_soda_lib {
        return Err("expected compiled soda-rs lib test binary".to_owned());
    }
    if !has_soda_integration {
        return Err("expected compiled soda-rs integration test binary".to_owned());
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

fn ci(root: &Path) -> Result<i32> {
    let target_dir = check_test_targets(root)?;
    catalogs::check(root)?;
    // Run `cargo fmt --check` concurrently with the single-pass Clippy+test build because
    // `rustfmt` does not contend on `target/`.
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
    fmt_result.map_err(std::io::Error::other)?;
    let binaries = build_result.map_err(std::io::Error::other)?;
    let windows_dual_lane = cfg!(windows);
    verify_expected_test_binaries(&binaries, windows_dual_lane).map_err(std::io::Error::other)?;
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

    let (gui_result, non_gui_result) = std::thread::scope(|scope| {
        let gui_handle = (!lanes.gui_lane.is_empty())
            .then(|| scope.spawn(|| run_buffered_lane(&lanes.gui_lane, &shared_aux)));
        let non_gui_result = run_streaming_lane(&lanes.main_non_gui, &shared_aux);
        let gui_result = match gui_handle {
            Some(handle) => match handle.join() {
                Ok(result) => result,
                Err(_) => Err("gui test lane panicked".to_owned()),
            },
            None => Ok(BufferedLaneOutcome {
                logs: Vec::new(),
                failures: Vec::new(),
            }),
        };
        (gui_result, non_gui_result)
    });

    let gui_outcome = gui_result.map_err(std::io::Error::other)?;
    for log in gui_outcome.logs {
        eprint!("{log}");
    }
    let non_gui_failures = non_gui_result.map_err(std::io::Error::other)?;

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
            vec![vec![
                "check-ci",
                "src",
                "tests",
                "windows",
                "ui-contract",
                "xtask",
            ]]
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
            5,
            "Windows shared work-stealing queue must own auxiliary workspace targets and split soda-rs unit modules"
        );
        assert_eq!(lanes.shared_aux[0].label, "soda-rs (sd)");
        assert_eq!(lanes.shared_aux[0].args, ["--test-threads", "2"]);
        assert_eq!(lanes.shared_aux[1].label, "xtask (xtask)");
        assert_eq!(lanes.shared_aux[1].args, ["--test-threads", "2"]);
        assert_eq!(
            lanes.shared_aux[2].args,
            [
                "dpk_sidequest::",
                "--skip",
                "review_vdiff",
                "--test-threads",
                "2"
            ]
        );
        assert_eq!(
            lanes.shared_aux[3].args,
            [
                "remote_sync::",
                "--skip",
                "review_vdiff",
                "--test-threads",
                "2"
            ]
        );
        assert_eq!(
            lanes.shared_aux[4].args,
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
    fn ci_workflow_runs_single_windows_job_with_xtask_and_extensions() {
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
        // `permissions:`, and `jobs:`. Verify exactly one job exists under `jobs:`.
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
            vec!["  windows:"],
            "CI workflow must run as one single billed job, found {declared_jobs:?} (all indented headers: {job_headers:?})"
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
    fn windows_install_wrapper_targets_existing_build_install_script() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask has a repository parent");
        for script in ["build.cmd", "test.cmd", "build-install.cmd", "install.cmd"] {
            assert!(
                root.join(script).is_file(),
                "expected root Windows script {script} to exist"
            );
        }
        let install_cmd =
            fs::read_to_string(root.join("install.cmd")).expect("read root install.cmd");
        assert!(
            install_cmd.contains("build-install.cmd"),
            "install.cmd must delegate to build-install.cmd, got: {install_cmd}"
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
}

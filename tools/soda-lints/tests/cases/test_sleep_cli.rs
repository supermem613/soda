use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let sequence = NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "soda-test-sleep-{}-{unique}-{sequence}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("tests").join("fixtures")).unwrap();
        Self(root)
    }

    fn check(&self) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_soda-lints"))
            .args(["check-tests", "src", "tests"])
            .current_dir(&self.0)
            .output()
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn test_sleep_cli_follows_external_test_modules_and_selects_only_sleep_diagnostics() {
    let fixture = Fixture::new();
    fs::write(
        fixture.0.join("src/lib.rs"),
        "#[cfg(test)] #[path = \"helpers.rs\"] mod unusual_name;",
    )
    .unwrap();
    fs::write(
        fixture.0.join("src/helpers.rs"),
        "fn helper() { std::thread::sleep(1); println!(\"done\"); }",
    )
    .unwrap();
    fs::write(
        fixture.0.join("tests/integration.rs"),
        "fn helper() { std::thread::sleep(1); }",
    )
    .unwrap();
    fs::write(
        fixture.0.join("tests/fixtures/history.rs"),
        "fn helper() { std::thread::sleep(1); }",
    )
    .unwrap();
    let output = fixture.check();
    let message = "no-direct-test-sleep: wait for an operation or completion signal instead of a real-time test sleep";
    assert_eq!(
        (
            output.status.code(),
            String::from_utf8(output.stdout)
                .unwrap()
                .lines()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        ),
        (
            Some(1),
            vec![
                format!("src/helpers.rs:1:15: {message}"),
                format!("tests/integration.rs:1:15: {message}")
            ]
        ),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_sleep_cli_recognizes_test_only_impl_and_trait_bodies() {
    let fixture = Fixture::new();
    fs::write(
        fixture.0.join("src").join("lib.rs"),
        "#[cfg(test)]\nimpl Worker {\n    fn wait() {\n        std::thread::sleep(1);\n    }\n}\n#[cfg(test)]\ntrait Probe {\n    fn wait() {\n        std::thread::sleep(1);\n    }\n}",
    ).unwrap();
    let output = fixture.check();
    let message = "no-direct-test-sleep: wait for an operation or completion signal instead of a real-time test sleep";
    assert_eq!(
        (
            output.status.code(),
            String::from_utf8(output.stdout)
                .unwrap()
                .lines()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        ),
        (
            Some(1),
            vec![
                format!("src/lib.rs:4:9: {message}"),
                format!("src/lib.rs:10:9: {message}")
            ]
        ),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_sleep_cli_respects_method_parameter_scopes() {
    let fixture = Fixture::new();
    fs::write(fixture.0.join("src").join("lib.rs"), "").unwrap();
    fs::write(
        fixture.0.join("tests").join("integration.rs"),
        "use std::thread::sleep;\nimpl Worker {\n    fn run(sleep: impl Fn()) { sleep(); }\n    fn real() { sleep(1); }\n}\ntrait Probe {\n    fn run(sleep: impl Fn()) { sleep(); }\n    fn real() { sleep(1); }\n}",
    ).unwrap();
    let output = fixture.check();
    let message = "no-direct-test-sleep: wait for an operation or completion signal instead of a real-time test sleep";
    assert_eq!(
        (
            output.status.code(),
            String::from_utf8(output.stdout)
                .unwrap()
                .lines()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        ),
        (
            Some(1),
            vec![
                format!("tests/integration.rs:4:17: {message}"),
                format!("tests/integration.rs:8:17: {message}")
            ]
        ),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_sleep_cli_accepts_completion_signals_and_product_backoff() {
    let fixture = Fixture::new();
    fs::write(
        fixture.0.join("src/lib.rs"),
        "fn backoff() { std::thread::sleep(1); }",
    )
    .unwrap();
    fs::write(
        fixture.0.join("tests/integration.rs"),
        "fn waits(receiver: Receiver) { receiver.recv_timeout(budget).unwrap(); }",
    )
    .unwrap();
    let output = fixture.check();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

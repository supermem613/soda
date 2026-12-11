use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new(source: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        Self::new_at_timestamp(source, unique)
    }

    fn new_at_timestamp(source: &str, unique: u128) -> Self {
        let sequence = NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "soda-policy-{}-{unique}-{sequence}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("tests")).unwrap();
        fs::write(root.join("src").join("lib.rs"), source).unwrap();
        Self(root)
    }

    fn assert_findings(&self, expected: &[(&str, usize, usize, &str)]) {
        self.assert_findings_in(&["src", "tests"], expected);
    }

    fn assert_findings_in(&self, paths: &[&str], expected: &[(&str, usize, usize, &str)]) {
        self.assert_command_findings("check-policy", paths, expected);
    }

    fn assert_ci_findings(&self, expected: &[(&str, usize, usize, &str)]) {
        self.assert_command_findings("check-ci", &["src", "tests"], expected);
    }

    fn assert_policy_fix(&self, rule: &str) {
        let output = Command::new(env!("CARGO_BIN_EXE_soda-lints"))
            .arg("check-policy")
            .arg("src")
            .arg("tests")
            .current_dir(&self.0)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(
            stdout.contains(rule),
            "missing rule {rule} in stdout: {stdout}"
        );
        assert!(
            stdout.contains("Fix:"),
            "missing Fix: guidance in stdout: {stdout}"
        );
    }

    fn assert_command_findings(
        &self,
        command: &str,
        paths: &[&str],
        expected: &[(&str, usize, usize, &str)],
    ) {
        let output = Command::new(env!("CARGO_BIN_EXE_soda-lints"))
            .arg(command)
            .args(paths)
            .current_dir(&self.0)
            .output()
            .unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let actual: Vec<_> = stdout
            .lines()
            .map(|line| {
                let mut pieces = line.split(": ");
                let mut location = pieces.next().unwrap().rsplitn(3, ':');
                let column: usize = location.next().unwrap().parse().unwrap();
                let line: usize = location.next().unwrap().parse().unwrap();
                let path = location.next().unwrap().to_owned();
                let rule = pieces.next().unwrap().to_owned();
                (path, line, column, rule)
            })
            .collect();
        let expected: Vec<_> = expected
            .iter()
            .map(|(path, line, column, rule)| (path.to_string(), *line, *column, rule.to_string()))
            .collect();
        assert_eq!(
            (output.status.code(), actual),
            (Some(if expected.is_empty() { 0 } else { 1 }), expected),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn testing_known_double_attributes_require_real_implementations() {
    Fixture::new("#[cfg(test)]\nmod checks {\n    #[mockall::automock]\n    trait Subject {}\n    struct MockNameAlone;\n}")
        .assert_findings(&[("src/lib.rs",3,5,"no-known-test-doubles")]);
}

#[test]
fn testing_network_requires_a_loopback_fixture_boundary() {
    Fixture::new("use std::net::TcpListener;\n#[test]\nfn binds() {\n    TcpListener::bind(\"0.0.0.0:0\");\n    TcpListener::bind((\"127.0.0.1\", 0));\n}")
        .assert_findings(&[("src/lib.rs",4,5,"no-unowned-test-network")]);
}

#[test]
fn testing_recorder_polling_needs_a_completion_signal() {
    Fixture::new("use std::sync::atomic::{AtomicUsize, Ordering};\n#[test]\nfn polls() {\n    let count = AtomicUsize::new(0);\n    while count.load(Ordering::SeqCst) == 0 {\n        std::thread::sleep(1);\n    }\n}")
        .assert_findings(&[("src/lib.rs",5,5,"no-recorder-busy-poll"),("src/lib.rs",6,9,"no-direct-test-sleep")]);
}

#[test]
fn testing_retry_attributes_do_not_hide_flakes() {
    Fixture::new("#[test_retry::retry(3)]\n#[test]\nfn retries() {}").assert_findings(&[(
        "src/lib.rs",
        1,
        1,
        "no-flake-masking",
    )]);
}

#[test]
fn testing_assertion_bodies_are_not_retried_until_success() {
    Fixture::new("#[test]\nfn retries() {\n    for _ in attempts {\n        if std::panic::catch_unwind(|| assert!(ready())).is_ok() { return; }\n    }\n}")
        .assert_findings(&[("src/lib.rs",3,5,"no-flake-masking")]);
}

#[test]
fn testing_nextest_integer_retries_are_linted_without_changing_budgets() {
    let fixture = Fixture::new("fn product() {}");
    fs::write(
        fixture.0.join("tests").join("nextest.toml"),
        "[profile.default]\nretries = 0\n[profile.ci]\nretries = 2\n",
    )
    .unwrap();
    fixture.assert_findings(&[("tests/nextest.toml", 4, 1, "no-flake-masking")]);
}

#[test]
fn testing_nextest_tables_and_literal_text_are_distinguished() {
    let fixture = Fixture::new("fn product() {}");
    fs::write(fixture.0.join("tests").join("nextest.toml"), "[profile.default]\nretries = 0\ndescription = '''\nretries = 7\n'''\n[profile.ci]\nretries = { backoff = \"fixed\", count = 2, delay = \"1s\" }\n").unwrap();
    fixture.assert_findings(&[("tests/nextest.toml", 7, 1, "no-flake-masking")]);
}

#[test]
fn testing_network_mutation_does_not_keep_stale_local_ownership() {
    Fixture::new("use std::net::{TcpListener, TcpStream};\n#[test]\nfn connects() {\n    let listener = TcpListener::bind(\"127.0.0.1:0\").unwrap();\n    let mut address = listener.local_addr().unwrap();\n    TcpStream::connect(address);\n    address.set_ip(remote);\n    TcpStream::connect(address);\n}")
        .assert_findings(&[("src/lib.rs",8,5,"no-unowned-test-network")]);
}

#[test]
fn style_comprehensive_profile_preserves_ui_source_findings() {
    let fixture = Fixture::new("fn product() {}");
    let root = fixture.0.join("windows").join("src");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("lib.rs"), "// narration\nfn product() {}\n").unwrap();
    fixture.assert_findings_in(
        &["windows"],
        &[("windows/src/lib.rs", 1, 1, "no-prose-comments")],
    );
}

#[test]
fn style_unit_return_locations_start_at_the_signature_qualifier() {
    Fixture::new("pub async fn product() -> () {}").assert_findings(&[(
        "src/lib.rs",
        1,
        5,
        "no-explicit-unit-return",
    )]);
}

#[test]
fn style_rust_doc_delimiters_are_distinct_from_ordinary_comments() {
    Fixture::new("/**/\n/// Documentation.\npub struct Subject;\n/*** narration */\n//// narration\nfn product() {}")
        .assert_findings(&[("src/lib.rs",1,1,"no-prose-comments"),("src/lib.rs",4,1,"no-prose-comments"),("src/lib.rs",5,1,"no-prose-comments")]);
}

#[test]
fn testing_shadowed_addresses_and_direct_reassignments_keep_their_own_evidence() {
    Fixture::new("use std::net::{TcpListener, TcpStream};\n#[test]\nfn connects() {\n    let listener = TcpListener::bind(\"127.0.0.1:0\").unwrap();\n    let mut address = listener.local_addr().unwrap();\n    { let mut address = remote; address.set_ip(other); }\n    TcpStream::connect(address);\n    { address = remote; }\n    TcpStream::connect(address);\n    address = listener.local_addr().unwrap();\n    TcpStream::connect(address);\n}")
        .assert_findings(&[("src/lib.rs",9,5,"no-unowned-test-network")]);
}

#[test]
fn testing_invalid_nextest_configuration_reports_an_input_error() {
    let fixture = Fixture::new("fn product() {}");
    fs::write(
        fixture.0.join("tests").join("nextest.toml"),
        "[profile.default",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_soda-lints"))
        .args(["check-policy", "src", "tests"])
        .current_dir(&fixture.0)
        .output()
        .unwrap();
    let error = String::from_utf8(output.stderr).unwrap().replace('\\', "/");
    assert_eq!(
        (
            output.status.code(),
            error.starts_with("tests/nextest.toml: parse error:")
        ),
        (Some(2), true),
        "{error}"
    );
}

#[test]
fn testing_match_borrows_invalidate_the_scrutinee_address() {
    Fixture::new("use std::net::{TcpListener, TcpStream};\n#[test]\nfn connects() {\n    let listener = TcpListener::bind(\"127.0.0.1:0\").unwrap();\n    let mut address = listener.local_addr().unwrap();\n    match address { ref mut alias => alias.set_ip(remote) }\n    TcpStream::connect(address);\n}")
        .assert_findings(&[("src/lib.rs",7,5,"no-unowned-test-network")]);
}

#[test]
fn testing_conditional_borrows_invalidate_the_scrutinee_address() {
    Fixture::new("use std::net::{TcpListener, TcpStream};\n#[test]\nfn connects() {\n    let listener = TcpListener::bind(\"127.0.0.1:0\").unwrap();\n    let mut address = listener.local_addr().unwrap();\n    if let ref mut alias = address { alias.set_ip(remote); }\n    TcpStream::connect(address);\n}")
        .assert_findings(&[("src/lib.rs",7,5,"no-unowned-test-network")]);
}

#[test]
fn testing_while_borrows_invalidate_the_scrutinee_address() {
    Fixture::new("use std::net::{TcpListener, TcpStream};\n#[test]\nfn connects() {\n    let listener = TcpListener::bind(\"127.0.0.1:0\").unwrap();\n    let mut address = listener.local_addr().unwrap();\n    while let ref mut alias = address { alias.set_ip(remote); break; }\n    TcpStream::connect(address);\n}")
        .assert_findings(&[("src/lib.rs",7,5,"no-unowned-test-network")]);
}

#[test]
fn style_block_modules_inherit_test_context_and_keep_local_paths() {
    Fixture::new("#[test]\nfn checks() {\n    #[path = \"../detached.rs\"]\n    mod detached;\n    #[path = \"tests/local.rs\"]\n    mod local;\n}\nfn product() {\n    #[cfg(test)]\n    #[path = \"../other.rs\"]\n    mod other;\n}")
        .assert_findings(&[("src/lib.rs",3,5,"colocated-test-modules"),("src/lib.rs",10,5,"colocated-test-modules")]);
}

#[test]
fn testing_ref_mut_patterns_invalidate_the_borrowed_address() {
    Fixture::new("use std::net::{TcpListener, TcpStream};\n#[test]\nfn connects() {\n    let listener = TcpListener::bind(\"127.0.0.1:0\").unwrap();\n    let mut address = listener.local_addr().unwrap();\n    TcpStream::connect(address);\n    {\n        let ref mut alias = address;\n        alias.set_ip(remote);\n    }\n    TcpStream::connect(address);\n}")
        .assert_findings(&[("src/lib.rs",11,5,"no-unowned-test-network")]);
}

#[test]
fn testing_mutable_borrows_and_nested_scopes_invalidate_endpoint_proofs() {
    Fixture::new("use std::net::{TcpListener, TcpStream};\n#[test]\nfn connects() {\n    let listener = TcpListener::bind(\"127.0.0.1:0\").unwrap();\n    let mut address = listener.local_addr().unwrap();\n    TcpStream::connect(address);\n    {\n        let alias = &mut address;\n        alias.set_ip(remote);\n    }\n    TcpStream::connect(address);\n}")
        .assert_findings(&[("src/lib.rs",11,5,"no-unowned-test-network")]);
}

#[test]
fn testing_udp_connections_and_sends_check_the_destination_not_the_receiver() {
    Fixture::new("use std::net::UdpSocket;\n#[test]\nfn sends() {\n    let socket = UdpSocket::bind(\"127.0.0.1:0\").unwrap();\n    UdpSocket::connect(&socket, \"127.0.0.1:9\");\n    UdpSocket::connect(&socket, remote);\n    socket.connect(remote);\n    socket.send_to(b\"message\", remote);\n    UdpSocket::send_to(&socket, b\"message\", remote);\n    socket.send_to(b\"message\", \"127.0.0.1:9\");\n}")
        .assert_findings(&[("src/lib.rs",6,5,"no-unowned-test-network"),("src/lib.rs",7,5,"no-unowned-test-network"),("src/lib.rs",8,5,"no-unowned-test-network"),("src/lib.rs",9,5,"no-unowned-test-network")]);
}

#[test]
fn style_interpreter_lines_preserve_literal_masking() {
    Fixture::new("#!/usr/bin/env -S rust-script 'mode\nfn main() { let raw = r#\"// literal text\"#; }\n// narration")
        .assert_findings(&[("src/lib.rs",3,1,"no-prose-comments")]);
}

#[test]
fn style_legal_headers_and_unicode_literals_keep_exact_comment_locations() {
    Fixture::new("/* Permission is hereby granted, free of charge. */\nfn product() { let unicode = \"\u{e9}\"; let raw = r#\"// literal text\"#; }\n// narration")
        .assert_findings(&[("src/lib.rs",3,1,"no-prose-comments")]);
}

#[test]
fn style_block_scoped_globs_do_not_become_public_entrypoints() {
    Fixture::new("pub use crate::internal::*;\nfn product() { pub use crate::internal::*; }")
        .assert_findings(&[("src/lib.rs", 1, 1, "no-public-glob-reexports")]);
}

#[test]
fn testing_aliases_cfg_attributes_and_unrelated_names_are_distinct() {
    Fixture::new("use mockall::automock as generate;\n#[cfg_attr(test, generate)]\ntrait Subject {}\n#[cfg_attr(windows, generate)]\ntrait Product {}\nmod local { pub fn mock() {} }\n#[test]\nfn real() { local::mock(); }")
        .assert_findings(&[("src/lib.rs",2,1,"no-known-test-doubles")]);
}

#[test]
fn testing_channel_polling_is_distinct_from_blocking_signal_waits() {
    Fixture::new("use std::sync::mpsc::channel;\n#[test]\nfn waits() {\n    let (sender, receiver) = channel();\n    receiver.recv_timeout(budget);\n    loop {\n        if receiver.try_recv().is_ok() { break; }\n        std::thread::yield_now();\n    }\n}")
        .assert_findings(&[("src/lib.rs",6,5,"no-recorder-busy-poll")]);
}

#[test]
fn testing_timeout_annotations_are_distinct_from_failure_recovery_cases() {
    Fixture::new("#[ntest::timeout(5)]\n#[test]\nfn waits() {}\n#[test]\nfn recovery() { for case in cases { let result = std::panic::catch_unwind(|| operation(case)); assert!(result.is_err()); } }")
        .assert_findings(&[("src/lib.rs",1,1,"no-flake-masking")]);
}

#[test]
fn style_comments_keep_rationale_docs_and_literal_text() {
    Fixture::new("fn product() { let raw = r#\"// literal text\"#; }\n// narration\n// WHY: Preserve the external contract.\n/// Public API documentation.\nfn documented() {}")
        .assert_findings(&[("src/lib.rs",2,1,"no-prose-comments")]);
}

#[test]
fn style_unit_test_modules_stay_near_their_subject() {
    Fixture::new("#[cfg(test)]\n#[path = \"../detached.rs\"]\nmod checks;\n#[cfg(test)]\n#[path = \"tests/local.rs\"]\nmod local;")
        .assert_findings(&[("src/lib.rs",2,1,"colocated-test-modules")]);
}

#[test]
fn style_test_files_use_rust_names_instead_of_js_suffixes() {
    let fixture = Fixture::new("fn product() {}");
    fs::write(
        fixture.0.join("tests").join("Widget.spec.rs"),
        "fn helper() {}",
    )
    .unwrap();
    fs::write(
        fixture.0.join("tests").join("worker_tests.rs"),
        "fn helper() {}",
    )
    .unwrap();
    fixture.assert_findings(&[("tests/Widget.spec.rs", 1, 1, "rust-test-file-names")]);
}

#[test]
fn style_public_exports_are_explicit_without_banning_private_globs() {
    Fixture::new("pub use crate::internal::*;\npub(crate) use crate::internal::*;\nmod private { pub use crate::internal::*; }")
        .assert_findings(&[("src/lib.rs",1,1,"no-public-glob-reexports")]);
}

#[test]
fn style_implementations_omit_only_redundant_unit_return_types() {
    Fixture::new("fn complete() -> () {}\nfn value() -> usize { 1 }\ntrait Contract { fn complete() -> (); }")
        .assert_findings(&[("src/lib.rs",1,1,"no-explicit-unit-return")]);
}

#[test]
fn ci_rejects_long_cli_flag_matches_outside_closed_exceptions() {
    let source = concat!(
        "fn parse(arg: &str, args: &[&str]) {\n",
        "    match arg {\n",
        "        \"--from\" => {}\n",
        "        \"--help\" | \"--home\" => {}\n",
        "        \"-home\" | \"-from-dpk\" => {}\n",
        "        \"--\" | \"---\" | \"--__worker\" | \"-f\" | \"-g\" | \"-1\" => {}\n",
        "        _ => {}\n",
        "    }\n",
        "    if arg == \"--bad-flag\" || arg == \"-bad\" {}\n",
        "    let _ = matches!(arg, \"-s\" | \"--bad-macro\" | \"-badmacro\");\n",
        "    let _ = arg.strip_prefix(\"--home=\");\n",
        "    let _ = arg.starts_with(\"-home=\");\n",
        "    let _ = [\"--slice-flag\", \"-sliceflag\"].contains(&arg);\n",
        "    let _ = args.contains(&\"--contains-arg\");\n",
        "}\n",
        "#[cfg(test)]\n",
        "mod tests {\n",
        "    fn ok(arg: &str) {\n",
        "        if arg == \"--test-only\" || arg == \"-testonly\" {}\n",
        "    }\n",
        "}\n",
    );
    Fixture::new(source).assert_ci_findings(&[
        ("src/lib.rs", 3, 9, "no-long-cli-flags"),
        ("src/lib.rs", 4, 9, "no-long-cli-flags"),
        ("src/lib.rs", 4, 20, "no-long-cli-flags"),
        ("src/lib.rs", 5, 9, "no-long-cli-flags"),
        ("src/lib.rs", 5, 19, "no-long-cli-flags"),
        ("src/lib.rs", 9, 15, "no-long-cli-flags"),
        ("src/lib.rs", 9, 38, "no-long-cli-flags"),
        ("src/lib.rs", 10, 34, "no-long-cli-flags"),
        ("src/lib.rs", 10, 50, "no-long-cli-flags"),
        ("src/lib.rs", 11, 30, "no-long-cli-flags"),
        ("src/lib.rs", 12, 29, "no-long-cli-flags"),
        ("src/lib.rs", 13, 14, "no-long-cli-flags"),
        ("src/lib.rs", 13, 30, "no-long-cli-flags"),
        ("src/lib.rs", 14, 28, "no-long-cli-flags"),
    ]);
}

#[test]
fn testing_owned_loopback_struct_fields_allow_self_connect_and_reject_unowned_or_mutated() {
    Fixture::new(
        r#"#[cfg(test)]
mod checks {
    use std::net::{SocketAddr, TcpListener, TcpStream};
    struct OwnedServer {
        address: SocketAddr,
    }
    impl OwnedServer {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            Self { address }
        }
        fn wake(&mut self) {
            let _ = TcpStream::connect(self.address);
        }
    }
    impl Drop for OwnedServer {
        fn drop(&mut self) {
            let _ = TcpStream::connect(self.address);
        }
    }
    struct MutatedServer {
        address: SocketAddr,
    }
    impl MutatedServer {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            Self { address }
        }
        fn retarget(&mut self, remote: SocketAddr) {
            self.address = remote;
            let _ = TcpStream::connect(self.address);
        }
    }
    struct UnownedServer {
        address: SocketAddr,
    }
    impl UnownedServer {
        fn new(address: SocketAddr) -> Self {
            Self { address }
        }
        fn connect(&self) {
            let _ = TcpStream::connect(self.address);
        }
    }
}
"#,
    )
    .assert_findings(&[
        ("src/lib.rs", 33, 21, "no-unowned-test-network"),
        ("src/lib.rs", 44, 21, "no-unowned-test-network"),
    ]);
}

#[test]
fn testing_stop_flag_stress_loop_is_distinct_from_spin_wait() {
    Fixture::new(
        r#"use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
#[test]
fn stresses_and_spins() {
    let finished = Arc::new(AtomicBool::new(false));
    while !finished.load(Ordering::Acquire) {
        let _ = std::fs::read("ready.json");
        std::thread::yield_now();
    }
    let done = Arc::new(AtomicBool::new(false));
    while !done.load(Ordering::Acquire) {
        std::thread::yield_now();
    }
}
"#,
    )
    .assert_findings(&[("src/lib.rs", 11, 5, "no-recorder-busy-poll")]);
}

#[test]
fn policy_cli_enforces_max_prose_comments_ratchet() {
    let fixture = Fixture::new("// narration one\n// narration two\nfn product() {}\n");
    let pass = std::process::Command::new(env!("CARGO_BIN_EXE_soda-lints"))
        .current_dir(&fixture.0)
        .args(["check-policy", "--max-prose-comments", "2", "src"])
        .output()
        .unwrap();
    assert_eq!(
        pass.status.code(),
        Some(0),
        "ratchet at exact count must pass: stdout={} stderr={}",
        String::from_utf8_lossy(&pass.stdout),
        String::from_utf8_lossy(&pass.stderr)
    );

    let fail = std::process::Command::new(env!("CARGO_BIN_EXE_soda-lints"))
        .current_dir(&fixture.0)
        .args(["check-policy", "--max-prose-comments", "1", "src"])
        .output()
        .unwrap();
    assert_eq!(
        fail.status.code(),
        Some(1),
        "ratchet below count must fail: stdout={} stderr={}",
        String::from_utf8_lossy(&fail.stdout),
        String::from_utf8_lossy(&fail.stderr)
    );
    let stdout = String::from_utf8(fail.stdout).unwrap();
    assert!(
        stdout.contains("no-prose-comments"),
        "failing ratchet must report prose findings: {stdout}"
    );
}

#[test]
fn testing_tight_wall_clock_elapsed_budgets_are_rejected() {
    Fixture::new(
        r#"use std::time::{Duration, Instant};
#[test]
fn checks_timing() {
    let started = Instant::now();
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_millis(50));
    assert!(Duration::from_micros(900) > started.elapsed());
    assert!(elapsed.as_millis() < 100);
    assert!(elapsed < Duration::from_secs_f64(0.05));
    assert!(elapsed < Duration::from_millis(200));
    assert!(elapsed < Duration::from_secs(3));
    let simulated = started + Duration::from_millis(50);
    assert!(simulated.duration_since(started) <= Duration::from_millis(50));
}
"#,
    )
    .assert_findings(&[
        ("src/lib.rs", 6, 5, "no-tight-wall-clock-test-budget"),
        ("src/lib.rs", 7, 5, "no-tight-wall-clock-test-budget"),
        ("src/lib.rs", 8, 5, "no-tight-wall-clock-test-budget"),
        ("src/lib.rs", 9, 5, "no-tight-wall-clock-test-budget"),
    ]);
}

#[test]
fn platform_specific_crates_and_std_os_modules_require_cfg_gates() {
    Fixture::new(
        r#"use std::os::windows::fs::MetadataExt;

fn unguarded_calls() {
    let _ = soda_windows::cow::shared_bytes_for_file(10, 4096);
    let _ = windows_spawn::Command::new("tool");
    let _ = rustix::io::Errno::SRCH;
    let _ = std::os::unix::fs::PermissionsExt::mode;
}

#[cfg(windows)]
fn guarded_windows() {
    use std::os::windows::fs::MetadataExt;
    let _ = soda_windows::cow::shared_bytes_for_file(10, 4096);
    let _ = windows_spawn::Command::new("tool");
}

#[cfg(unix)]
fn guarded_unix() {
    use std::os::unix::fs::PermissionsExt;
    let _ = rustix::io::Errno::SRCH;
}

#[cfg(all(windows, test))]
fn guarded_windows_test() {
    let _ = soda_native_test_support::guard();
}
"#,
    )
    .assert_findings(&[
        ("src/lib.rs", 1, 27, "unguarded-platform-api"),
        ("src/lib.rs", 4, 13, "unguarded-platform-api"),
        ("src/lib.rs", 5, 13, "unguarded-platform-api"),
        ("src/lib.rs", 6, 13, "unguarded-platform-api"),
        ("src/lib.rs", 7, 13, "unguarded-platform-api"),
    ]);
}

#[test]
fn platform_cfg_propagates_across_external_modules_and_windows_crate_boundary() {
    let fixture = Fixture::new(
        r#"#[cfg(windows)]
mod win_only;
mod shared;
"#,
    );
    fs::write(
        fixture.0.join("src").join("win_only.rs"),
        "pub fn ok() { let _ = soda_windows::cow::shared_bytes_for_file(10, 4096); }\n",
    )
    .unwrap();
    fs::write(
        fixture.0.join("src").join("shared.rs"),
        "pub fn bad() { let _ = soda_windows::cow::shared_bytes_for_file(10, 4096); }\n",
    )
    .unwrap();
    fs::create_dir_all(fixture.0.join("windows").join("src")).unwrap();
    fs::write(
        fixture.0.join("windows").join("src").join("lib.rs"),
        r#"pub fn self_ref() { let _ = soda_windows::cow::shared_bytes_for_file(10, 4096); }
pub fn bad_sys() { let _ = windows_sys::Win32::Foundation::FALSE; }
#[cfg(windows)]
pub fn ok_sys() { let _ = windows_sys::Win32::Foundation::FALSE; }
"#,
    )
    .unwrap();
    fixture.assert_findings_in(
        &["src", "tests", "windows"],
        &[
            ("src/shared.rs", 1, 24, "unguarded-platform-api"),
            ("windows/src/lib.rs", 2, 28, "unguarded-platform-api"),
        ],
    );
}

#[test]
fn cross_platform_dead_code_flags_items_only_used_in_platform_gated_scopes() {
    // WHY: Guards against Linux CI run 47695238638 where a #[cfg(test)] helper in mod.rs was only called by a #[cfg(windows)] test in tests.rs and failed -D dead-code on Linux.
    let fixture = Fixture::new(
        r#"mod dpk;

fn unix_only_helper() -> usize {
    1
}

fn prod_win_and_all_test_helper() -> usize {
    2
}

#[cfg(any(windows, test))]
fn properly_gated_win_or_test() -> usize {
    3
}

fn paired_platform_helper() -> usize {
    4
}

fn recursive_win_helper(depth: usize) -> usize {
    if depth == 0 {
        0
    } else {
        recursive_win_helper(depth - 1)
    }
}

fn macro_called_helper() -> usize {
    5
}

#[cfg(windows)]
fn allowed_win_helper() -> usize {
    6
}

pub fn entry() -> usize {
    #[cfg(unix)]
    let a = unix_only_helper();
    #[cfg(not(unix))]
    let a = 0;

    #[cfg(windows)]
    let b = prod_win_and_all_test_helper()
        + properly_gated_win_or_test()
        + paired_platform_helper()
        + recursive_win_helper(1)
        + allowed_win_helper();
    #[cfg(not(windows))]
    let b = paired_platform_helper();

    let c = format!("{}", macro_called_helper()).len();
    a + b + c
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn exercises_shared_helpers() {
        assert_eq!(prod_win_and_all_test_helper(), 2);
        assert_eq!(properly_gated_win_or_test(), 3);
    }
}
"#,
    );
    fs::create_dir_all(fixture.0.join("src").join("dpk")).unwrap();
    fs::write(
        fixture.0.join("src").join("dpk").join("mod.rs"),
        r#"#[cfg(test)]
mod tests;

#[cfg(test)]
fn resolve_pack_path() -> usize {
    1
}
"#,
    )
    .unwrap();
    fs::write(
        fixture.0.join("src").join("dpk").join("tests.rs"),
        r#"use super::resolve_pack_path;

#[cfg(windows)]
#[test]
fn windows_only_case_check() {
    assert_eq!(resolve_pack_path(), 1);
}
"#,
    )
    .unwrap();
    fixture.assert_findings_in(
        &["src"],
        &[
            ("src/dpk/mod.rs", 5, 4, "cross-platform-dead-code"),
            ("src/dpk/tests.rs", 1, 12, "cross-platform-dead-code"),
            ("src/lib.rs", 3, 4, "cross-platform-dead-code"),
            ("src/lib.rs", 7, 4, "cross-platform-dead-code"),
            ("src/lib.rs", 20, 4, "cross-platform-dead-code"),
        ],
    );
}

#[test]
fn cross_platform_dead_code_flags_imports_and_crate_private_reexports() {
    // WHY: Guards against Linux CI run 48809311827 where `#[cfg(any(windows, test))] pub(crate) mod conflict_preview` re-exported items only called from `#[cfg(windows)]`, tripping `-D unused-imports` on Linux test builds while passing on Windows.
    let fixture = Fixture::new(
        r#"use dep::win_only_helper;
use dep::AnonymousTrait as _;
use dep::*;

pub use dep::PublicApi;

#[cfg(windows)]
pub(crate) mod conflict_draft {
    pub use dep::ConflictDraft;
}

#[cfg(any(windows, test))]
pub(crate) mod conflict_preview {
    pub use dep::{build_three_pane_preview, three_pane_columns};
}

#[cfg(windows)]
mod window;
mod peer;
mod sub;

#[cfg(windows)]
pub fn run_win() -> usize {
    win_only_helper() + PublicApi::value()
}
"#,
    );
    fs::write(
        fixture.0.join("src").join("window.rs"),
        r#"pub fn draw(_draft: crate::conflict_draft::ConflictDraft) -> usize {
    crate::conflict_preview::build_three_pane_preview()
        + crate::conflict_preview::three_pane_columns()
}
"#,
    )
    .unwrap();
    fs::write(
        fixture.0.join("src").join("sub.rs"),
        r#"pub(crate) use dep::SharedType;

#[cfg(windows)]
pub fn only_win(_v: SharedType) {}
"#,
    )
    .unwrap();
    fs::write(
        fixture.0.join("src").join("peer.rs"),
        r#"pub fn cross_platform(_v: crate::sub::SharedType) {}
"#,
    )
    .unwrap();
    fixture.assert_findings_in(
        &["src"],
        &[
            ("src/lib.rs", 1, 10, "cross-platform-dead-code"),
            ("src/lib.rs", 14, 19, "cross-platform-dead-code"),
            ("src/lib.rs", 14, 45, "cross-platform-dead-code"),
        ],
    );
}

#[test]
fn golden_policy_rejects_outer_allow_attribute() {
    Fixture::new("#[allow(dead_code)]\nfn hidden() {}").assert_policy_fix("no-lint-suppression");
}

#[test]
fn golden_policy_rejects_inner_allow_attribute() {
    Fixture::new("#![allow(dead_code)]\nfn hidden() {}").assert_policy_fix("no-lint-suppression");
}

#[test]
fn golden_policy_rejects_expect_attribute() {
    Fixture::new("#[expect(dead_code)]\nfn hidden() {}").assert_policy_fix("no-lint-suppression");
}

#[test]
fn golden_policy_rejects_ignored_test() {
    Fixture::new("#[ignore]\nfn hidden() {}").assert_policy_fix("no-ignored-tests");
}

#[test]
fn golden_policy_rejects_duplicate_streams_schema() {
    Fixture::new("const STREAMS_SCHEMA_VERSION: u32 = 4;\nconst STREAMS_SCHEMA_VERSION: u32 = 5;")
        .assert_policy_fix("single-owner-streams-schema");
}

#[test]
fn golden_policy_rejects_unauthorized_pending_write() {
    Fixture::new("fn save(value: Pending) { write_pending(value); }")
        .assert_policy_fix("single-owner-pending-write");
}

#[test]
fn fixture_same_timestamp_allocations_stay_isolated() {
    // WHY: Guards against Windows CI run 47587008481 where parallel tests received the same SystemTime tick and collided on one fixture directory.
    let first = Fixture::new_at_timestamp("fn first() {}", 42);
    let second = Fixture::new_at_timestamp("fn second() {}", 42);
    assert_ne!(first.0, second.0);
    assert_eq!(
        fs::read_to_string(first.0.join("src").join("lib.rs")).unwrap(),
        "fn first() {}"
    );
    assert_eq!(
        fs::read_to_string(second.0.join("src").join("lib.rs")).unwrap(),
        "fn second() {}"
    );
    drop(first);
    drop(second);
}

#[test]
fn colliding_test_temp_dirs_require_atomic_counter_or_uuid() {
    Fixture::new(
        r#"use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn bad_timestamp_only() {
    let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("bad-{}-{unique}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
}

#[test]
fn bad_pid_only() {
    let dir = std::env::temp_dir().join(format!("bad-pid-{}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
}

#[test]
fn bad_local_atomic_only() {
    let counter = AtomicU64::new(0);
    let id = counter.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("bad-local-{id}"));
    let _ = fs::create_dir_all(&dir);
}

#[test]
fn ok_static_atomic() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("ok-{}-{id}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
}

#[test]
fn ok_uuid_in_format() {
    let dir = std::env::temp_dir().join(format!("ok-{}", uuid::Uuid::new_v4()));
    let _ = fs::create_dir_all(&dir);
}

#[test]
fn ok_pure_path_check_without_fs_or_format() {
    let path = std::env::temp_dir().join("outside-repo");
    assert!(!path.as_os_str().is_empty());
}
"#,
    )
    .assert_findings(&[
        ("src/lib.rs", 8, 15, "no-colliding-test-temp-dir"),
        ("src/lib.rs", 14, 15, "no-colliding-test-temp-dir"),
        ("src/lib.rs", 22, 15, "no-colliding-test-temp-dir"),
    ]);
}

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
fn testing_assertion_bodies_are_not_retried_until_success() {
    Fixture::new("#[test]\nfn retries() {\n    for _ in attempts {\n        if std::panic::catch_unwind(|| assert!(ready())).is_ok() { return; }\n    }\n}")
        .assert_findings(&[("src/lib.rs",3,5,"no-flake-masking")]);
}

#[test]
fn testing_network_mutation_does_not_keep_stale_local_ownership() {
    Fixture::new("use std::net::{TcpListener, TcpStream};\n#[test]\nfn connects() {\n    let listener = TcpListener::bind(\"127.0.0.1:0\").unwrap();\n    let mut address = listener.local_addr().unwrap();\n    TcpStream::connect(address);\n    address.set_ip(remote);\n    TcpStream::connect(address);\n}")
        .assert_findings(&[("src/lib.rs",8,5,"no-unowned-test-network")]);
}

#[test]
fn testing_shadowed_addresses_and_direct_reassignments_keep_their_own_evidence() {
    Fixture::new("use std::net::{TcpListener, TcpStream};\n#[test]\nfn connects() {\n    let listener = TcpListener::bind(\"127.0.0.1:0\").unwrap();\n    let mut address = listener.local_addr().unwrap();\n    { let mut address = remote; address.set_ip(other); }\n    TcpStream::connect(address);\n    { address = remote; }\n    TcpStream::connect(address);\n    address = listener.local_addr().unwrap();\n    TcpStream::connect(address);\n}")
        .assert_findings(&[("src/lib.rs",9,5,"no-unowned-test-network")]);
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
fn testing_channel_polling_is_distinct_from_blocking_signal_waits() {
    Fixture::new("use std::sync::mpsc::channel;\n#[test]\nfn waits() {\n    let (sender, receiver) = channel();\n    receiver.recv_timeout(budget);\n    loop {\n        if receiver.try_recv().is_ok() { break; }\n        std::thread::yield_now();\n    }\n}")
        .assert_findings(&[("src/lib.rs",6,5,"no-recorder-busy-poll")]);
}

#[test]
fn ci_rejects_every_long_cli_flag_match() {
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
        ("src/lib.rs", 6, 24, "no-long-cli-flags"),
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

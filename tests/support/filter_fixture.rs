use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

// Rebuilds this crate when another checkout reuses its target directory. See .cargo/config.toml.
const _: Option<&str> = option_env!("SODA_WORKSPACE_ROOT");

const CHECKOUT_FILTER_SOURCE: &[u8] = include_bytes!("checkout_filter_fixture.rs");
const PROCESS_PROBE_SOURCE: &[u8] = include_bytes!("process_probe_fixture.rs");

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn format_git_command_path(path: &Path) -> String {
    let normalized = path.to_string_lossy().replace('\\', "/");
    // Leave clean paths unquoted so gix_command skips launching sh.exe.
    let needs_quoting = normalized
        .bytes()
        .any(|byte| byte.is_ascii_whitespace() || b"\"'$`|&;<>()*?[]!#~".contains(&byte));
    if needs_quoting {
        format!("\"{normalized}\"")
    } else {
        normalized
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("tests/support has a repository root parent")
        .to_path_buf()
}

fn compile_fixture_binary(name: &str, source_file: &str, source_bytes: &[u8]) -> PathBuf {
    // WHY: Store compiled helpers inside the repository-owned target directory so
    // tests never trust executables in a shared system temp directory.
    let root = repo_root();
    let cache_dir = root.join("target").join("soda-test-fixtures");
    fs::create_dir_all(&cache_dir).expect("create test fixture binary cache dir");
    let hash = fnv1a64(source_bytes);
    let exe_suffix = std::env::consts::EXE_SUFFIX;
    let final_path = cache_dir.join(format!("{name}-{hash:016x}{exe_suffix}"));
    if final_path.is_file() {
        return final_path;
    }

    let source_path = root.join("tests").join("support").join(source_file);
    let pid = std::process::id();
    let tid = format!("{:?}", std::thread::current().id())
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect::<String>();
    let staging_path = cache_dir.join(format!("{name}-{hash:016x}-{pid}-{tid}.tmp{exe_suffix}"));
    let output = Command::new("rustc")
        .arg("--edition=2021")
        .arg("-O")
        .arg("-C")
        .arg("debuginfo=0")
        .arg("-o")
        .arg(&staging_path)
        .arg(&source_path)
        .output()
        .unwrap_or_else(|error| panic!("spawn rustc for {source_file}: {error}"));
    assert!(
        output.status.success(),
        "failed to compile {source_file}: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    if let Err(rename_error) = fs::rename(&staging_path, &final_path) {
        let _ = fs::remove_file(&staging_path);
        assert!(
            final_path.is_file(),
            "failed to install compiled {source_file} binary: {rename_error}"
        );
    }
    final_path
}

pub fn checkout_filter_command_prefix() -> &'static str {
    static PREFIX: OnceLock<String> = OnceLock::new();
    PREFIX.get_or_init(|| {
        let binary = compile_fixture_binary(
            "checkout-filter-fixture",
            "checkout_filter_fixture.rs",
            CHECKOUT_FILTER_SOURCE,
        );
        format_git_command_path(&binary)
    })
}

pub fn process_probe_binary() -> &'static Path {
    static BINARY: OnceLock<PathBuf> = OnceLock::new();
    BINARY
        .get_or_init(|| {
            compile_fixture_binary(
                "process-probe-fixture",
                "process_probe_fixture.rs",
                PROCESS_PROBE_SOURCE,
            )
        })
        .as_path()
}

pub fn run_isolated_git(
    dir: &Path,
    empty_gitconfig: &Path,
    args: &[&str],
) -> std::io::Result<std::process::Output> {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", empty_gitconfig)
        .env("GIT_CONFIG_SYSTEM", empty_gitconfig)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
}

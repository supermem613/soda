use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

type StructureFinding = (String, usize, usize, String, String);

struct StructureFixture(PathBuf);

impl StructureFixture {
    fn new() -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("soda-structure-{}-{unique}", std::process::id()));
        fs::create_dir_all(root.join("src")).unwrap();
        Self(root)
    }

    fn write(&self, relative: &str, content: &str) -> &Self {
        let full = self.0.join(relative);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(full, content).unwrap();
        self
    }

    fn run(&self, paths: &[&str]) -> (Option<i32>, Vec<StructureFinding>, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_soda-lints"))
            .arg("check-structure")
            .args(paths)
            .current_dir(&self.0)
            .output()
            .unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        let findings = stdout
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                let mut pieces = line.splitn(3, ": ");
                let loc = pieces.next().unwrap();
                let mut location = loc.rsplitn(3, ':');
                let column: usize = location.next().unwrap().parse().unwrap();
                let line_num: usize = location.next().unwrap().parse().unwrap();
                let path = location.next().unwrap().to_owned();
                let rule = pieces.next().unwrap().to_owned();
                let message = pieces.next().unwrap().to_owned();
                (path, line_num, column, rule, message)
            })
            .collect();
        (output.status.code(), findings, stderr)
    }

    fn assert_rules(&self, expected_rules: &[&str]) {
        self.assert_rules_in(&["src"], expected_rules);
    }

    fn assert_rules_in(&self, paths: &[&str], expected_rules: &[&str]) {
        let (code, findings, stderr) = self.run(paths);
        let actual_rules: Vec<&str> = findings.iter().map(|f| f.3.as_str()).collect();
        let expected_code = if expected_rules.is_empty() { 0 } else { 1 };
        assert_eq!(
            (code, actual_rules),
            (Some(expected_code), expected_rules.to_vec()),
            "findings: {findings:#?}\nstderr: {stderr}"
        );
    }
}

impl Drop for StructureFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn module_cycle_detects_direct_sibling_cycle_with_witness() {
    let fixture = StructureFixture::new();
    fixture
        .write("src/lib.rs", "mod alpha;\nmod beta;\n")
        .write(
            "src/alpha.rs",
            "use crate::beta::Beta;\npub struct Alpha { pub b: Option<Box<Beta>> }\n",
        )
        .write(
            "src/beta.rs",
            "use crate::alpha::Alpha;\npub struct Beta { pub a: Option<Box<Alpha>> }\n",
        );

    let (code, findings, stderr) = fixture.run(&["src"]);
    assert_eq!(code, Some(1), "stderr: {stderr}");
    let cycle = findings
        .iter()
        .find(|f| f.3 == "module-cycle")
        .expect("expected module-cycle finding");
    assert!(
        cycle.4.contains("alpha -> beta -> alpha"),
        "expected shortest cycle witness in message, got: {}",
        cycle.4
    );
}

#[test]
fn module_cycle_detects_three_module_cycle() {
    let fixture = StructureFixture::new();
    fixture
        .write("src/lib.rs", "mod a;\nmod b;\nmod c;\n")
        .write("src/a.rs", "pub fn go() { crate::b::go(); }\n")
        .write("src/b.rs", "pub fn go() { crate::c::go(); }\n")
        .write("src/c.rs", "pub fn go() { crate::a::go(); }\n");

    let (code, findings, stderr) = fixture.run(&["src"]);
    assert_eq!(code, Some(1), "stderr: {stderr}");
    let cycle = findings
        .iter()
        .find(|f| f.3 == "module-cycle")
        .expect("expected module-cycle finding");
    assert!(
        cycle.4.contains("a -> b -> c -> a"),
        "expected 3-module cycle witness, got: {}",
        cycle.4
    );
}

#[test]
fn module_cycle_accepts_acyclic_dag_and_ignores_test_back_edges() {
    let fixture = StructureFixture::new();
    fixture
        .write("src/lib.rs", "mod a;\nmod b;\nmod c;\n")
        .write(
            "src/a.rs",
            "pub fn entry() { crate::b::work(); crate::c::finish(); }\n",
        )
        .write(
            "src/b.rs",
            "pub fn work() { crate::c::finish(); }\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn checks() { crate::a::entry(); }\n}\n",
        )
        .write("src/c.rs", "pub fn finish() {}\n");

    fixture.assert_rules(&[]);
}

#[test]
fn module_cycle_ignores_parent_child_references() {
    let fixture = StructureFixture::new();
    fixture
        .write("src/lib.rs", "mod parent;\n")
        .write(
            "src/parent.rs",
            "mod child;\npub fn top() { child::leaf(); }\npub fn helper() {}\n",
        )
        .write(
            "src/parent/child.rs",
            "pub fn leaf() { super::helper(); }\n",
        );

    fixture.assert_rules(&[]);
}

#[test]
fn tangle_detects_cross_module_item_cycle_and_survives_impl_move() {
    // Baseline: two mutually dependent structs in separate modules.
    let baseline = StructureFixture::new();
    baseline
        .write("src/lib.rs", "mod left;\nmod right;\n")
        .write(
            "src/left.rs",
            "pub struct Left;\nimpl Left {\n    pub fn ping() { crate::right::Right::pong(); }\n}\n",
        )
        .write(
            "src/right.rs",
            "pub struct Right;\nimpl Right {\n    pub fn pong() { crate::left::Left::ping(); }\n}\n",
        );

    let (code, findings, _) = baseline.run(&["src"]);
    assert_eq!(code, Some(1));
    assert!(
        findings.iter().any(|f| f.3 == "tangle"),
        "expected tangle in baseline: {findings:#?}"
    );

    // Cosmetic fix: move `impl Right` into `left.rs` to try to break the module edge.
    // Right's home module is still `right`, so the tangle across 2 modules must still fire.
    let cosmetic = StructureFixture::new();
    cosmetic
        .write("src/lib.rs", "mod left;\nmod right;\n")
        .write(
            "src/left.rs",
            "use crate::right::Right;\npub struct Left;\nimpl Left {\n    pub fn ping() { Right::pong(); }\n}\nimpl Right {\n    pub fn pong() { Left::ping(); }\n}\n",
        )
        .write("src/right.rs", "pub struct Right;\n");

    let (code, findings, _) = cosmetic.run(&["src"]);
    assert_eq!(code, Some(1));
    assert!(
        findings.iter().any(|f| f.3 == "tangle"),
        "moving impl block must not hide cross-module tangle: {findings:#?}"
    );

    // Structural fix: break the cycle so Left -> Right is one-way.
    let fixed = StructureFixture::new();
    fixed
        .write("src/lib.rs", "mod left;\nmod right;\n")
        .write(
            "src/left.rs",
            "pub struct Left;\nimpl Left {\n    pub fn ping() { crate::right::Right::pong(); }\n}\n",
        )
        .write(
            "src/right.rs",
            "pub struct Right;\nimpl Right {\n    pub fn pong() {}\n}\n",
        );

    fixed.assert_rules(&[]);
}

#[test]
fn tangle_allows_small_single_module_cycle_but_flags_oversized_one() {
    let small = StructureFixture::new();
    small.write(
        "src/lib.rs",
        "fn even(n: usize) -> bool { if n == 0 { true } else { odd(n - 1) } }\nfn odd(n: usize) -> bool { if n == 0 { false } else { even(n - 1) } }\n",
    );
    small.assert_rules(&[]);

    // 8 mutually dependent functions in one module exceed the 7-item single-module limit.
    let large = StructureFixture::new();
    large.write(
        "src/lib.rs",
        "fn f1() { f2(); }\nfn f2() { f3(); }\nfn f3() { f4(); }\nfn f4() { f5(); }\nfn f5() { f6(); }\nfn f6() { f7(); }\nfn f7() { f8(); }\nfn f8() { f1(); }\n",
    );
    large.assert_rules(&["tangle"]);
}

#[test]
fn field_leak_flags_outside_mutation_and_mut_getter_but_allows_reads_and_dtos() {
    let leaked = StructureFixture::new();
    leaked
        .write("src/lib.rs", "mod vault;\nmod caller;\n")
        .write(
            "src/vault.rs",
            "pub struct Vault {\n    secret: u32,\n    pub entries: Vec<u32>,\n}\nimpl Vault {\n    pub fn seal(&mut self) { self.secret += 1; }\n}\n",
        )
        .write(
            "src/caller.rs",
            "use crate::vault::Vault;\npub fn tamper(vault: &mut Vault) {\n    vault.entries.push(42);\n}\n",
        );

    let (code, findings, _) = leaked.run(&["src"]);
    assert_eq!(code, Some(1));
    assert!(
        findings
            .iter()
            .any(|f| f.3 == "field-leak" && f.4.contains("entries")),
        "expected field-leak for Vault.entries, got: {findings:#?}"
    );

    // Cosmetic fix: wrap field in a `&mut` getter returning `&mut self.entries`.
    let getter_leak = StructureFixture::new();
    getter_leak
        .write("src/lib.rs", "mod vault;\nmod caller;\n")
        .write(
            "src/vault.rs",
            "pub struct Vault {\n    secret: u32,\n    entries: Vec<u32>,\n}\nimpl Vault {\n    pub fn seal(&mut self) { self.secret += 1; }\n    pub fn entries_mut(&mut self) -> &mut Vec<u32> { &mut self.entries }\n}\n",
        )
        .write(
            "src/caller.rs",
            "use crate::vault::Vault;\npub fn tamper(vault: &mut Vault) {\n    vault.entries_mut().push(42);\n}\n",
        );

    let (code, findings, _) = getter_leak.run(&["src"]);
    assert_eq!(code, Some(1));
    assert!(
        findings
            .iter()
            .any(|f| f.3 == "field-leak" && f.4.contains("entries")),
        "expected field-leak through &mut getter, got: {findings:#?}"
    );

    // Clean: plain read of field + plain DTO without kept private fields.
    let clean = StructureFixture::new();
    clean
        .write("src/lib.rs", "mod vault;\nmod dto;\nmod caller;\n")
        .write(
            "src/vault.rs",
            "pub struct Vault {\n    secret: u32,\n    pub count: usize,\n}\nimpl Vault {\n    pub fn seal(&mut self) { self.secret += 1; }\n    pub fn add_entry(&mut self) { self.count += 1; }\n}\n",
        )
        .write(
            "src/dto.rs",
            "pub struct Config { pub name: String, pub items: Vec<String> }\n",
        )
        .write(
            "src/caller.rs",
            "use crate::vault::Vault;\nuse crate::dto::Config;\npub fn inspect(vault: &Vault, cfg: &mut Config) -> usize {\n    cfg.items.push(cfg.name.clone());\n    vault.count\n}\n",
        );
    clean.assert_rules(&[]);
}

#[test]
fn shallow_module_flags_wide_exposed_parent_module_and_accepts_deep_one() {
    let shallow = StructureFixture::new();
    shallow
        .write("src/lib.rs", "pub mod api;\n")
        .write(
            "src/api.rs",
            "pub mod sub;\npub fn a1() { let _ = 1; }\npub fn a2() { let _ = 2; }\npub fn a3() { let _ = 3; }\npub fn a4() { let _ = 4; }\n",
        )
        .write(
            "src/api/sub.rs",
            "pub fn b1() { let _ = 1; }\npub fn b2() { let _ = 2; }\npub fn b3() { let _ = 3; }\npub fn b4() { let _ = 4; }\nfn hidden_one() { let _ = 9; }\n",
        );

    let (code, findings, _) = shallow.run(&["src"]);
    assert_eq!(code, Some(1));
    assert!(
        findings.iter().any(|f| f.3 == "shallow-module"),
        "expected shallow-module finding, got: {findings:#?}"
    );

    let deep = StructureFixture::new();
    deep.write("src/lib.rs", "pub mod engine;\n")
        .write(
            "src/engine.rs",
            "mod worker;\npub fn run() { worker::step_one(); }\n",
        )
        .write(
            "src/engine/worker.rs",
            "pub(super) fn step_one() { a(); b(); c(); }\nfn a() { let _ = 1; }\nfn b() { let _ = 2; }\nfn c() { let _ = 3; }\n",
        );
    deep.assert_rules(&[]);
}

#[test]
fn wide_directory_flags_above_limit_and_accepts_at_limit() {
    let at_limit = StructureFixture::new();
    let mut lib = String::new();
    for i in 1..=14 {
        lib.push_str(&format!("mod m{i};\n"));
        at_limit.write(&format!("src/m{i}.rs"), "pub fn f() {}\n");
    }
    // 14 module files + lib.rs = 15 entries (at limit).
    at_limit.write("src/lib.rs", &lib);
    at_limit.assert_rules(&[]);

    // Add 15th module file -> 16 entries (over limit).
    lib.push_str("mod m15;\n");
    at_limit
        .write("src/m15.rs", "pub fn f() {}\n")
        .write("src/lib.rs", &lib);
    at_limit.assert_rules(&["wide-directory"]);
}

#[test]
fn long_file_flags_above_limit_and_accepts_at_limit() {
    let fixture = StructureFixture::new();
    let at_limit = "fn ok() {}\n".to_owned() + &"\n".repeat(1999);
    fixture.write("src/lib.rs", &at_limit);
    fixture.assert_rules(&[]);

    let over_limit = "fn ok() {}\n".to_owned() + &"\n".repeat(2000);
    fixture.write("src/lib.rs", &over_limit);
    fixture.assert_rules(&["long-file"]);
}

#[test]
fn check_structure_fails_closed_on_invalid_rust_syntax() {
    let fixture = StructureFixture::new();
    fixture.write("src/lib.rs", "fn broken(");
    let (code, _findings, stderr) = fixture.run(&["src"]);
    assert_eq!(code, Some(2), "expected exit code 2, stderr: {stderr}");
    assert!(stderr.contains("parse error:"), "stderr: {stderr}");
}

#[test]
fn field_leak_ignores_read_only_queries_on_immutable_struct_reference() {
    let fixture = StructureFixture::new();
    fixture.write(
        "src/lib.rs",
        concat!(
            "pub struct Config {\n",
            "    pub name: Option<String>,\n",
            "    secret: u32,\n",
            "}\n",
            "impl Config {\n",
            "    pub fn secret(&self) -> u32 { self.secret }\n",
            "}\n",
            "pub fn inspect(cfg: &Config) -> bool {\n",
            "    cfg.name.as_deref().is_some_and(|s| !s.is_empty())\n",
            "}\n",
        ),
    );
    fixture.assert_rules(&[]);
}

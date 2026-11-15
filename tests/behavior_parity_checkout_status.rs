#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{
    pinned_oracle_evidence, verify_frozen_oracle, CommandRecord, ControlCommand, ControlRuntime,
    DisposableFixture, VerifiedOracle,
};
use git2::{Repository, Signature, Time};
use serde_json::{json, Value};
use soda_rs::git_engine::GitRepository;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn encoded_worktree(encoding: &str, text: &str) -> Vec<u8> {
    if encoding == "eol" {
        return text.replace('\n', "\r\n").into_bytes();
    }
    let mut bytes = if encoding == "UTF-16" {
        vec![0xfe, 0xff]
    } else {
        Vec::new()
    };
    for unit in text.encode_utf16() {
        let pair = if encoding == "UTF-16LE" {
            unit.to_le_bytes()
        } else {
            unit.to_be_bytes()
        };
        bytes.extend_from_slice(&pair);
    }
    bytes
}

fn index_entries(repository: &Repository) -> Vec<(Vec<u8>, git2::Oid, u32, u16, u16)> {
    let mut index = repository.index().expect("owned index");
    index.read(true).expect("reload index");
    index
        .iter()
        .map(|entry| {
            (
                entry.path,
                entry.id,
                entry.mode,
                entry.flags,
                entry.flags_extended,
            )
        })
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(value: &str) -> Vec<u8> {
    assert_eq!(value.len() % 2, 0, "frozen form is even-length hex");
    let (pairs, _) = value.as_bytes().as_chunks::<2>();
    pairs
        .iter()
        .map(|pair| {
            let digit = |byte: u8| match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                b'A'..=b'F' => byte - b'A' + 10,
                _ => panic!("frozen form contains non-hex"),
            };
            digit(pair[0]) * 16 + digit(pair[1])
        })
        .collect()
}

fn helper() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("support")
        .join("checkout_filter_fixture.mjs")
}

fn frozen_forms(
    fixture: &DisposableFixture,
    oracle: &VerifiedOracle,
    blob: git2::Oid,
    worktree: &[u8],
) -> (CommandRecord, Value) {
    let args = vec![
        helper().to_string_lossy().into_owned(),
        "reference".to_owned(),
        oracle
            .entrypoint
            .parent()
            .expect("oracle bundle")
            .join("chunk-EV4QPXXP.js")
            .to_string_lossy()
            .into_owned(),
        fixture.cwd.to_string_lossy().into_owned(),
        "tracked.txt".to_owned(),
        blob.to_string(),
        hex(worktree),
    ];
    let mut environment_overrides = BTreeMap::new();
    for variable in ["HOME", "USERPROFILE", "LOCALAPPDATA"] {
        environment_overrides.insert(
            variable.to_owned(),
            fixture.home.to_string_lossy().into_owned(),
        );
    }
    for variable in ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM"] {
        environment_overrides.insert(
            variable.to_owned(),
            fixture
                .home
                .join("empty.gitconfig")
                .to_string_lossy()
                .into_owned(),
        );
    }
    environment_overrides.insert("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned());
    environment_overrides.insert("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned());
    let mut command = Command::new("node");
    command
        .args(&args)
        .current_dir(&fixture.cwd)
        .envs(&environment_overrides);
    for variable in ["NODE_OPTIONS", "NODE_PATH"] {
        command.env_remove(variable);
        environment_overrides.insert(variable.to_owned(), "<removed>".to_owned());
    }
    let output = command.output().expect("owned frozen form invocation");
    let record = CommandRecord {
        runtime: "oracle",
        command: "owned worktreeForm/blobForm API",
        executable: "node".to_owned(),
        args,
        cwd: fixture.cwd.to_string_lossy().into_owned(),
        environment_overrides,
        exit_code: output.status.code(),
        success: output.status.success(),
        stdout: String::from_utf8(output.stdout).expect("complete frozen form output"),
        stderr: String::from_utf8(output.stderr).expect("complete frozen form errors"),
    };
    let forms = serde_json::from_str(&record.stdout).expect("frozen form JSON");
    (record, forms)
}

fn seed_case_repository(
    fixture: &DisposableFixture,
    canonical: &[u8],
    attributes: &str,
) -> (Repository, git2::Oid) {
    let repository = Repository::open(&fixture.cwd).expect("owned repository");
    {
        let mut config = repository.config().expect("owned config");
        config
            .set_bool("core.autocrlf", false)
            .expect("explicit fixture EOL config");
    }
    let parent = repository
        .head()
        .expect("HEAD")
        .peel_to_commit()
        .expect("parent");
    let parent_tree = parent.tree().expect("parent tree");
    let mut builder = repository.treebuilder(Some(&parent_tree)).expect("builder");
    let blob = repository.blob(canonical).expect("canonical blob");
    let attribute_blob = repository
        .blob(attributes.as_bytes())
        .expect("attribute blob");
    builder
        .insert("tracked.txt", blob, 0o100644)
        .expect("canonical tracked entry");
    builder
        .insert(".gitattributes", attribute_blob, 0o100644)
        .expect("attribute entry");
    let tree = repository
        .find_tree(builder.write().expect("tree ID"))
        .expect("tree");
    let signature = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &Time::new(1_700_000_002, 0),
    )
    .expect("fixture signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "owned encoding status",
            &tree,
            &[&parent],
        )
        .expect("canonical commit");
    let mut index = repository.index().expect("index");
    index.read_tree(&tree).expect("canonical index");
    index.write().expect("persist canonical index");
    drop(index);
    drop(tree);
    drop(builder);
    drop(parent_tree);
    drop(parent);
    (repository, blob)
}

struct StatusCase {
    name: &'static str,
    encoding: &'static str,
    attributes: &'static str,
    canonical: Vec<u8>,
    seed_worktree: Vec<u8>,
}

fn status_cases() -> Vec<StatusCase> {
    let canonical = b"hello \xc3\xa9\n".to_vec();
    let empty = Vec::new();
    let astral = "hello é 🌍\n".as_bytes().to_vec();
    vec![
        StatusCase {
            name: "eol",
            encoding: "eol",
            attributes: "tracked.txt text eol=crlf\n",
            canonical: canonical.clone(),
            seed_worktree: encoded_worktree("eol", "hello \u{e9}\n"),
        },
        StatusCase {
            name: "utf16le",
            encoding: "UTF-16LE",
            attributes: "tracked.txt text eol=lf working-tree-encoding=UTF-16LE\n",
            canonical: canonical.clone(),
            seed_worktree: encoded_worktree("UTF-16LE", "hello \u{e9}\n"),
        },
        StatusCase {
            name: "utf16be",
            encoding: "UTF-16BE",
            attributes: "tracked.txt text eol=lf working-tree-encoding=UTF-16BE\n",
            canonical: canonical.clone(),
            seed_worktree: encoded_worktree("UTF-16BE", "hello \u{e9}\n"),
        },
        StatusCase {
            name: "utf16bom",
            encoding: "UTF-16",
            attributes: "tracked.txt text eol=lf working-tree-encoding=UTF-16\n",
            canonical: canonical.clone(),
            seed_worktree: encoded_worktree("UTF-16", "hello \u{e9}\n"),
        },
        StatusCase {
            name: "empty-utf16le",
            encoding: "UTF-16LE",
            attributes: "tracked.txt text eol=lf working-tree-encoding=UTF-16LE\n",
            canonical: empty.clone(),
            seed_worktree: Vec::new(),
        },
        StatusCase {
            name: "empty-utf16be",
            encoding: "UTF-16BE",
            attributes: "tracked.txt text eol=lf working-tree-encoding=UTF-16BE\n",
            canonical: empty.clone(),
            seed_worktree: Vec::new(),
        },
        StatusCase {
            name: "empty-utf16bom",
            encoding: "UTF-16",
            attributes: "tracked.txt text eol=lf working-tree-encoding=UTF-16\n",
            canonical: empty,
            seed_worktree: encoded_worktree("UTF-16", ""),
        },
        StatusCase {
            name: "utf16le-crlf-astral",
            encoding: "UTF-16LE",
            attributes: "tracked.txt text eol=crlf working-tree-encoding=UTF-16LE\n",
            canonical: astral,
            seed_worktree: encoded_worktree("UTF-16LE", "hello é 🌍\r\n"),
        },
    ]
}

fn api_result(result: Result<Vec<u8>, String>) -> Value {
    match result {
        Ok(bytes) => json!({"ok": true, "hex": hex(&bytes)}),
        Err(error) => json!({"ok": false, "error": error}),
    }
}

fn status_case(runtime: ControlRuntime, case: &StatusCase, oracle: &VerifiedOracle) -> Value {
    let mut fixture = DisposableFixture::new(true);
    let attributes = case.attributes;
    let (repository, blob) = seed_case_repository(&fixture, &case.canonical, attributes);
    fs::write(fixture.cwd.join(".gitattributes"), attributes).expect("attributes");
    fs::write(fixture.cwd.join("tracked.txt"), &case.seed_worktree).expect("initial worktree form");
    let (_, seed_forms) = frozen_forms(&fixture, oracle, blob, &case.seed_worktree);
    let seed_qualified = seed_forms["smudge"]["ok"] == true;
    let worktree = if seed_qualified {
        unhex(
            seed_forms["smudge"]["hex"]
                .as_str()
                .expect("frozen smudge hex"),
        )
    } else {
        Vec::new()
    };
    let (reference_command, reference_forms) = frozen_forms(&fixture, oracle, blob, &worktree);
    let forms_qualified = reference_command.success
        && seed_qualified
        && reference_forms["clean"]["ok"] == true
        && reference_forms["clean"]["hex"] == hex(&case.canonical)
        && reference_forms["smudge"]["ok"] == true
        && reference_forms["smudge"]["hex"] == hex(&worktree);
    fs::write(fixture.cwd.join("tracked.txt"), &worktree).expect("frozen worktree form");
    let init = fixture.run(runtime, ControlCommand::Init, oracle);
    let before = fixture.snapshot_origin();
    let entries_before = index_entries(&repository);
    let config_before = fs::read(repository.path().join("config")).expect("config snapshot");
    let args = vec!["status".to_owned(), "-s".to_owned()];
    let command = fixture.run_public_at(runtime, "status -s", &args, &fixture.cwd, oracle);
    let envelope: Value =
        serde_json::from_str(&command.stdout).expect("complete status JSON envelope");
    let native_forms = if matches!(runtime, ControlRuntime::Native) {
        let discovered = GitRepository::discover(&fixture.cwd).expect("native repository");
        let clean = discovered
            .clean_worktree_form("tracked.txt", &worktree)
            .map_err(|error| error.to_string());
        let blob_form = discovered
            .read_blob_worktree_form(blob, "tracked.txt")
            .map_err(|error| error.to_string());
        let head_form = discovered
            .read_head_worktree_form("tracked.txt")
            .map_err(|error| error.to_string())
            .and_then(|value| value.ok_or_else(|| "HEAD blob is missing".to_owned()));
        json!({
            "clean": api_result(clean),
            "readBlob": api_result(blob_form),
            "readHead": api_result(head_form),
        })
    } else {
        Value::Null
    };
    let after = fixture.snapshot_origin();
    // Git status can refresh the stat cache without changing staged content.
    let protected = init.success
        && after.head == before.head
        && after.refs == before.refs
        && index_entries(&repository) == entries_before
        && after.worktree["tracked.txt"] == before.worktree["tracked.txt"]
        && after.worktree[".gitattributes"] == before.worktree[".gitattributes"]
        && after.profile == before.profile
        && after.registry == before.registry
        && fs::read(repository.path().join("config")).expect("retained config") == config_before;
    let clean = envelope["data"]["summary"]["clean"].as_bool();
    let qualified = command.success
        && command.exit_code == Some(0)
        && envelope["ok"] == true
        && envelope["command"] == "status"
        && envelope["schemaVersion"] == 2
        && clean.is_some();
    let result = json!({
        "case": case.name,
        "encoding": case.encoding,
        "runtime": command.runtime,
        "qualified": qualified,
        "clean": clean,
        "command": command,
        "envelope": envelope,
        "referenceCommand": reference_command,
        "referenceForms": reference_forms,
        "nativeForms": native_forms,
        "formsQualified": forms_qualified,
        "protected": protected,
        "indexStatCacheRefreshed": after.index != before.index,
        "canonicalBlob": blob.to_string(),
        "worktreeBytes": worktree,
    });
    drop(repository);
    let cleanup = fixture.cleanup();
    println!(
        "CHECKOUT_STATUS_EVIDENCE={}",
        json!({"result": result, "cleanup": cleanup})
    );
    assert!(cleanup.is_ok(), "G7_STATUS_SETUP: explicit fixture cleanup");
    result
}

fn malformed_case(name: &str, encoding: &str, malformed: &[u8], oracle: &VerifiedOracle) -> Value {
    let mut fixture = DisposableFixture::new(true);
    let canonical = b"valid text\n";
    let attributes = format!("tracked.txt text eol=lf working-tree-encoding={encoding}\n");
    let (repository, blob) = seed_case_repository(&fixture, canonical, &attributes);
    let valid_seed = encoded_worktree(encoding, "valid text\n");
    fs::write(fixture.cwd.join(".gitattributes"), &attributes).expect("attributes");
    fs::write(fixture.cwd.join("tracked.txt"), &valid_seed).expect("initial worktree");
    let (_, seed_forms) = frozen_forms(&fixture, oracle, blob, &valid_seed);
    let valid_worktree = unhex(
        seed_forms["smudge"]["hex"]
            .as_str()
            .expect("frozen valid smudge"),
    );
    fs::write(fixture.cwd.join("tracked.txt"), &valid_worktree).expect("frozen worktree");
    let (reference_command, reference_forms) = frozen_forms(&fixture, oracle, blob, malformed);
    let oracle_rejected = reference_command.success
        && reference_forms["clean"]["ok"] == false
        && reference_forms["clean"]["error"]
            .as_str()
            .is_some_and(|error| !error.is_empty());

    let entries_before = index_entries(&repository);
    let config_before = fs::read(repository.path().join("config")).expect("config snapshot");
    let before = fixture.snapshot_origin();
    let discovered = GitRepository::discover(&fixture.cwd).expect("native repository");
    let native_error = discovered
        .clean_worktree_form("tracked.txt", malformed)
        .expect_err("malformed worktree input must be rejected")
        .to_string();
    let after = fixture.snapshot_origin();
    let protected = before.head == after.head
        && before.refs == after.refs
        && index_entries(&repository) == entries_before
        && before.worktree == after.worktree
        && before.profile == after.profile
        && before.registry == after.registry
        && fs::read(repository.path().join("config")).expect("retained config") == config_before;
    let explicit_diagnostic = native_error.contains("malformed working-tree-encoding")
        && !native_error.contains("unsupported checkout attribute");

    drop(discovered);
    drop(repository);
    let cleanup = fixture.cleanup();
    let result = json!({
        "case": name,
        "encoding": encoding,
        "malformedBytes": hex(malformed),
        "referenceCommand": reference_command,
        "referenceForms": reference_forms,
        "oracleRejected": oracle_rejected,
        "nativeError": native_error,
        "explicitDiagnostic": explicit_diagnostic,
        "protected": protected,
        "cleanup": cleanup,
    });
    println!("CHECKOUT_STATUS_MALFORMED_EVIDENCE={result}");
    assert!(
        cleanup.is_ok(),
        "G7_STATUS_SETUP: malformed fixture cleanup"
    );
    result
}

fn encoded_real_edit_control(oracle: &VerifiedOracle) -> Value {
    let mut fixture = DisposableFixture::new(true);
    let canonical = b"original text\n";
    let attributes = "tracked.txt text eol=lf working-tree-encoding=UTF-16LE\n";
    let (repository, original_blob) = seed_case_repository(&fixture, canonical, attributes);
    let initial_seed = encoded_worktree("UTF-16LE", "original text\n");
    fs::write(fixture.cwd.join(".gitattributes"), attributes).expect("attributes");
    fs::write(fixture.cwd.join("tracked.txt"), &initial_seed).expect("initial worktree");
    let (_, initial_forms) = frozen_forms(&fixture, oracle, original_blob, &initial_seed);
    let initial_worktree = unhex(
        initial_forms["smudge"]["hex"]
            .as_str()
            .expect("frozen initial smudge"),
    );
    fs::write(fixture.cwd.join("tracked.txt"), &initial_worktree).expect("frozen worktree");
    let init = fixture.run(ControlRuntime::Native, ControlCommand::Init, oracle);

    let edited_blob = repository
        .blob(b"edited text\n")
        .expect("edited canonical blob");
    let (_, edited_forms) = frozen_forms(&fixture, oracle, edited_blob, &initial_worktree);
    let edited_worktree = unhex(
        edited_forms["smudge"]["hex"]
            .as_str()
            .expect("frozen edited smudge"),
    );
    fs::write(fixture.cwd.join("tracked.txt"), &edited_worktree).expect("real encoded edit");
    let entries_before = index_entries(&repository);
    let config_before = fs::read(repository.path().join("config")).expect("config snapshot");
    let before = fixture.snapshot_origin();
    let args = vec!["status".to_owned(), "-s".to_owned()];
    let command = fixture.run_public_at(
        ControlRuntime::Native,
        "status -s",
        &args,
        &fixture.cwd,
        oracle,
    );
    let envelope: Value =
        serde_json::from_str(&command.stdout).expect("complete status JSON envelope");
    let clean = envelope["data"]["summary"]["clean"].as_bool();
    let after = fixture.snapshot_origin();
    let protected = init.success
        && after.head == before.head
        && after.refs == before.refs
        && index_entries(&repository) == entries_before
        && after.worktree["tracked.txt"] == before.worktree["tracked.txt"]
        && after.worktree[".gitattributes"] == before.worktree[".gitattributes"]
        && fs::read(repository.path().join("config")).expect("retained config") == config_before;
    let result = json!({
        "case": "encoded-real-content-edit",
        "clean": clean,
        "qualified": command.success
            && command.exit_code == Some(0)
            && envelope["ok"] == true
            && envelope["command"] == "status"
            && envelope["schemaVersion"] == 2,
        "command": command,
        "protected": protected,
        "canonicalBlob": original_blob.to_string(),
        "editedBlob": edited_blob.to_string(),
        "worktreeBytes": edited_worktree,
    });
    drop(repository);
    let cleanup = fixture.cleanup();
    println!(
        "CHECKOUT_STATUS_EDIT_EVIDENCE={}",
        json!({"result": result, "cleanup": cleanup})
    );
    assert!(cleanup.is_ok(), "G7_STATUS_SETUP: edit fixture cleanup");
    result
}

#[test]
fn encoded_checkout_is_clean_through_public_status() {
    let oracle = verify_frozen_oracle().expect("status oracle before");
    let before = pinned_oracle_evidence(&oracle);
    let cases = status_cases();
    let reference: Vec<_> = cases
        .iter()
        .map(|case| status_case(ControlRuntime::Oracle, case, &oracle))
        .collect();
    let candidate: Vec<_> = cases
        .iter()
        .map(|case| status_case(ControlRuntime::Native, case, &oracle))
        .collect();
    let malformed = [
        ("odd-utf16le", "UTF-16LE", vec![0x61]),
        (
            "unpaired-high-surrogate-utf16le",
            "UTF-16LE",
            vec![0x00, 0xd8],
        ),
        (
            "bom-explicit-utf16le",
            "UTF-16LE",
            vec![0xff, 0xfe, 0x61, 0x00],
        ),
        ("missing-bom-utf16", "UTF-16", vec![0x61, 0x00]),
    ];
    let malformed_rows: Vec<_> = malformed
        .iter()
        .map(|(name, encoding, bytes)| malformed_case(name, encoding, bytes, &oracle))
        .collect();
    let edit_control = encoded_real_edit_control(&oracle);

    let mut setup_errors = Vec::new();
    for row in &reference {
        if row["qualified"] != true
            || row["clean"] != true
            || row["formsQualified"] != true
            || row["protected"] != true
        {
            setup_errors.push(row.clone());
        }
    }
    if edit_control["qualified"] != true || edit_control["protected"] != true {
        setup_errors.push(edit_control.clone());
    }
    for row in &candidate {
        if row["qualified"] != true || row["formsQualified"] != true || row["protected"] != true {
            setup_errors.push(row.clone());
        }
    }
    for row in &malformed_rows {
        if row["oracleRejected"] != true || row["protected"] != true {
            setup_errors.push(row.clone());
        }
    }
    assert_eq!(
        pinned_oracle_evidence(&verify_frozen_oracle().expect("status oracle after")),
        before
    );
    let status_mismatches: Vec<_> = candidate
        .iter()
        .filter(|row| row["clean"] != true)
        .collect();
    let api_mismatches: Vec<_> = candidate
        .iter()
        .filter(|row| {
            row["nativeForms"]["clean"] != row["referenceForms"]["clean"]
                || row["nativeForms"]["readBlob"] != row["referenceForms"]["smudge"]
                || row["nativeForms"]["readHead"] != row["referenceForms"]["smudge"]
        })
        .collect();
    let malformed_mismatches: Vec<_> = malformed_rows
        .iter()
        .filter(|row| row["explicitDiagnostic"] != true)
        .collect();
    let edited_clean = edit_control["clean"].as_bool();
    println!(
        "G7_PUBLIC_STATUS_EVIDENCE={}",
        json!({
            "frozenRows": reference.len(),
            "nativeRows": candidate.len(),
            "validCasesPerRuntime": cases.len(),
            "ownedValidFixtures": reference.len() + candidate.len(),
            "malformedCases": malformed_rows.len(),
            "editControl": edit_control,
            "statusMismatches": status_mismatches,
            "apiMismatches": api_mismatches,
            "malformedMismatches": malformed_mismatches,
            "setupErrors": setup_errors,
        })
    );
    assert!(
        setup_errors.is_empty(),
        "G7_STATUS_SETUP: frozen API/status qualification or preservation failed: {setup_errors:?}"
    );
    assert!(
        status_mismatches.is_empty()
            && api_mismatches.is_empty()
            && malformed_mismatches.is_empty()
            && edited_clean == Some(false),
        "G7_PUBLIC_STATUS: encoded status/API forms differ from frozen output: statuses={status_mismatches:?}, apis={api_mismatches:?}, malformed={malformed_mismatches:?}, editedClean={edited_clean:?}"
    );
}

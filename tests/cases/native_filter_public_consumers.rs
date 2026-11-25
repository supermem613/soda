use crate::disposable_fixture::{CommandRecord, DisposableFixture};
use git2::{ObjectType, Oid, Repository, Signature, Time};
use serde_json::{json, Value};
use soda_rs::git_engine::GitRepository;
use std::error::Error;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

const OLD: &[u8] = b"old \xc3\xa9\n";
const NEW: &[u8] = b"new \xc3\xa9\n";
const OLD_FILTER_WORK: &[u8] = b"WORK:old \xc3\xa9\n";
const NEW_FILTER_WORK: &[u8] = b"WORK:new \xc3\xa9\n";
const OLD_UTF16LE_CRLF_WORK: &[u8] = b"o\0l\0d\0 \0\xe9\0\r\0\n\0";
const NEW_UTF16LE_CRLF_WORK: &[u8] = b"n\0e\0w\0 \0\xe9\0\r\0\n\0";

fn quoted(path: &Path) -> String {
    format!("\"{}\"", path.to_string_lossy().replace('\\', "/"))
}

fn filter_command() -> Result<(String, std::path::PathBuf), Box<dyn Error>> {
    static NODE_EXEC: OnceLock<String> = OnceLock::new();
    let helper = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("support")
        .join("checkout_filter_fixture.mjs");
    if let Some(node) = NODE_EXEC.get() {
        return Ok((node.clone(), helper));
    }
    let node_output = Command::new("node")
        .args(["-p", "process.execPath"])
        .output()?;
    if !node_output.status.success() {
        return Err("cannot resolve filter Node executable".into());
    }
    let node = String::from_utf8(node_output.stdout)?.trim().to_owned();
    let cached = NODE_EXEC.get_or_init(|| node);
    Ok((cached.clone(), helper))
}

fn run_native(fixture: &DisposableFixture, label: &'static str, args: &[&str]) -> CommandRecord {
    let owned = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    fixture.run_native_at(label, &owned, &fixture.cwd)
}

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

fn index_entries(repository: &Repository) -> Vec<(Vec<u8>, Oid, u32, u16, u16)> {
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

fn snapshot(fixture: &DisposableFixture, readonly: bool) -> Result<Value, Box<dyn Error>> {
    let repository = Repository::open(&fixture.cwd)?;
    let origin = fixture.snapshot_origin();
    let mut index = repository.index()?;
    index.read(true)?;
    let mut users = origin.worktree;
    users.retain(|path, _| !path.starts_with(".sd/journal/") && path != ".sd/meta.json");
    let mut metadata: Value =
        serde_json::from_slice(&fs::read(fixture.cwd.join(".sd").join("meta.json"))?)?;
    let last_used = metadata
        .as_object_mut()
        .ok_or("repository metadata must be an object")?
        .remove("lastUsed")
        .ok_or("repository metadata must record lastUsed")?;
    if !last_used.as_str().is_some_and(|value| !value.is_empty()) {
        return Err("lastUsed must be a nonempty timestamp".into());
    }
    if !readonly {
        users.retain(|path, _| !path.starts_with(".sd/") && path != "tracked.txt");
    }
    Ok(json!({
        "head": origin.head, "refs": origin.refs,
        "index": index.iter().map(|entry| json!({
            "path": entry.path, "mode": entry.mode, "oid": entry.id.to_string(),
            "stage": (entry.flags >> 12) & 3,
        })).collect::<Vec<_>>(),
        "users": users, "metadata": if readonly { metadata } else { Value::Null },
        "profile": origin.profile, "registry": origin.registry,
        "config": fs::read(repository.path().join("config"))?,
    }))
}

fn seed_canonical(
    fixture: &DisposableFixture,
    canonical: &[u8],
    attributes: &[u8],
) -> (Repository, Oid) {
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
    let attribute_blob = repository.blob(attributes).expect("attribute blob");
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

#[test]
fn encoded_checkout_status_clean_edited_and_malformed() -> Result<(), Box<dyn Error>> {
    let canonical = b"hello \xc3\xa9\n".to_vec();
    let astral = "hello é 🌍\n".as_bytes().to_vec();
    let cases = [
        (
            "eol",
            "tracked.txt text eol=crlf\n",
            canonical.clone(),
            encoded_worktree("eol", "hello \u{e9}\n"),
        ),
        (
            "utf16le",
            "tracked.txt text eol=lf working-tree-encoding=UTF-16LE\n",
            canonical.clone(),
            encoded_worktree("UTF-16LE", "hello \u{e9}\n"),
        ),
        (
            "utf16be",
            "tracked.txt text eol=lf working-tree-encoding=UTF-16BE\n",
            canonical.clone(),
            encoded_worktree("UTF-16BE", "hello \u{e9}\n"),
        ),
        (
            "utf16bom",
            "tracked.txt text eol=lf working-tree-encoding=UTF-16\n",
            canonical.clone(),
            encoded_worktree("UTF-16", "hello \u{e9}\n"),
        ),
        (
            "empty-utf16le",
            "tracked.txt text eol=lf working-tree-encoding=UTF-16LE\n",
            Vec::new(),
            Vec::new(),
        ),
        (
            "empty-utf16be",
            "tracked.txt text eol=lf working-tree-encoding=UTF-16BE\n",
            Vec::new(),
            Vec::new(),
        ),
        (
            "empty-utf16bom",
            "tracked.txt text eol=lf working-tree-encoding=UTF-16\n",
            Vec::new(),
            encoded_worktree("UTF-16", ""),
        ),
        (
            "utf16le-crlf-astral",
            "tracked.txt text eol=crlf working-tree-encoding=UTF-16LE\n",
            astral,
            encoded_worktree("UTF-16LE", "hello é 🌍\r\n"),
        ),
    ];

    for (name, attributes, canonical_bytes, worktree_bytes) in cases {
        let mut fixture = DisposableFixture::new(true);
        let (repository, blob) = seed_canonical(&fixture, &canonical_bytes, attributes.as_bytes());
        fs::write(fixture.cwd.join(".gitattributes"), attributes)?;
        fs::write(fixture.cwd.join("tracked.txt"), &worktree_bytes)?;
        assert!(run_native(&fixture, "status init", &["init"]).success);
        let discovered = GitRepository::discover(&fixture.cwd)?;
        let expected_read_form = if canonical_bytes.is_empty() {
            Vec::new()
        } else {
            worktree_bytes.clone()
        };
        assert_eq!(
            discovered.clean_worktree_form("tracked.txt", &worktree_bytes)?,
            canonical_bytes,
            "{name}: clean_worktree_form"
        );
        assert_eq!(
            discovered.read_blob_worktree_form(blob, "tracked.txt")?,
            expected_read_form,
            "{name}: read_blob_worktree_form"
        );
        assert_eq!(
            discovered.read_head_worktree_form("tracked.txt")?,
            Some(expected_read_form),
            "{name}: read_head_worktree_form"
        );
        drop(discovered);

        let entries_before = index_entries(&repository);
        let config_before = fs::read(repository.path().join("config"))?;
        let before = fixture.snapshot_origin();
        let command = run_native(&fixture, "status -s", &["status", "-s"]);
        assert!(command.success, "{name}: status failed: {command:?}");
        let envelope: Value = serde_json::from_str(&command.stdout)?;
        assert_eq!(envelope["ok"], true, "{name}");
        assert_eq!(envelope["command"], "status", "{name}");
        assert_eq!(
            envelope["data"]["summary"]["clean"], true,
            "{name}: should be clean"
        );
        let after = fixture.snapshot_origin();
        assert_eq!(after.head, before.head, "{name}");
        assert_eq!(after.refs, before.refs, "{name}");
        assert_eq!(index_entries(&repository), entries_before, "{name}");
        assert_eq!(
            after.worktree["tracked.txt"], before.worktree["tracked.txt"],
            "{name}"
        );
        assert_eq!(
            fs::read(repository.path().join("config"))?,
            config_before,
            "{name}"
        );
        drop(repository);
        fixture.cleanup()?;
    }

    // Malformed working-tree-encoding inputs fail with explicit diagnostic without mutation.
    for (name, encoding, malformed) in [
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
    ] {
        let mut fixture = DisposableFixture::new(true);
        let attributes = format!("tracked.txt text eol=lf working-tree-encoding={encoding}\n");
        let (repository, _) = seed_canonical(&fixture, b"ok\n", attributes.as_bytes());
        fs::write(fixture.cwd.join(".gitattributes"), &attributes)?;
        fs::write(fixture.cwd.join("tracked.txt"), &malformed)?;
        let entries_before = index_entries(&repository);
        let config_before = fs::read(repository.path().join("config"))?;
        let before = fixture.snapshot_origin();
        let discovered = GitRepository::discover(&fixture.cwd)?;
        let err = discovered
            .clean_worktree_form("tracked.txt", &malformed)
            .expect_err("malformed input must fail")
            .to_string();
        assert!(
            err.contains("malformed working-tree-encoding")
                && !err.contains("unsupported checkout attribute"),
            "{name}: unexpected diagnostic: {err}"
        );
        let after = fixture.snapshot_origin();
        assert_eq!(after, before, "{name}: protected state");
        assert_eq!(index_entries(&repository), entries_before, "{name}");
        assert_eq!(
            fs::read(repository.path().join("config"))?,
            config_before,
            "{name}"
        );
        drop(discovered);
        drop(repository);
        fixture.cleanup()?;
    }

    // Real content edit in UTF-16LE must report dirty.
    let mut fixture = DisposableFixture::new(true);
    let attributes = "tracked.txt text eol=lf working-tree-encoding=UTF-16LE\n";
    let (repository, _) = seed_canonical(&fixture, b"original text\n", attributes.as_bytes());
    fs::write(fixture.cwd.join(".gitattributes"), attributes)?;
    fs::write(
        fixture.cwd.join("tracked.txt"),
        encoded_worktree("UTF-16LE", "original text\n"),
    )?;
    assert!(run_native(&fixture, "edit init", &["init"]).success);
    fs::write(
        fixture.cwd.join("tracked.txt"),
        encoded_worktree("UTF-16LE", "edited text\n"),
    )?;
    let command = run_native(&fixture, "edit status", &["status", "-s"]);
    assert!(command.success, "{command:?}");
    let envelope: Value = serde_json::from_str(&command.stdout)?;
    assert_eq!(envelope["data"]["summary"]["clean"], false);
    drop(repository);
    fixture.cleanup()?;
    Ok(())
}

type FilterSetup = (&'static [u8], &'static [u8], String);

fn setup_filter_repo(
    fixture: &DisposableFixture,
    encoded: bool,
    process: bool,
    path_ref: bool,
    node: &str,
    helper: &Path,
) -> Result<FilterSetup, Box<dyn Error>> {
    let old_work = if encoded {
        OLD_UTF16LE_CRLF_WORK
    } else {
        OLD_FILTER_WORK
    };
    let new_work = if encoded {
        NEW_UTF16LE_CRLF_WORK
    } else {
        NEW_FILTER_WORK
    };
    let attributes: &[u8] = if encoded {
        b"tracked.txt text eol=crlf working-tree-encoding=UTF-16LE\n"
    } else {
        b"tracked.txt filter=owned\n"
    };
    let filter = format!("{} {}", quoted(Path::new(node)), quoted(helper));
    {
        let repository = Repository::open(&fixture.cwd)?;
        let mut config = repository.config()?;
        config.set_bool("core.autocrlf", false)?;
        if !encoded {
            config.set_bool("filter.owned.required", true)?;
            if process {
                config.set_str("filter.owned.clean", "")?;
                config.set_str("filter.owned.smudge", "")?;
                config.set_str("filter.owned.process", &format!("{filter} process"))?;
            } else {
                for direction in ["clean", "smudge"] {
                    config.set_str(
                        &format!("filter.owned.{direction}"),
                        &format!("{filter} {direction}"),
                    )?;
                }
            }
        }
        let parent = repository.head()?.peel_to_commit()?;
        let parent_tree = parent.tree()?;
        let mut builder = repository.treebuilder(Some(&parent_tree))?;
        builder.insert("tracked.txt", repository.blob(OLD)?, 0o100644)?;
        builder.insert(".gitattributes", repository.blob(attributes)?, 0o100644)?;
        let tree = repository.find_tree(builder.write()?)?;
        let signature = Signature::new(
            "Marcus Markiewicz",
            "audit@example.invalid",
            &Time::new(1_700_000_060, 0),
        )?;
        let head = repository.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "owned filter consumer forms",
            &tree,
            &[&parent],
        )?;
        if path_ref {
            repository.reference("refs/tags/tracked.txt", head, false, "ambiguous operand")?;
        }
        let mut index = repository.index()?;
        index.read_tree(&tree)?;
        index.write()?;
    }
    fs::write(fixture.cwd.join(".gitattributes"), attributes)?;
    fs::write(fixture.cwd.join("tracked.txt"), old_work)?;
    assert!(run_native(fixture, "filter init", &["init"]).success);
    Ok((old_work, new_work, filter))
}

fn run_read_and_path_form_case(case: &str) -> Result<(), Box<dyn Error>> {
    let (node, helper) = filter_command()?;
    {
        let mut fixture = DisposableFixture::new(true);
        let encoded = case.starts_with("encoding");
        let process = case.starts_with("process");
        let materialize = case.contains("materialize") || case == "required-clean";
        let path_ref = case.ends_with("path-ref");
        let failure = case == "required-clean";
        let (old_work, new_work, filter) =
            setup_filter_repo(&fixture, encoded, process, path_ref, &node, &helper)?;
        fs::write(fixture.cwd.join("tracked.txt"), new_work)?;
        if materialize {
            assert!(
                run_native(
                    &fixture,
                    "assign",
                    &["assign", "-c", "default", "tracked.txt"]
                )
                .success,
                "{case}: assign failed"
            );
        }
        if failure {
            Repository::open(&fixture.cwd)?
                .config()?
                .set_str("filter.owned.clean", &format!("{filter} fail"))?;
        }
        let before = snapshot(&fixture, materialize)?;
        let command = if materialize { "materialize" } else { "revert" };
        let observed = run_native(&fixture, "read-forms", &[command, "tracked.txt"]);
        let diagnostic = format!("{}{}", observed.stdout, observed.stderr);
        assert_eq!(observed.success, !failure, "{case}: {observed:?}");
        let expected_final = if materialize || failure {
            new_work
        } else {
            old_work
        };
        assert_eq!(
            fs::read(fixture.cwd.join("tracked.txt"))?,
            expected_final,
            "{case}"
        );
        if materialize && !failure {
            let envelope: Value = serde_json::from_str(&observed.stdout)?;
            let record = &envelope["data"][0];
            assert_eq!(record["path"], "tracked.txt", "{case}");
            assert_eq!(record["cl"], "default", "{case}");
            assert_eq!(record["action"], "edit", "{case}");
            assert_eq!(record["binary"], encoded, "{case}");
            assert_eq!(record["baseSize"], old_work.len(), "{case}");
            assert_eq!(record["postSize"], new_work.len(), "{case}");
            assert_eq!(
                record["base"],
                if encoded {
                    Value::Null
                } else {
                    json!(std::str::from_utf8(old_work)?)
                },
                "{case}"
            );
            assert_eq!(
                record["post"],
                if encoded {
                    Value::Null
                } else {
                    json!(std::str::from_utf8(new_work)?)
                },
                "{case}"
            );
            assert_eq!(
                record["baseSha"],
                Oid::hash_object(ObjectType::Blob, OLD)?.to_string(),
                "{case}"
            );
            assert_eq!(
                record["postSha"],
                Oid::hash_object(ObjectType::Blob, NEW)?.to_string(),
                "{case}"
            );
        }
        if failure {
            assert!(
                diagnostic.contains("owned required filter failed"),
                "{case}: missing failure diagnostic in {diagnostic}"
            );
        }
        let after = snapshot(&fixture, materialize)?;
        assert_eq!(after, before, "{case}: protected state mutated");
        fixture.cleanup()?;
    }
    Ok(())
}

macro_rules! read_and_path_form_tests {
    ($(($name:ident, $case:literal)),+ $(,)?) => {
        $(
            #[test]
            fn $name() -> Result<(), Box<dyn Error>> {
                run_read_and_path_form_case($case)
            }
        )+
    };
}

read_and_path_form_tests! {
    (read_and_path_form_oneshot_materialize, "oneshot-materialize"),
    (read_and_path_form_process_materialize, "process-materialize"),
    (read_and_path_form_encoding_materialize, "encoding-materialize"),
    (read_and_path_form_oneshot_revert, "oneshot-revert"),
    (read_and_path_form_process_revert, "process-revert"),
    (read_and_path_form_encoding_revert, "encoding-revert"),
    (read_and_path_form_oneshot_path_ref, "oneshot-path-ref"),
    (read_and_path_form_process_path_ref, "process-path-ref"),
    (read_and_path_form_encoding_path_ref, "encoding-path-ref"),
    (read_and_path_form_required_clean, "required-clean"),
}

fn run_remaining_consumer_case(case: &str) -> Result<(), Box<dyn Error>> {
    let (node, helper) = filter_command()?;
    let mut fixture = DisposableFixture::new(true);
    let encoded = case.starts_with("encoding");
    let process = case.starts_with("process");
    let preview = case.ends_with("preview");
    let assign = case.ends_with("assign");
    let clean = case.ends_with("clean") || assign;
    let failure = case == "oneshot-required-clean";
    let (old_work, new_work, _) =
        setup_filter_repo(&fixture, encoded, process, false, &node, &helper)?;
    if assign {
        fs::write(fixture.cwd.join("tracked.txt"), new_work)?;
        assert!(
            run_native(
                &fixture,
                "assign setup",
                &["assign", "-c", "default", "tracked.txt"]
            )
            .success
        );
        assert!(run_native(&fixture, "revert setup", &["revert", "tracked.txt"]).success);
        assert_eq!(
            fs::read(fixture.cwd.join("tracked.txt"))?,
            old_work,
            "{case}: assign setup must restore checkout form"
        );
    }
    if !clean {
        fs::write(fixture.cwd.join("tracked.txt"), new_work)?;
    }
    let fixture_root = fixture.cwd.parent().ok_or("owned fixture root")?;
    let trace = fixture_root.join("required-clean-trace.txt");
    if failure {
        let probe = fixture_root.join("required-clean-probe.mjs");
        fs::write(&trace, b"not invoked\n")?;
        fs::write(
            &probe,
            "import fs from 'node:fs';\n\
             import { pathToFileURL } from 'node:url';\n\
             fs.writeFileSync(process.argv[3], 'required clean invoked\\n');\n\
             await import(pathToFileURL(process.argv[4]).href);\n",
        )?;
        Repository::open(&fixture.cwd)?.config()?.set_str(
            "filter.owned.clean",
            &format!(
                "{} {} fail {} {}",
                quoted(Path::new(&node)),
                quoted(&probe),
                quoted(&trace),
                quoted(&helper),
            ),
        )?;
    }
    let before = snapshot(&fixture, true)?;
    let args: Vec<&str> = if preview {
        vec!["materialize", "tracked.txt"]
    } else if assign {
        vec!["assign", "-c", "owned", "tracked.txt"]
    } else if clean {
        vec!["diff"]
    } else {
        vec!["diff", "tracked.txt"]
    };
    let command = run_native(&fixture, "remaining-consumer", &args);
    let diagnostic = format!("{}{}", command.stdout, command.stderr);
    let expected_success = !failure;
    assert_eq!(command.success, expected_success, "{case}: {command:?}");
    if preview {
        let envelope: Value = serde_json::from_str(&command.stdout)?;
        let record = &envelope["data"][0];
        assert_eq!(record["path"], "tracked.txt", "{case}");
        assert_eq!(record["cl"], "default", "{case}");
        assert_eq!(record["action"], "edit", "{case}");
        assert_eq!(record["binary"], encoded, "{case}");
        assert_eq!(record["baseSize"], old_work.len(), "{case}");
        assert_eq!(record["postSize"], new_work.len(), "{case}");
        assert_eq!(
            record["baseSha"],
            Oid::hash_object(ObjectType::Blob, OLD)?.to_string(),
            "{case}"
        );
        assert_eq!(
            record["postSha"],
            Oid::hash_object(ObjectType::Blob, NEW)?.to_string(),
            "{case}"
        );
    } else if assign {
        let envelope: Value = serde_json::from_str(&command.stdout)?;
        let record = &envelope["data"][0];
        assert_eq!(record["action"], "assigned", "{case}");
        assert_eq!(record["cl"], "owned", "{case}");
        assert_eq!(record["from"], "default", "{case}");
        assert_eq!(record["path"], "tracked.txt", "{case}");
    } else if failure {
        assert!(
            diagnostic.contains("owned required filter failed"),
            "{case}: {diagnostic}"
        );
        assert_eq!(
            fs::read(&trace)?,
            b"required clean invoked\n",
            "{case}: filter not invoked"
        );
    } else {
        let envelope: Value = serde_json::from_str(&command.stdout)?;
        let items = envelope["data"].as_array().ok_or("diff data array")?;
        if clean {
            let kinds: Vec<_> = items.iter().map(|item| item["kind"].as_str()).collect();
            assert_eq!(
                kinds,
                vec![Some("meta")],
                "{case}: clean diff should emit only meta"
            );
        } else {
            let files: Vec<_> = items.iter().filter(|item| item["kind"] == "file").collect();
            assert_eq!(files.len(), 1, "{case}: expected one diff file");
            let file = files[0];
            assert_eq!(file["path"], "tracked.txt", "{case}");
            assert_eq!(file["action"], "edit", "{case}");
            assert_eq!(
                file["type"],
                if encoded { "binary" } else { "text" },
                "{case}"
            );
            if !encoded {
                assert_eq!(file["oldContent"], std::str::from_utf8(old_work)?, "{case}");
                assert_eq!(file["newContent"], std::str::from_utf8(new_work)?, "{case}");
                assert!(
                    file["diff"].as_str().is_some_and(
                        |patch| patch.contains("-old \u{e9}") && patch.contains("+new \u{e9}")
                    ),
                    "{case}: diff patch"
                );
                assert_eq!(file["additions"], 1, "{case}");
                assert_eq!(file["deletions"], 1, "{case}");
            }
        }
    }
    let after = snapshot(&fixture, true)?;
    for key in ["head", "refs", "index", "profile", "registry", "config"] {
        assert_eq!(after[key], before[key], "{case}: protected {key}");
    }
    fixture.cleanup()?;
    Ok(())
}

macro_rules! remaining_consumer_tests {
    ($(($name:ident, $case:literal)),* $(,)?) => {
        $(
            #[test]
            fn $name() -> Result<(), Box<dyn Error>> {
                run_remaining_consumer_case($case)
            }
        )*
    };
}

remaining_consumer_tests! {
    (remaining_consumer_oneshot_preview, "oneshot-preview"),
    (remaining_consumer_process_preview, "process-preview"),
    (remaining_consumer_encoding_preview, "encoding-preview"),
    (remaining_consumer_oneshot_assign, "oneshot-assign"),
    (remaining_consumer_process_assign, "process-assign"),
    (remaining_consumer_encoding_assign, "encoding-assign"),
    (remaining_consumer_oneshot_diff_clean, "oneshot-diff-clean"),
    (remaining_consumer_process_diff_clean, "process-diff-clean"),
    (remaining_consumer_encoding_diff_clean, "encoding-diff-clean"),
    (remaining_consumer_oneshot_diff_edit, "oneshot-diff-edit"),
    (remaining_consumer_process_diff_edit, "process-diff-edit"),
    (remaining_consumer_encoding_diff_edit, "encoding-diff-edit"),
    (remaining_consumer_oneshot_required_clean, "oneshot-required-clean"),
}

fn run_filter_consumer_lifecycle_case(
    label: &str,
    encoded: bool,
    process: bool,
) -> Result<(), Box<dyn Error>> {
    let (node, helper) = filter_command()?;
    {
        // Status on clean filtered/encoded checkout.
        {
            let mut fixture = DisposableFixture::new(true);
            setup_filter_repo(&fixture, encoded, process, false, &node, &helper)?;
            let status = run_native(&fixture, "status -s", &["status", "-s"]);
            assert!(status.success, "{label} status: {status:?}");
            let envelope: Value = serde_json::from_str(&status.stdout)?;
            assert_eq!(
                envelope["data"]["summary"]["clean"], true,
                "{label}: clean status"
            );
            fixture.cleanup()?;
        }
        // Submit stores canonical LF UTF-8 blob while preserving worktree form.
        {
            let mut fixture = DisposableFixture::new(true);
            let (_, new_work, _) =
                setup_filter_repo(&fixture, encoded, process, false, &node, &helper)?;
            fs::write(fixture.cwd.join("tracked.txt"), new_work)?;
            let submit = run_native(
                &fixture,
                "submit",
                &["submit", "-d", "owned filter consumer"],
            );
            assert!(submit.success, "{label} submit: {submit:?}");
            let repository = Repository::open(&fixture.cwd)?;
            let commit = repository.head()?.peel_to_commit()?;
            let tree = commit.tree()?;
            let blob_id = tree.get_path(Path::new("tracked.txt"))?.id();
            assert_eq!(
                repository.find_blob(blob_id)?.content(),
                NEW,
                "{label}: canonical submitted blob"
            );
            assert_eq!(
                fs::read(fixture.cwd.join("tracked.txt"))?,
                new_work,
                "{label}: worktree form after submit"
            );
            drop(tree);
            drop(commit);
            drop(repository);
            fixture.cleanup()?;
        }
        // Revert restores initial worktree form (smudged/encoded).
        {
            let mut fixture = DisposableFixture::new(true);
            let (old_work, new_work, _) =
                setup_filter_repo(&fixture, encoded, process, false, &node, &helper)?;
            fs::write(fixture.cwd.join("tracked.txt"), new_work)?;
            let revert = run_native(&fixture, "revert -a", &["revert", "-a"]);
            assert!(revert.success, "{label} revert: {revert:?}");
            assert_eq!(
                fs::read(fixture.cwd.join("tracked.txt"))?,
                old_work,
                "{label}: worktree form after revert"
            );
            fixture.cleanup()?;
        }
    }
    Ok(())
}

#[test]
fn filter_consumers_status_submit_and_revert_required_oneshot() -> Result<(), Box<dyn Error>> {
    run_filter_consumer_lifecycle_case("required-oneshot", false, false)
}

#[test]
fn filter_consumers_status_submit_and_revert_required_process_v2() -> Result<(), Box<dyn Error>> {
    run_filter_consumer_lifecycle_case("required-process-v2", false, true)
}

#[test]
fn filter_consumers_status_submit_and_revert_utf16le_crlf() -> Result<(), Box<dyn Error>> {
    run_filter_consumer_lifecycle_case("utf16le-crlf", true, false)
}

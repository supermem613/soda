use crate::disposable_fixture::DisposableFixture;
use git2::{Repository, Signature, Time};
use serde_json::{json, Value};
use soda_rs::dpk::{
    encode_archive, read_archive, write_archive, DpkAction, DpkFileType, DpkManifest, DpkRecord,
};
use std::error::Error;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

const ATTRIBUTES_CRLF: &str = "*.txt text eol=crlf\n*.bin text eol=crlf\n";
const OLD_CRLF: &[u8] = b"old\n";
const NEW_CRLF: &[u8] = b"new\n";
const OLD_WORK_CRLF: &[u8] = b"old\r\n";
const NEW_WORK_CRLF: &[u8] = b"new\r\n";
const USER_WORK_CRLF: &[u8] = b"user\r\n";

const OLD_UTF8: &[u8] = b"old \xc3\xa9\n";
const FILTER_OLD: &[u8] = b"WORK:old \xc3\xa9\n";
const FILTER_NEW: &[u8] = b"WORK:new \xc3\xa9\n";
const ENCODED_OLD: &[u8] = b"o\0l\0d\0 \0\xe9\0\r\0\n\0";
const ENCODED_NEW: &[u8] = b"n\0e\0w\0 \0\xe9\0\r\0\n\0";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn quoted(path: &Path) -> String {
    format!("\"{}\"", path.to_string_lossy().replace('\\', "/"))
}

fn owned_bytes(path: &Path) -> Result<Option<Vec<u8>>, std::io::Error> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn logical_index(repository: &Repository) -> Value {
    let mut index = repository.index().expect("read index");
    index.read(true).expect("reload actual index");
    json!(index
        .iter()
        .map(|entry| {
            json!({
                "path": String::from_utf8(entry.path).expect("UTF8 fixture path"),
                "mode": entry.mode, "oid": entry.id.to_string(), "stage": (entry.flags >> 12) & 3,
            })
        })
        .collect::<Vec<_>>())
}

fn snapshot_excluding(
    fixture: &DisposableFixture,
    excluded: Option<&str>,
) -> Result<Value, Box<dyn Error>> {
    let repository = Repository::open(&fixture.cwd)?;
    let origin = fixture.snapshot_origin();
    let mut index = repository.index()?;
    index.read(true)?;
    let mut users = origin.worktree;
    users.retain(|path, _| !path.starts_with(".sd/") && Some(path.as_str()) != excluded);
    Ok(json!({
        "head": origin.head, "refs": origin.refs,
        "index": index.iter().map(|entry| json!({
            "path": entry.path, "mode": entry.mode, "oid": entry.id.to_string(),
            "stage": (entry.flags >> 12) & 3,
        })).collect::<Vec<_>>(),
        "users": users, "profile": origin.profile, "registry": origin.registry,
        "config": fs::read(repository.path().join("config"))?,
    }))
}

fn run_native(
    fixture: &DisposableFixture,
    label: &'static str,
    args: &[&str],
) -> crate::disposable_fixture::CommandRecord {
    let owned = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    fixture.run_native_at(label, &owned, &fixture.cwd)
}

fn seed_file(
    repository: &Repository,
    path: &str,
    bytes: &[u8],
    seconds: i64,
    attributes: &str,
) -> git2::Oid {
    let parent = repository
        .head()
        .expect("seed HEAD")
        .peel_to_commit()
        .expect("seed parent");
    let parent_tree = parent.tree().expect("seed parent tree");
    let mut builder = repository
        .treebuilder(Some(&parent_tree))
        .expect("seed builder");
    let blob = repository.blob(bytes).expect("seed canonical blob");
    let attributes = repository
        .blob(attributes.as_bytes())
        .expect("seed attributes");
    builder.insert(path, blob, 0o100644).expect("seed path");
    builder
        .insert(".gitattributes", attributes, 0o100644)
        .expect("seed attributes path");
    let tree_id = builder.write().expect("seed tree");
    let tree = repository.find_tree(tree_id).expect("seed written tree");
    let signature = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &Time::new(seconds, 0),
    )
    .expect("seed signature");
    let commit = repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "owned checkout pack",
            &tree,
            &[&parent],
        )
        .expect("seed commit");
    let mut index = repository.index().expect("seed index");
    index.read_tree(&tree).expect("seed index tree");
    index.write().expect("seed index write");
    commit
}

fn apply_record(seq: u32, path: &str, original: &[u8]) -> DpkRecord {
    DpkRecord::new(
        seq,
        DpkAction::Edit,
        DpkFileType::Text,
        format!("//depot/{path}"),
        1,
        format!("//depot/{path}"),
        Some(original.to_vec()),
        Some(NEW_CRLF.to_vec()),
        None,
    )
}

fn run_apply_safety_case(case: &str) -> Result<(), Box<dyn Error>> {
    let mut fixture = DisposableFixture::new(true);
    let filtering = case == "conversion-failure";
    let attributes: &[u8] = if filtering {
        b"*.txt text eol=crlf\ntracked.txt filter=owned\n"
    } else {
        b"*.txt text eol=crlf\n"
    };
    {
        let repository = Repository::open(&fixture.cwd)?;
        let parent = repository.head()?.peel_to_commit()?;
        let parent_tree = parent.tree()?;
        let mut builder = repository.treebuilder(Some(&parent_tree))?;
        for (path, bytes) in [
            ("tracked.txt", OLD_CRLF),
            ("other.txt", OLD_CRLF),
            (".gitattributes", attributes),
        ] {
            builder.insert(path, repository.blob(bytes)?, 0o100644)?;
        }
        let tree = repository.find_tree(builder.write()?)?;
        let signature = Signature::new(
            "Marcus Markiewicz",
            "audit@example.invalid",
            &Time::new(1_700_000_041, 0),
        )?;
        repository.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "owned apply safety control",
            &tree,
            &[&parent],
        )?;
        let mut index = repository.index()?;
        index.read_tree(&tree)?;
        index.write()?;
    }
    fs::write(fixture.cwd.join(".gitattributes"), attributes)?;
    for path in ["tracked.txt", "other.txt"] {
        fs::write(fixture.cwd.join(path), OLD_WORK_CRLF)?;
    }
    let init = run_native(&fixture, "apply init", &["init"]);
    assert!(init.success, "apply init failed ({case}): {init:?}");
    if case.contains("dirty") {
        fs::write(fixture.cwd.join("tracked.txt"), USER_WORK_CRLF)?;
    }
    if case.starts_with("staged") {
        let repository = Repository::open(&fixture.cwd)?;
        fs::write(fixture.cwd.join("tracked.txt"), b"staged\n")?;
        let mut index = repository.index()?;
        index.add_path(Path::new("tracked.txt"))?;
        index.write()?;
        fs::write(fixture.cwd.join("tracked.txt"), b"staged\r\n")?;
    }
    if filtering {
        let script = fixture.home.join("owned-filter.cjs");
        fs::write(
            &script,
            "if(process.argv[2]==='smudge'){process.stderr.write('owned smudge refusal');process.exitCode=1;}else{process.stdin.pipe(process.stdout);}\n",
        )?;
        let repository = Repository::open(&fixture.cwd)?;
        let mut config = repository.config()?;
        config.set_str(
            "filter.owned.clean",
            &format!("node {} clean", quoted(&script)),
        )?;
        config.set_str(
            "filter.owned.smudge",
            &format!("node {} smudge", quoted(&script)),
        )?;
        config.set_bool("filter.owned.required", true)?;
    }
    let package = fixture
        .home
        .parent()
        .ok_or("owned home has no parent")?
        .join("apply-forms.dpk");
    let original = if case.starts_with("mismatch") {
        b"other base\n".as_slice()
    } else {
        OLD_CRLF
    };
    let records = if case.starts_with("delete-") {
        vec![DpkRecord::new(
            0,
            DpkAction::Delete,
            DpkFileType::Text,
            "//depot/tracked.txt",
            1,
            "//depot/tracked.txt",
            Some(OLD_CRLF.to_vec()),
            None,
            None,
        )]
    } else if filtering {
        vec![
            apply_record(0, "other.txt", OLD_CRLF),
            apply_record(1, "tracked.txt", OLD_CRLF),
        ]
    } else {
        vec![apply_record(0, "tracked.txt", original)]
    };
    write_archive(
        &package,
        &DpkManifest::new(
            "owned",
            "supermem613",
            "owned",
            1_700_000_042,
            Vec::new(),
            records,
        ),
    )?;
    let before = snapshot_excluding(&fixture, Some("tracked.txt"))?;
    let index_path = Repository::open(&fixture.cwd)?.path().join("index");
    let original_index = case
        .starts_with("staged")
        .then(|| fs::read(&index_path))
        .transpose()?;
    let tracked_before = fs::read(fixture.cwd.join("tracked.txt"))?;
    let package_arg = package.to_string_lossy().into_owned();
    let mut args = vec!["apply", &package_arg, "-c", "applied"];
    if filtering || case.ends_with("-force") {
        args.push("-f");
    }
    let applied = run_native(&fixture, "apply forms", &args);
    let envelope: Value = serde_json::from_str(&applied.stdout)?;
    let should_succeed = case == "mismatch-force";
    let diagnostic = format!("{}{}", applied.stdout, applied.stderr);
    let refusal = if filtering {
        diagnostic.contains("owned smudge refusal")
    } else {
        [
            "already opened",
            "base revision mismatch",
            "staged",
            "local changes",
        ]
        .iter()
        .any(|message| applied.stdout.contains(message))
    };
    let expected_bytes = if should_succeed {
        NEW_WORK_CRLF
    } else {
        tracked_before.as_slice()
    };
    let final_bytes = owned_bytes(&fixture.cwd.join("tracked.txt"))?;
    let after = snapshot_excluding(&fixture, Some("tracked.txt"))?;
    assert_eq!(envelope["command"], "apply", "{case}");
    assert_eq!(envelope["ok"], should_succeed, "{case}: {envelope}");
    assert_eq!(applied.success, should_succeed, "{case}: {applied:?}");
    assert!(
        should_succeed || refusal,
        "{case}: expected refusal diagnostic in {diagnostic}"
    );
    assert_eq!(final_bytes.as_deref(), Some(expected_bytes), "{case}");
    assert_eq!(after, before, "{case}: protected state mutated");
    if let Some(original_index) = original_index {
        assert_eq!(
            fs::read(&index_path)?,
            original_index,
            "{case}: staged index mutated"
        );
    }
    fixture.cleanup()?;
    Ok(())
}

macro_rules! apply_safety_tests {
    ($(($name:ident, $case:literal)),+ $(,)?) => {
        $(
            #[test]
            fn $name() -> Result<(), Box<dyn Error>> {
                run_apply_safety_case($case)
            }
        )+
    };
}

apply_safety_tests! {
    (apply_safety_dirty, "dirty"),
    (apply_safety_dirty_force, "dirty-force"),
    (apply_safety_delete_dirty, "delete-dirty"),
    (apply_safety_delete_dirty_force, "delete-dirty-force"),
    (apply_safety_staged, "staged"),
    (apply_safety_staged_force, "staged-force"),
    (apply_safety_mismatch, "mismatch"),
    (apply_safety_mismatch_force, "mismatch-force"),
    (apply_safety_conversion_failure, "conversion-failure"),
}

fn cached_node_executable() -> Result<&'static str, Box<dyn Error>> {
    static NODE_EXEC: OnceLock<String> = OnceLock::new();
    if let Some(node) = NODE_EXEC.get() {
        return Ok(node.as_str());
    }
    let node_output = Command::new("node")
        .args(["-p", "process.execPath"])
        .output()?;
    assert!(node_output.status.success(), "resolve Node executable");
    let node = String::from_utf8(node_output.stdout)?.trim().to_owned();
    Ok(NODE_EXEC.get_or_init(|| node).as_str())
}

fn run_shelf_form_case(case: &str) -> Result<(), Box<dyn Error>> {
    let mut fixture = DisposableFixture::new(true);
    let encoded = case.starts_with("encoding");
    let added = case.ends_with("-add");
    let deleted = case == "dirty-delete-force";
    let refused = case.starts_with("dirty-") || case == "required-failure";
    let old_work = if encoded { ENCODED_OLD } else { FILTER_OLD };
    let new_work = if encoded { ENCODED_NEW } else { FILTER_NEW };
    let target = if added { "added.txt" } else { "tracked.txt" };
    let attributes: &[u8] = if encoded {
        b"*.txt text eol=crlf working-tree-encoding=UTF-16LE\n"
    } else {
        b"*.txt filter=owned\n"
    };
    let filter_command = if encoded {
        String::new()
    } else {
        let helper = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("checkout_filter_fixture.mjs");
        let node = cached_node_executable()?;
        format!("{} {}", quoted(Path::new(node)), quoted(&helper))
    };
    {
        let repository = Repository::open(&fixture.cwd)?;
        let mut config = repository.config()?;
        config.set_bool("core.autocrlf", false)?;
        if !encoded {
            config.set_bool("filter.owned.required", true)?;
            if case.starts_with("process") {
                config.set_str("filter.owned.clean", "")?;
                config.set_str("filter.owned.smudge", "")?;
                config.set_str("filter.owned.process", &format!("{filter_command} process"))?;
            } else {
                for direction in ["clean", "smudge"] {
                    config.set_str(
                        &format!("filter.owned.{direction}"),
                        &format!("{filter_command} {direction}"),
                    )?;
                }
            }
        }
        let parent = repository.head()?.peel_to_commit()?;
        let parent_tree = parent.tree()?;
        let mut builder = repository.treebuilder(Some(&parent_tree))?;
        builder.insert("tracked.txt", repository.blob(OLD_UTF8)?, 0o100644)?;
        builder.insert(".gitattributes", repository.blob(attributes)?, 0o100644)?;
        let tree = repository.find_tree(builder.write()?)?;
        let signature = Signature::new(
            "Marcus Markiewicz",
            "audit@example.invalid",
            &Time::new(1_700_000_050, 0),
        )?;
        repository.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "owned shelf forms",
            &tree,
            &[&parent],
        )?;
        let mut index = repository.index()?;
        index.read_tree(&tree)?;
        index.write()?;
    }
    fs::write(fixture.cwd.join(".gitattributes"), attributes)?;
    fs::write(fixture.cwd.join("tracked.txt"), old_work)?;
    assert!(run_native(&fixture, "shelf init", &["init"]).success);
    let before = snapshot_excluding(&fixture, Some(target))?;
    if deleted {
        fs::remove_file(fixture.cwd.join(target))?;
    } else {
        fs::write(fixture.cwd.join(target), new_work)?;
    }
    assert!(
        run_native(
            &fixture,
            "shelf assign",
            &["assign", "-c", "default", target]
        )
        .success
    );
    let saved = run_native(&fixture, "shelf save", &["shelf", "save", "default"]);
    assert!(saved.success, "{case}: shelf save failed: {saved:?}");
    let saved_result: Value = serde_json::from_str(&saved.stdout)?;
    let id = saved_result["data"][0]["id"].as_str().ok_or("shelf id")?;
    let package = fixture
        .cwd
        .join(".sd")
        .join("shelves")
        .join(format!("{id}.dpk"));
    let archive_bytes = fs::read(&package)?;
    let archive = read_archive(&package)?;
    let facets = archive
        .manifest
        .records
        .iter()
        .map(|record| {
            json!({
                "action": record.action.as_str(), "path": record.depot_path,
                "orig": record.orig, "changed": record.changed,
            })
        })
        .collect::<Vec<_>>();
    let expected_facets = json!([{
        "action": if added { "add" } else if deleted { "delete" } else { "edit" },
        "path": format!("//depot/{target}"),
        "orig": if added { None } else { Some(OLD_UTF8) },
        "changed": if deleted { None } else { Some(new_work) },
    }]);
    assert_eq!(json!(facets), expected_facets, "{case}: saved shelf facets");
    let saved_expected = if added { None } else { Some(old_work.to_vec()) };
    assert_eq!(
        owned_bytes(&fixture.cwd.join(target))?,
        saved_expected,
        "{case}: post-save worktree"
    );

    if case.starts_with("dirty-") {
        fs::write(fixture.cwd.join(target), b"WORK:local edit\n")?;
    } else if case == "required-failure" {
        Repository::open(&fixture.cwd)?
            .config()?
            .set_str("filter.owned.smudge", &format!("{filter_command} fail"))?;
    }
    let restore_before = snapshot_excluding(&fixture, Some(target))?;
    let target_before = owned_bytes(&fixture.cwd.join(target))?;
    let mut args = vec!["shelf", "restore", id];
    if case.starts_with("dirty-") {
        args.push("-f");
    }
    let restored = run_native(&fixture, "shelf restore", &args);
    let final_form = owned_bytes(&fixture.cwd.join(target))?;
    let after = snapshot_excluding(&fixture, Some(target))?;
    let expected_final = if refused {
        target_before
    } else {
        Some(new_work.to_vec())
    };
    assert_eq!(
        restored.success, !refused,
        "{case}: restore status {restored:?}"
    );
    assert_eq!(final_form, expected_final, "{case}: restored bytes");
    assert_eq!(after, restore_before, "{case}: protected state mutated");
    assert_eq!(before["head"], after["head"]);
    assert_eq!(before["refs"], after["refs"]);
    assert_eq!(before["index"], after["index"]);
    if refused {
        assert_eq!(
            owned_bytes(&package)?,
            Some(archive_bytes),
            "{case}: shelf retained on refusal"
        );
    } else {
        let restore_result: Value = serde_json::from_str(&restored.stdout)?;
        assert_eq!(
            restore_result["data"],
            json!([{
                "action": if added { "add" } else { "edit" },
                "cl": "default", "id": id, "inferred": false, "path": target,
            }]),
            "{case}: restore JSON payload"
        );
    }
    if case == "required-failure" {
        assert!(
            format!("{}{}", restored.stdout, restored.stderr)
                .contains("owned required filter failed"),
            "{case}: missing required filter failure diagnostic"
        );
    }
    fixture.cleanup()?;
    Ok(())
}

macro_rules! shelf_form_tests {
    ($(($name:ident, $case:literal)),* $(,)?) => {
        $(
            #[test]
            fn $name() -> Result<(), Box<dyn Error>> {
                run_shelf_form_case($case)
            }
        )*
    };
}

shelf_form_tests! {
    (shelf_oneshot_edit, "oneshot-edit"),
    (shelf_oneshot_add, "oneshot-add"),
    (shelf_process_edit, "process-edit"),
    (shelf_process_add, "process-add"),
    (shelf_encoding_edit, "encoding-edit"),
    (shelf_encoding_add, "encoding-add"),
    (shelf_dirty_edit_force, "dirty-edit-force"),
    (shelf_dirty_delete_force, "dirty-delete-force"),
    (shelf_required_failure, "required-failure"),
}

fn archive_summary(path: &Path) -> Value {
    let archive = read_archive(path).expect("read archive");
    json!(archive
        .manifest
        .records
        .iter()
        .map(|record| json!({
            "action": record.action.as_str(), "type": record.file_type.as_str(),
            "depot": record.depot_path,
            "orig": record.orig.as_deref().map(hex),
            "changed": record.changed.as_deref().map(hex),
        }))
        .collect::<Vec<_>>())
}

fn run_checkout_pack_byte_domain_case(case: &str) -> Result<(), Box<dyn Error>> {
    {
        let mut fixture = DisposableFixture::new(true);
        let binary = case.ends_with("binary");
        let path = if binary { "tracked.bin" } else { "tracked.txt" };
        let old: &[u8] = if binary { b"old\0\n" } else { b"old\n" };
        let new: &[u8] = if binary { b"new\0\n" } else { b"new\n" };
        let old_work: &[u8] = if binary { b"old\0\r\n" } else { b"old\r\n" };
        let new_work: &[u8] = if binary { b"new\0\r\n" } else { b"new\r\n" };
        let repository = Repository::open(&fixture.cwd)?;
        seed_file(&repository, path, old, 1_700_000_030, ATTRIBUTES_CRLF);
        fs::write(fixture.cwd.join(".gitattributes"), ATTRIBUTES_CRLF)?;
        fs::write(fixture.cwd.join(path), old_work)?;
        assert!(run_native(&fixture, "pack init", &["init"]).success);
        let root = fixture
            .home
            .parent()
            .expect("owned fixture root")
            .to_path_buf();
        let package = root.join("checkout-domain.dpk");
        let added = case.contains("add");
        let target = if added { "added.txt" } else { path };
        let historical = case == "historical-text";
        let applying = case == "apply-text";
        let shelving = case.starts_with("shelf-");
        let mut operand = "default".to_owned();
        if historical {
            operand = seed_file(&repository, path, new, 1_700_000_031, ATTRIBUTES_CRLF).to_string();
            fs::write(fixture.cwd.join(path), new_work)?;
        } else if applying {
            let record = DpkRecord::new(
                0,
                DpkAction::Edit,
                DpkFileType::Text,
                format!("//depot/{path}"),
                1,
                format!("//depot/{path}"),
                Some(old.to_vec()),
                Some(new.to_vec()),
                None,
            );
            let manifest = DpkManifest::new(
                "owned",
                "supermem613",
                "owned",
                1_700_000_032,
                Vec::new(),
                vec![record],
            );
            fs::write(&package, encode_archive(&manifest)?)?;
        } else {
            fs::write(fixture.cwd.join(target), new_work)?;
            assert!(
                run_native(
                    &fixture,
                    "pack assign",
                    &["assign", "-c", "default", target]
                )
                .success
            );
        }
        let before = snapshot_excluding(&fixture, Some(target))?;
        let index_before = logical_index(&repository);
        let records = if shelving {
            let saved = run_native(&fixture, "shelf save", &["shelf", "save", "default"]);
            assert!(saved.success, "{case}: {saved:?}");
            let envelope: Value = serde_json::from_str(&saved.stdout)?;
            let id = envelope["data"][0]["id"].as_str().expect("shelf id");
            let saved_dpk = fixture
                .cwd
                .join(".sd")
                .join("shelves")
                .join(format!("{id}.dpk"));
            assert_eq!(
                fs::read(fixture.cwd.join(path))?,
                old_work,
                "{case}: post-save tracked"
            );
            assert_eq!(
                owned_bytes(&fixture.cwd.join(target))?,
                if added { None } else { Some(old_work.to_vec()) },
                "{case}: post-save target"
            );
            let records = archive_summary(&saved_dpk);
            let restored = run_native(&fixture, "shelf restore", &["shelf", "restore", id]);
            assert!(restored.success, "{case}: {restored:?}");
            records
        } else if applying {
            let pkg = package.to_string_lossy().into_owned();
            let applied = run_native(&fixture, "apply", &["apply", &pkg]);
            assert!(applied.success, "{case}: {applied:?}");
            archive_summary(&package)
        } else {
            let pkg = package.to_string_lossy().into_owned();
            let packed = run_native(&fixture, "pack", &["pack", &operand, "-o", &pkg]);
            assert!(packed.success, "{case}: {packed:?}");
            archive_summary(&package)
        };
        let after = snapshot_excluding(&fixture, Some(target))?;
        let index_after = logical_index(&repository);
        let canonical_changed = historical || applying;
        let expected_changed = if canonical_changed { new } else { new_work };
        let expected_original = if added { None } else { Some(hex(old)) };
        let expected_records = json!([{
            "action": if added { "add" } else { "edit" },
            "type": if binary { "binary" } else { "text" },
            "depot": format!("//depot/{target}"),
            "orig": expected_original,
            "changed": hex(expected_changed),
        }]);
        let expected_final = if shelving { expected_changed } else { new_work };
        assert_eq!(records, expected_records, "{case}: archive records");
        assert_eq!(
            owned_bytes(&fixture.cwd.join(target))?.as_deref(),
            Some(expected_final),
            "{case}: final bytes"
        );
        assert_eq!(after, before, "{case}: protected state");
        assert_eq!(index_after, index_before, "{case}: index preserved");
        drop(repository);
        fixture.cleanup()?;
    }
    Ok(())
}

macro_rules! checkout_pack_byte_domain_tests {
    ($(($name:ident, $case:literal)),+ $(,)?) => {
        $(
            #[test]
            fn $name() -> Result<(), Box<dyn Error>> {
                run_checkout_pack_byte_domain_case($case)
            }
        )+
    };
}

checkout_pack_byte_domain_tests! {
    (checkout_pack_byte_domain_pending_add_text, "pending-add-text"),
    (checkout_pack_byte_domain_pending_edit_text, "pending-edit-text"),
    (checkout_pack_byte_domain_pending_edit_binary, "pending-edit-binary"),
    (checkout_pack_byte_domain_historical_text, "historical-text"),
    (checkout_pack_byte_domain_apply_text, "apply-text"),
    (checkout_pack_byte_domain_shelf_add_text, "shelf-add-text"),
    (checkout_pack_byte_domain_shelf_edit_text, "shelf-edit-text"),
    (checkout_pack_byte_domain_shelf_edit_binary, "shelf-edit-binary"),
}

#[test]
fn ident_submit_print_and_historical_pack_apply() -> Result<(), Box<dyn Error>> {
    let old = b"$Id$\nold \xc3\xa9\n";
    let new = b"$Id$\nnew \xc3\xa9\n";
    for encoded in [false, true] {
        let attributes = if encoded {
            "tracked.txt ident text eol=crlf working-tree-encoding=UTF-16LE\n"
        } else {
            "tracked.txt ident text eol=crlf\n"
        };
        let mut source = DisposableFixture::new(true);
        let repository = Repository::open(&source.cwd)?;
        seed_file(&repository, "tracked.txt", old, 1_700_000_030, attributes);
        drop(repository);
        fs::write(source.cwd.join(".gitattributes"), attributes)?;
        fs::write(source.cwd.join("tracked.txt"), old)?;
        assert!(run_native(&source, "ident init", &["init"]).success);
        let work = |canonical: &[u8], expand: bool| {
            let oid = git2::Oid::hash_object(git2::ObjectType::Blob, canonical).unwrap();
            let text = String::from_utf8(canonical.to_vec()).unwrap();
            let text = if expand {
                text.replace("$Id$", &format!("$Id: {oid} $"))
            } else {
                text
            };
            let text = text.replace('\n', "\r\n");
            if encoded {
                text.encode_utf16()
                    .flat_map(u16::to_le_bytes)
                    .collect::<Vec<_>>()
            } else {
                text.into_bytes()
            }
        };
        fs::write(source.cwd.join("tracked.txt"), work(new, true))?;
        let submit = run_native(&source, "ident submit", &["submit", "-d", "ident consumer"]);
        assert!(submit.success, "IDENT submit: {submit:?}");
        let repository = Repository::open(&source.cwd)?;
        let commit = repository.head()?.peel_to_commit()?;
        let tree = commit.tree()?;
        let blob = tree.get_path(Path::new("tracked.txt"))?.id();
        assert_eq!(repository.find_blob(blob)?.content(), new);
        let printed = run_native(&source, "ident print", &["print", "tracked.txt"]);
        assert!(printed.success, "IDENT print: {printed:?}");
        let printed_data: Value = serde_json::from_str(&printed.stdout)?;
        assert_eq!(
            printed_data["data"][0]["content"],
            std::str::from_utf8(new)?
        );
        let package = source.home.parent().unwrap().join("ident.dpk");
        let commit_id = commit.id().to_string();
        let pkg = package.to_string_lossy().into_owned();
        let packed = run_native(&source, "ident pack", &["pack", &commit_id, "-o", &pkg]);
        assert!(packed.success, "IDENT historical pack: {packed:?}");
        let packed_archive = read_archive(&package)?;
        let record = packed_archive
            .manifest
            .records
            .iter()
            .find(|record| record.depot_path == "//depot/tracked.txt")
            .expect("tracked record");
        assert_eq!(record.orig.as_deref(), Some(old.as_slice()));
        assert_eq!(record.changed.as_deref(), Some(new.as_slice()));

        let mut recipient = DisposableFixture::new(true);
        let recipient_repository = Repository::open(&recipient.cwd)?;
        seed_file(
            &recipient_repository,
            "tracked.txt",
            old,
            1_700_000_030,
            attributes,
        );
        fs::write(recipient.cwd.join(".gitattributes"), attributes)?;
        fs::write(recipient.cwd.join("tracked.txt"), work(old, true))?;
        assert!(run_native(&recipient, "ident recipient init", &["init"]).success);
        let before = recipient.snapshot_origin();
        let index_before = logical_index(&recipient_repository);
        let applied = run_native(
            &recipient,
            "ident apply",
            &["apply", &pkg, "-c", "imported"],
        );
        let actual = fs::read(recipient.cwd.join("tracked.txt"))?;
        let after = recipient.snapshot_origin();
        let index_after = logical_index(&recipient_repository);
        drop(recipient_repository);
        recipient.cleanup()?;
        drop(tree);
        drop(commit);
        drop(repository);
        source.cleanup()?;
        assert!(applied.success, "IDENT apply: {applied:?}");
        assert_eq!(actual, work(new, false), "IDENT recipient worktree bytes");
        assert_eq!(after.head, before.head);
        assert_eq!(after.refs, before.refs);
        assert_eq!(index_after, index_before);
    }
    Ok(())
}

#[test]
fn encoded_text_delete_apply_removes_file_and_records_delete() -> Result<(), Box<dyn Error>> {
    let attributes = "tracked.txt text working-tree-encoding=UTF-16LE\n";
    let mut fixture = DisposableFixture::new(true);
    let repository = Repository::open(&fixture.cwd)?;
    seed_file(
        &repository,
        "tracked.txt",
        b"old\n",
        1_700_000_030,
        attributes,
    );
    fs::write(fixture.cwd.join(".gitattributes"), attributes)?;
    fs::write(fixture.cwd.join("tracked.txt"), b"o\0l\0d\0\n\0")?;
    assert!(run_native(&fixture, "encoded delete init", &["init"]).success);
    let manifest = DpkManifest::new(
        "encoded-delete",
        "supermem613",
        "owned",
        1_700_000_031,
        Vec::new(),
        vec![DpkRecord::new(
            0,
            DpkAction::Delete,
            DpkFileType::Text,
            "//depot/tracked.txt",
            1,
            "//depot/tracked.txt",
            Some(b"old\n".to_vec()),
            None,
            None,
        )],
    );
    let package = fixture.home.parent().unwrap().join("delete.dpk");
    fs::write(&package, encode_archive(&manifest)?)?;
    let before = fixture.snapshot_origin();
    let index_before = logical_index(&repository);
    let pkg = package.to_string_lossy().into_owned();
    let applied = run_native(
        &fixture,
        "encoded delete apply",
        &["apply", &pkg, "-c", "imported"],
    );
    let after = fixture.snapshot_origin();
    let index_after = logical_index(&repository);
    let pending: Value = serde_json::from_slice(&fs::read(
        fixture.cwd.join(".sd/worktrees/main/pending.json"),
    )?)?;
    drop(repository);
    fixture.cleanup()?;
    assert!(applied.success, "encoded delete apply: {applied:?}");
    assert_eq!(
        pending["changelists"]["imported"]["files"][0]["action"],
        "delete"
    );
    assert_eq!(after.head, before.head);
    assert_eq!(after.refs, before.refs);
    assert_eq!(index_after, index_before);
    let mut expected = before.worktree;
    expected.remove("tracked.txt");
    expected.retain(|path, _| !path.starts_with(".sd/"));
    let mut actual = after.worktree;
    actual.retain(|path, _| !path.starts_with(".sd/"));
    assert_eq!(actual, expected);
    Ok(())
}

#[test]
fn selected_text_pack_emits_canonical_lf_facets() -> Result<(), Box<dyn Error>> {
    const OLD: &[u8] = b"a\nb\nc\nd\n";
    const EDITED: &[u8] = b"A\r\nb\r\nc\r\nD\r\n";
    const SELECTED: &[u8] = b"A\nb\nc\nd\n";
    const ATTRS: &[u8] = b"tracked.txt text eol=crlf\n";

    let mut fixture = DisposableFixture::new(true);
    {
        let repository = Repository::open(&fixture.cwd)?;
        let parent = repository.head()?.peel_to_commit()?;
        let parent_tree = parent.tree()?;
        let mut builder = repository.treebuilder(Some(&parent_tree))?;
        builder.insert("tracked.txt", repository.blob(OLD)?, 0o100644)?;
        builder.insert(".gitattributes", repository.blob(ATTRS)?, 0o100644)?;
        let tree = repository.find_tree(builder.write()?)?;
        let signature = Signature::new(
            "Marcus Markiewicz",
            "audit@example.invalid",
            &Time::new(1_700_000_040, 0),
        )?;
        repository.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "owned synthesized pack control",
            &tree,
            &[&parent],
        )?;
        let mut index = repository.index()?;
        index.read_tree(&tree)?;
        index.write()?;
    }
    fs::write(fixture.cwd.join(".gitattributes"), ATTRS)?;
    fs::write(fixture.cwd.join("tracked.txt"), b"a\r\nb\r\nc\r\nd\r\n")?;
    assert!(run_native(&fixture, "synth init", &["init"]).success);
    fs::write(fixture.cwd.join("tracked.txt"), EDITED)?;
    assert!(
        run_native(
            &fixture,
            "synth assign",
            &["assign", "-c", "default", "tracked.txt"]
        )
        .success
    );
    assert!(run_native(&fixture, "synth change", &["change", "selected"]).success);
    assert!(
        run_native(
            &fixture,
            "synth chunk",
            &["chunk", "-c", "selected", "tracked.txt:1-1"]
        )
        .success
    );

    let before = snapshot_excluding(&fixture, None)?;
    let package = fixture.home.parent().unwrap().join("synthesized.dpk");
    let pkg = package.to_string_lossy().into_owned();
    let packed = run_native(&fixture, "synth pack", &["pack", "selected", "-o", &pkg]);
    assert!(packed.success, "synthesized pack failed: {packed:?}");
    let archive = read_archive(&package)?;
    let after = snapshot_excluding(&fixture, None)?;
    let actual = archive
        .manifest
        .records
        .iter()
        .map(|record| {
            json!({
                "action": record.action.as_str(), "type": record.file_type.as_str(),
                "path": record.depot_path, "orig": record.orig, "changed": record.changed,
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(
        json!(actual),
        json!([{
            "action": "edit", "type": "text", "path": "//depot/tracked.txt",
            "orig": OLD, "changed": SELECTED,
        }])
    );
    assert_eq!(after, before);
    assert_eq!(fs::read(fixture.cwd.join("tracked.txt"))?, EDITED);
    fixture.cleanup()?;
    Ok(())
}

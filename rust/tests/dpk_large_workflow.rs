use std::fs;
use std::path::{Path, PathBuf};

use git2::{Repository, RepositoryInitOptions, Signature};
use serde_json::{json, Value};
use soda_rs::dpk::decode_archive;
use soda_rs::{render_at, workspace_init};
use uuid::Uuid;

const RECORD_COUNT: usize = 101;

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("soda-dpk-wide-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).expect("create fixture root");
        fs::write(root.join("README.md"), b"base\n").expect("write baseline");
        fs::create_dir_all(root.join("rust")).expect("create Rust fixture directory");
        fs::write(root.join("rust").join("Cargo.toml"), b"base manifest\n")
            .expect("write manifest baseline");

        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = Repository::init_opts(&root, &options).expect("initialize repository");
        {
            let mut config = repository.config().expect("open fixture config");
            config
                .set_str("user.name", "Soda Test")
                .expect("configure fixture author");
            config
                .set_str("user.email", "soda-test@example.invalid")
                .expect("configure fixture email");
            config
                .set_bool("core.autocrlf", false)
                .expect("configure deterministic checkout");
        }
        let base = Path::new("README.md");
        let mut index = repository.index().expect("open fixture index");
        index.add_path(base).expect("stage baseline");
        index
            .add_path(Path::new("rust/Cargo.toml"))
            .expect("stage manifest baseline");
        index.write().expect("write baseline index");
        let tree_id = index.write_tree().expect("write baseline tree");
        let tree = repository.find_tree(tree_id).expect("read baseline tree");
        let signature =
            Signature::now("Soda Test", "soda-test@example.invalid").expect("fixture signature");
        repository
            .commit(Some("HEAD"), &signature, &signature, "baseline", &tree, &[])
            .expect("commit baseline");
        workspace_init::initialize(&root, "dpk-wide-workflow").expect("initialize soda workspace");
        Self { root }
    }

    fn add_records(&self) -> Vec<(String, Vec<u8>)> {
        let records = (0..RECORD_COUNT)
            .map(|seqno| {
                let path = record_path(seqno);
                let bytes = record_bytes(seqno);
                let absolute = self.root.join(&path);
                fs::create_dir_all(absolute.parent().expect("record parent"))
                    .expect("create record directory");
                fs::write(absolute, &bytes).expect("write record bytes");
                (path, bytes)
            })
            .collect::<Vec<_>>();

        let mut args = vec!["assign".to_owned(), "-c".to_owned(), "default".to_owned()];
        args.extend(records.iter().map(|(path, _)| path.clone()));
        self.successful(&args);

        let status = self.successful_strs(&["status"]);
        assert_eq!(
            status["data"]["files"].as_array().map(Vec::len),
            Some(RECORD_COUNT)
        );
        records
    }

    fn successful(&self, args: &[String]) -> Value {
        let output = render_at(&self.root, args.iter().map(String::as_str));
        assert_eq!(
            output.exit_code, 0,
            "public command {args:?}: {}{}",
            output.stdout, output.stderr
        );
        serde_json::from_str(&output.stdout).expect("command JSON")
    }

    fn successful_strs(&self, args: &[&str]) -> Value {
        let output = render_at(&self.root, args.iter().copied());
        assert_eq!(
            output.exit_code, 0,
            "public command {args:?}: {}{}",
            output.stdout, output.stderr
        );
        serde_json::from_str(&output.stdout).expect("command JSON")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.root) {
            eprintln!(
                "fixture cleanup failed for {}: {error}",
                self.root.display()
            );
        }
    }
}

fn record_path(seqno: usize) -> String {
    format!("wide/file-{seqno:03}.dat")
}

fn record_bytes(seqno: usize) -> Vec<u8> {
    if seqno.is_multiple_of(2) {
        format!("text-payload-{seqno}\r\n").into_bytes()
    } else {
        vec![0, seqno as u8, b'D', b'P', b'K']
    }
}

#[test]
fn public_pack_apply_and_materialize_support_wide_record_ids() {
    let source = Fixture::new();
    let expected = source.add_records();
    let archive_path = source.root.join("wide.dpk");
    let archive_name = archive_path.to_string_lossy().into_owned();
    let packed = source.successful(&["pack".to_owned(), "-o".to_owned(), archive_name.clone()]);
    assert_eq!(packed["data"][0]["fileCount"], RECORD_COUNT);

    let bytes = fs::read(&archive_path).expect("read packed archive");
    let archive = decode_archive(&bytes).expect("decode packed archive");
    assert_eq!(archive.manifest.version, 7);
    assert_eq!(archive.manifest.records.len(), RECORD_COUNT);
    for (seqno, record) in archive.manifest.records.iter().enumerate() {
        let (path, payload) = &expected[seqno];
        assert_eq!(record.seqno, seqno as u32);
        assert_eq!(record.depot_path, format!("//depot/{path}"));
        assert_eq!(record.changed.as_deref(), Some(payload.as_slice()));
    }
    for seqno in [99_usize, 100] {
        let record = archive
            .manifest
            .records
            .iter()
            .find(|record| record.seqno == seqno as u32)
            .expect("boundary sequence exists");
        assert_eq!(record.depot_path, format!("//depot/{}", record_path(seqno)));
    }

    let materialized = source.successful(&[
        "materialize".to_owned(),
        archive_name.clone(),
        "-r".to_owned(),
        "100".to_owned(),
    ]);
    assert_eq!(materialized["data"]["path"], record_path(100));
    assert_eq!(
        materialized["data"]["post"],
        String::from_utf8(record_bytes(100)).expect("selected record is text")
    );

    let target = Fixture::new();
    let applied = target.successful_strs(&["apply", &archive_name, "-c", "restored"]);
    assert_eq!(applied["data"][0]["fileCount"], RECORD_COUNT);
    for (path, payload) in expected {
        assert_eq!(
            fs::read(target.root.join(path)).expect("read applied bytes"),
            payload
        );
    }
}

#[test]
fn public_diff_pack_supports_101_records_and_preserves_bytes() {
    let fixture = Fixture::new();
    let records = (0..RECORD_COUNT)
        .map(|seqno| {
            let payload = record_bytes(seqno);
            json!({
                "action": "add",
                "type": if seqno % 2 == 0 { "text" } else { "binary" },
                "depotSpec": format!("//depot/{}", record_path(seqno)),
                "mappedSpec": format!("//depot/{}", record_path(seqno)),
                "baseRev": 0,
                "changed": payload,
            })
        })
        .collect::<Vec<_>>();
    let diff_bundle = fixture.root.join("large-diff.json");
    fs::write(
        &diff_bundle,
        serde_json::to_vec(&json!({"records": records})).expect("encode diff bundle JSON"),
    )
    .expect("write diff bundle");
    let diff_path = diff_bundle.to_string_lossy().into_owned();
    let archive_path = fixture.root.join("from-diff.dpk");
    let archive_name = archive_path.to_string_lossy().into_owned();
    let packed = fixture.successful(&[
        "pack".to_owned(),
        "-p".to_owned(),
        diff_path,
        "-o".to_owned(),
        archive_name,
    ]);
    assert_eq!(packed["data"][0]["fileCount"], RECORD_COUNT);

    let archive =
        decode_archive(&fs::read(archive_path).expect("read diff pack")).expect("decode diff pack");
    assert_eq!(archive.manifest.version, 7);
    assert_eq!(archive.manifest.records.len(), RECORD_COUNT);
    for (seqno, record) in archive.manifest.records.iter().enumerate() {
        assert_eq!(record.seqno, seqno as u32);
        assert_eq!(
            record.changed.as_deref(),
            Some(record_bytes(seqno).as_slice())
        );
    }
}

#[test]
fn public_shelf_save_and_restore_use_wide_shared_codec() {
    let fixture = Fixture::new();
    let expected = fixture.add_records();

    let saved = fixture.successful_strs(&["shelf", "save", "default"]);
    assert_eq!(saved["data"][0]["fileCount"], RECORD_COUNT);
    let shelf_id = saved["data"][0]["id"]
        .as_str()
        .expect("saved shelf id")
        .to_owned();

    let restored = fixture.successful_strs(&["shelf", "restore", &shelf_id, "-f"]);
    let restored_files = restored["data"].as_array().expect("restored file records");
    assert_eq!(restored_files.len(), RECORD_COUNT);
    for (path, payload) in expected {
        assert!(restored_files
            .iter()
            .any(|record| record["path"] == path && record["id"] == shelf_id));
        assert_eq!(
            fs::read(fixture.root.join(path)).expect("read restored shelf bytes"),
            payload
        );
    }
}

#[test]
fn public_shelf_save_preserves_case_for_head_blob_lookup() {
    let fixture = Fixture::new();
    let changed = b"changed manifest\n";
    fs::write(fixture.root.join("rust").join("Cargo.toml"), changed).expect("edit manifest");
    fixture.successful_strs(&["assign", "-c", "default", "rust/Cargo.toml"]);

    let saved = fixture.successful_strs(&["shelf", "save", "default"]);
    let shelf_id = saved["data"][0]["id"].as_str().expect("saved shelf id");
    let archive_path = fixture
        .root
        .join(".sd")
        .join("shelves")
        .join(format!("{shelf_id}.dpk"));
    let archive = decode_archive(&fs::read(archive_path).expect("read shelf archive"))
        .expect("decode shelf archive");
    let record = archive.manifest.records.first().expect("shelf record");

    assert_eq!(record.depot_path, "//depot/rust/Cargo.toml");
    assert_eq!(record.orig.as_deref(), Some(b"base manifest\n".as_slice()));
    assert_eq!(record.changed.as_deref(), Some(changed.as_slice()));
}

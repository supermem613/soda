use super::*;
use crate::sidequest_registry::mutate_global_sidequests;
use crate::{render_at, sidequest_start, workspace_init};
use git2::{IndexAddOption, RepositoryInitOptions, Signature};

#[test]
fn absent_profile_uses_the_standard_default_without_mutation() {
    let fixture = Fixture::new(None);
    let path = fixture.origin.join(".sd").join("config.json");
    fs::write(&path, b"{}").expect("legacy configuration");
    let before = fs::read(&path).expect("configuration snapshot");
    let caller = readonly_workspace(&fixture.origin).expect("legacy caller");
    let profile = resolve_profile(&caller, || Ok(fixture.home.join(".sd")))
        .expect("standard profile for missing route");
    assert_eq!(profile, fixture.home.join(".sd"));
    let entry = selected_entry(&caller, "target", &profile).expect("registered target");
    assert_eq!(PathBuf::from(entry.path), fixture.child);
    assert_eq!(fs::read(&path).expect("preserved configuration"), before);
}

#[test]
fn recorded_profile_remains_authoritative_over_the_default() {
    let fixture = Fixture::new(None);
    let caller = readonly_workspace(&fixture.origin).expect("recorded caller");
    let profile = resolve_profile(&caller, || Err(invalid("default must not be selected")))
        .expect("recorded profile");
    assert!(same_path(&profile, &fixture.home.join(".sd")).expect("profile equality"));
    let entry = selected_entry(&caller, "target", &profile).expect("recorded registry");
    assert_eq!(PathBuf::from(entry.path), fixture.child);
}

#[test]
fn malformed_recorded_profile_preserves_its_error_without_default_lookup() {
    let fixture = Fixture::new(None);
    let path = fixture.origin.join(".sd").join("config.json");
    fs::write(&path, br#"{"profileDir":[]}"#).expect("malformed recorded profile");
    let before = fs::read(&path).expect("configuration snapshot");
    let caller = readonly_workspace(&fixture.origin).expect("caller context");
    let error = resolve_profile(&caller, || Ok(fixture.home.join(".sd")))
        .expect_err("recorded configuration error");
    assert!(error.to_string().contains("value must be a string"));
    assert_eq!(fs::read(&path).expect("preserved configuration"), before);
}

struct Fixture {
    root: PathBuf,
    origin: PathBuf,
    child: PathBuf,
    home: PathBuf,
    output: PathBuf,
    base: Oid,
}

impl Fixture {
    fn new(attributes: Option<&str>) -> Self {
        Self::new_with_baseline(
            attributes,
            if attributes.is_some() {
                b"base\r\n"
            } else {
                b"base\n"
            },
        )
    }

    fn new_with_baseline(attributes: Option<&str>, baseline: &[u8]) -> Self {
        let root = std::env::temp_dir().join(format!("soda-pack-guards-{}", Uuid::new_v4()));
        let origin = root.join("origin");
        let home = root.join("home");
        let output = root.join("output");
        let hooks = root.join("hooks");
        for path in [&origin, &home, &output, &hooks] {
            fs::create_dir_all(path).expect("fixture directory");
        }
        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let repo = Repository::init_opts(&origin, &options).expect("fixture repository");
        let mut config = repo.config().expect("fixture config");
        config.set_str("user.name", "Soda Test").expect("author");
        config
            .set_str("user.email", "soda-test@example.invalid")
            .expect("email");
        config
            .set_bool("core.autocrlf", false)
            .expect("checkout policy");
        config
            .set_str("core.hooksPath", hooks.to_str().expect("hooks path"))
            .expect("prior hooks");
        fs::write(origin.join(".gitignore"), b".sd/\nignored/\n").expect("ignore controls");
        fs::write(origin.join("file.txt"), baseline).expect("baseline");
        fs::write(origin.join("sparse.txt"), b"sparse base\n").expect("sparse baseline");
        if let Some(attributes) = attributes {
            fs::write(origin.join(".gitattributes"), attributes).expect("base attributes");
        }
        let mut index = repo.index().expect("index");
        index
            .add_all(["*"], IndexAddOption::DEFAULT, None)
            .expect("stage");
        index.write().expect("persist index");
        let tree_id = index.write_tree().expect("tree");
        let tree = repo.find_tree(tree_id).expect("base tree");
        let signature =
            Signature::now("Soda Test", "soda-test@example.invalid").expect("signature");
        let base = repo
            .commit(Some("HEAD"), &signature, &signature, "base", &tree, &[])
            .expect("commit");
        workspace_init::initialize(&origin, "fixture").expect("adopt");
        fs::write(
            origin.join(".sd").join("config.json"),
            serde_json::to_vec(&json!({ "profileDir": home.join(".sd") })).expect("profile JSON"),
        )
        .expect("record profile");
        let started = sidequest_start::run(
            &["start".into(), "target".into(), "-s".into(), "off".into()],
            &origin,
            &home,
        )
        .expect("registered sidequest");
        let child = PathBuf::from(started[0]["path"].as_str().expect("child"));
        fs::write(output.join("sentinel"), b"retain").expect("output sentinel");
        Self {
            root,
            origin,
            child,
            home,
            output,
            base,
        }
    }

    fn archive(&self) -> PathBuf {
        self.output.join("backup.dpk")
    }

    fn change(&self) {
        fs::write(self.child.join("file.txt"), b"final\n").expect("raw edit");
    }

    fn pack(&self, caller: &Path, selector: &str, output: &Path) -> crate::CliOutput {
        render_at(
            caller,
            [
                "pack",
                "-s",
                selector,
                "-o",
                output.to_str().expect("output"),
            ],
        )
    }

    fn success(&self) -> crate::dpk::DpkArchive {
        let result = self.pack(&self.origin, "target", &self.archive());
        assert_eq!(result.exit_code, 0, "{}", result.stdout);
        read_archive(&self.archive()).expect("verified archive")
    }

    fn rejection(&self, expected: &str) {
        let context = readonly_workspace(&self.child).expect("source context");
        let pending = read_optional(&context.store.pending_path()).expect("pending snapshot");
        let repo = Repository::open(&self.child).expect("source");
        let index = fs::read(repo.path().join("index")).expect("index snapshot");
        let output = fs::read(self.output.join("sentinel")).expect("sentinel snapshot");
        let result = self.pack(&self.origin, "target", &self.archive());
        assert_ne!(result.exit_code, 0, "{}", result.stdout);
        assert!(result.stdout.contains(expected), "{}", result.stdout);
        assert_eq!(
            read_optional(&context.store.pending_path()).expect("pending"),
            pending
        );
        assert_eq!(fs::read(repo.path().join("index")).expect("index"), index);
        assert_eq!(
            fs::read(self.output.join("sentinel")).expect("sentinel"),
            output
        );
        let names: BTreeSet<_> = fs::read_dir(&self.output)
            .expect("output inventory")
            .map(|entry| entry.expect("output entry").file_name())
            .collect();
        assert_eq!(names, BTreeSet::from(["sentinel".into()]));
    }

    fn registry(&self, change: impl FnOnce(&mut SidequestEntry)) {
        mutate_global_sidequests(&self.home, |registry| {
            change(
                registry
                    .sidequests
                    .get_mut("target")
                    .expect("registered entry"),
            );
        })
        .expect("fixture registry mutation");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).expect("clean isolated fixture");
    }
}

#[test]
fn small_export_is_v6_and_preserves_staged_index() {
    let fixture = Fixture::new(None);
    fs::write(fixture.child.join("file.txt"), b"staged\n").expect("staged edit");
    let repo = Repository::open(&fixture.child).expect("source");
    let mut index = repo.index().expect("index");
    index.add_path(Path::new("file.txt")).expect("stage edit");
    index.write().expect("persist staged index");
    let before = fs::read(repo.path().join("index")).expect("staged index bytes");
    fixture.change();
    let archive = fixture.success();
    assert_eq!(archive.manifest.version, 6);
    assert_eq!(
        archive.manifest.provenance["sourceRepoRoot"],
        fixture.child.to_string_lossy()
    );
    assert_eq!(archive.manifest.records.len(), 1);
    assert_eq!(
        archive.manifest.records[0].orig.as_deref(),
        Some(b"base\n".as_slice())
    );
    assert_eq!(
        archive.manifest.records[0].changed.as_deref(),
        Some(b"final\n".as_slice())
    );
    assert_eq!(
        fs::read(repo.path().join("index")).expect("preserved index"),
        before
    );
}

#[test]
fn indexed_checkout_preserves_binary_and_explicit_nontext_bytes() {
    let baseline = b"base\0\r\nbinary\n";
    let final_bytes = b"final\0\r\nbinary\n";
    for attributes in [
        "* text=auto eol=lf\n",
        "* text=auto eol=crlf\n",
        "* -text eol=lf\n",
    ] {
        let fixture = Fixture::new_with_baseline(Some(attributes), baseline);
        assert_eq!(
            fs::read(fixture.child.join("file.txt")).expect("native baseline checkout"),
            baseline
        );
        fs::write(fixture.child.join("file.txt"), final_bytes).expect("raw binary edit");
        let archive = fixture.success();
        let record = archive
            .manifest
            .records
            .iter()
            .find(|record| record.mapped_path == "file.txt")
            .expect("binary record");
        assert_eq!(
            record.orig.as_deref(),
            Some(baseline.as_slice()),
            "{attributes}"
        );
        assert_eq!(record.changed.as_deref(), Some(final_bytes.as_slice()));
        let restored = render_at(
            &fixture.origin,
            [
                "apply",
                "-f",
                fixture.archive().to_str().expect("archive path"),
            ],
        );
        assert_eq!(restored.exit_code, 0, "{}", restored.stdout);
        assert_eq!(
            fs::read(fixture.origin.join("file.txt")).expect("restored binary bytes"),
            final_bytes
        );
    }
}

#[test]
fn indexed_checkout_honors_forced_text_conversion_for_binary_blobs() {
    let fixture = Fixture::new_with_baseline(Some("* text eol=crlf\n"), b"base\0\n");
    let expected = b"base\0\r\n";
    let final_bytes = b"final\0\n";
    assert_eq!(
        fs::read(fixture.child.join("file.txt")).expect("forced text checkout"),
        expected
    );
    fs::write(fixture.child.join("file.txt"), final_bytes).expect("raw binary edit");
    let archive = fixture.success();
    let record = archive
        .manifest
        .records
        .iter()
        .find(|record| record.mapped_path == "file.txt")
        .expect("forced text record");
    assert_eq!(record.orig.as_deref(), Some(expected.as_slice()));
    assert_eq!(record.changed.as_deref(), Some(final_bytes.as_slice()));
}

#[test]
fn indexed_checkout_preserves_stored_crlf_when_checkout_output_is_lf() {
    let baseline = b"stored\r\n";
    let fixture = Fixture::new_with_baseline(None, baseline);
    Repository::open(&fixture.origin)
        .expect("origin")
        .config()
        .expect("configuration")
        .set_str("core.autocrlf", "input")
        .expect("LF checkout policy");
    let final_bytes = b"final\r\n";
    fs::write(fixture.child.join("file.txt"), final_bytes).expect("raw edit");
    let archive = fixture.success();
    let record = archive
        .manifest
        .records
        .iter()
        .find(|record| record.mapped_path == "file.txt")
        .expect("stored CRLF record");
    assert_eq!(record.orig.as_deref(), Some(baseline.as_slice()));
    assert_eq!(record.changed.as_deref(), Some(final_bytes.as_slice()));
}

#[test]
fn indexed_checkout_matches_full_buffer_native_automatic_classification() {
    // Native CRLF filtering allows one control byte per 128 printable bytes.
    // Both sides of that contract are measured beyond the blob detector's prefix.
    for controls in [72, 73] {
        let mut baseline = vec![b'x'; 72 * 128];
        baseline.push(b'\n');
        baseline.extend(std::iter::repeat_n(b'\x01', controls));
        let fixture = Fixture::new_with_baseline(Some("* text=auto eol=crlf\n"), &baseline);
        let expected = fs::read(fixture.child.join("file.txt")).expect("native checkout");
        let mut expected_native = vec![b'x'; 72 * 128];
        expected_native.extend_from_slice(if controls == 72 { b"\r\n" } else { b"\n" });
        expected_native.extend(std::iter::repeat_n(b'\x01', controls));
        assert_eq!(expected, expected_native, "{controls} control bytes");
        let mut final_bytes = baseline;
        final_bytes.extend_from_slice(b"changed\n");
        fs::write(fixture.child.join("file.txt"), &final_bytes).expect("raw edit");
        let archive = fixture.success();
        let record = archive
            .manifest
            .records
            .iter()
            .find(|record| record.mapped_path == "file.txt")
            .expect("automatic checkout record");
        assert_eq!(record.orig.as_deref(), Some(expected.as_slice()));
        assert_eq!(record.changed.as_deref(), Some(final_bytes.as_slice()));
    }
}

#[test]
fn indexed_checkout_honors_platform_default_for_explicit_text() {
    for attributes in ["* text\n", "* text=auto\n"] {
        let fixture = Fixture::new_with_baseline(Some(attributes), b"base\n");
        let expected = fs::read(fixture.child.join("file.txt")).expect("native default checkout");
        assert_eq!(
            expected,
            if cfg!(windows) {
                b"base\r\n".as_slice()
            } else {
                b"base\n"
            }
        );
        fixture.change();
        let archive = fixture.success();
        let record = archive
            .manifest
            .records
            .iter()
            .find(|record| record.mapped_path == "file.txt")
            .expect("explicit text record");
        assert_eq!(record.orig.as_deref(), Some(expected.as_slice()));
        assert_eq!(record.changed.as_deref(), Some(b"final\n".as_slice()));
    }
}

#[test]
fn no_net_changes_produces_a_valid_empty_backup() {
    let fixture = Fixture::new(None);
    let archive = fixture.success();
    assert_eq!(archive.manifest.records, Vec::new());
    assert_eq!(
        archive.manifest.provenance["sourceBase"],
        fixture.base.to_string()
    );
}

#[test]
fn existing_output_and_in_repository_outputs_are_preserved() {
    let fixture = Fixture::new(None);
    fixture.change();
    fs::write(fixture.archive(), b"existing backup").expect("existing output");
    let result = fixture.pack(&fixture.origin, "target", &fixture.archive());
    assert!(
        result.stdout.contains("already exists"),
        "{}",
        result.stdout
    );
    assert_eq!(
        fs::read(fixture.archive()).expect("retained backup"),
        b"existing backup"
    );
    let repo = Repository::open(&fixture.child).expect("source");
    for directory in [
        &fixture.origin,
        &fixture.child,
        repo.commondir(),
        repo.path(),
    ] {
        let result = fixture.pack(&fixture.origin, "target", &directory.join("backup.dpk"));
        assert!(
            result.stdout.contains("outside all source worktrees"),
            "{}",
            result.stdout
        );
    }
    assert_eq!(
        fs::read(fixture.child.join("file.txt")).expect("source bytes"),
        b"final\n"
    );
}

#[test]
fn selectors_reject_unknown_origin_current_and_stale_targets() {
    let fixture = Fixture::new(None);
    for (selector, error) in [
        ("unknown", "unknown sidequest"),
        (".", "current registered active sidequest"),
    ] {
        let result = fixture.pack(&fixture.origin, selector, &fixture.archive());
        assert!(result.stdout.contains(error), "{}", result.stdout);
    }
    fixture
        .registry(|entry| entry.path = fixture.root.join("missing").to_string_lossy().into_owned());
    fixture.rejection("repository discovery failed");
}

#[test]
fn unrelated_stale_entries_do_not_block_current_selection() {
    let fixture = Fixture::new(None);
    fixture.change();
    mutate_global_sidequests(&fixture.home, |registry| {
        let mut stale = registry.sidequests["target"].clone();
        stale.name = "stale".into();
        stale.path = fixture.root.join("missing").to_string_lossy().into_owned();
        registry.sidequests.insert(stale.name.clone(), stale);
    })
    .expect("unrelated stale registration");
    let result = fixture.pack(&fixture.child, ".", &fixture.archive());
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert_eq!(
        read_archive(&fixture.archive())
            .expect("current archive")
            .manifest
            .records[0]
            .mapped_path,
        "file.txt"
    );
}

#[test]
fn registry_resolution_uses_the_exact_recorded_profile_directory() {
    let fixture = Fixture::new(None);
    fixture.change();
    let profile = fixture.root.join("custom-profile");
    fs::create_dir(&profile).expect("custom recorded profile");
    fs::copy(
        fixture.home.join(".sd").join("sidequests.json"),
        profile.join("sidequests.json"),
    )
    .expect("recorded registry");
    fs::write(
        fixture.origin.join(".sd").join("config.json"),
        serde_json::to_vec(&json!({ "profileDir": profile })).expect("profile route"),
    )
    .expect("custom profile route");
    let archive = fixture.success();
    assert_eq!(
        archive.manifest.records[0].changed.as_deref(),
        Some(b"final\n".as_slice())
    );
}

#[test]
fn invalid_provenance_has_no_head_fallback() {
    for case in [
        "identity",
        "base",
        "origin",
        "short-origin",
        "stream",
        "worktree",
    ] {
        let fixture = Fixture::new(None);
        fixture.change();
        fixture.registry(|entry| match case {
            "identity" => entry.repo_identity = Some("repo:other".into()),
            "base" => entry.base_sha = "0000000000000000000000000000000000000000".into(),
            "origin" => entry.origin_ref = "refs/heads/missing".into(),
            "short-origin" => entry.origin_ref = "HEAD".into(),
            "stream" => entry.stream = "missing".into(),
            "worktree" => entry.wt_name = "missing".into(),
            _ => unreachable!(),
        });
        let result = fixture.pack(&fixture.origin, "target", &fixture.archive());
        assert_ne!(result.exit_code, 0, "{case}: {}", result.stdout);
        assert_eq!(
            fs::read(fixture.child.join("file.txt")).expect("retained source"),
            b"final\n"
        );
        assert_eq!(
            fs::read(fixture.output.join("sentinel")).expect("retained output"),
            b"retain"
        );
    }
}

#[test]
fn copied_identity_cannot_bind_an_origin_from_another_git_store() {
    let fixture = Fixture::new(None);
    let foreign = Fixture::new(None);
    fixture.change();
    let source = readonly_workspace(&fixture.origin).expect("source origin");
    let other = readonly_workspace(&foreign.origin).expect("foreign origin");
    let source_paths = crate::workspace_paths::WorkspacePaths::new(source.store.workspace_root());
    let other_paths = crate::workspace_paths::WorkspacePaths::new(other.store.workspace_root());
    fs::copy(source_paths.repo_id_path(), other_paths.repo_id_path())
        .expect("copied adoption identity");
    fixture.registry(|entry| entry.repo_root = foreign.origin.to_string_lossy().into_owned());
    fixture.rejection("registration does not match");
}

#[test]
fn registered_paths_must_name_worktree_roots_not_descendants() {
    let fixture = Fixture::new(None);
    fixture.change();
    let nested = fixture.child.join("nested");
    fs::create_dir(&nested).expect("child subdirectory");
    fixture.registry(|entry| entry.path = nested.to_string_lossy().into_owned());
    fixture.rejection("registration does not match");
}

#[test]
fn unrelated_origin_and_diverged_stream_tips_are_rejected() {
    let fixture = Fixture::new(None);
    fixture.change();
    let repo = Repository::open(&fixture.origin).expect("origin");
    let tree = repo
        .find_commit(fixture.base)
        .expect("base")
        .tree()
        .expect("tree");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid").expect("signature");
    let unrelated = repo
        .commit(None, &signature, &signature, "unrelated", &tree, &[])
        .expect("independent root");
    repo.reference("refs/heads/main", unrelated, true, "fixture")
        .expect("unrelated origin");
    fixture.rejection("recorded base is not an ancestor");
    repo.reference("refs/heads/main", fixture.base, true, "fixture")
        .expect("restore origin");
    repo.reference("refs/sd/streams/target", unrelated, true, "fixture")
        .expect("diverged stream");
    fixture.rejection("HEAD does not match");
}

#[test]
fn ambiguous_merge_bases_are_rejected_instead_of_selecting_one() {
    let fixture = Fixture::new(None);
    fixture.change();
    let repo = Repository::open(&fixture.child).expect("source");
    let base = repo.find_commit(fixture.base).expect("base");
    let tree = base.tree().expect("base tree");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid").expect("signature");
    let left = repo
        .commit(None, &signature, &signature, "left", &tree, &[&base])
        .expect("left");
    let right = repo
        .commit(None, &signature, &signature, "right", &tree, &[&base])
        .expect("right");
    let left = repo.find_commit(left).expect("left commit");
    let right = repo.find_commit(right).expect("right commit");
    let head = repo
        .commit(
            None,
            &signature,
            &signature,
            "left merge",
            &tree,
            &[&left, &right],
        )
        .expect("sidequest merge");
    let origin = repo
        .commit(
            None,
            &signature,
            &signature,
            "right merge",
            &tree,
            &[&right, &left],
        )
        .expect("origin merge");
    repo.set_head_detached(head).expect("source HEAD");
    repo.reference("refs/sd/streams/target", head, true, "fixture")
        .expect("stream tip");
    repo.reference("refs/heads/main", origin, true, "fixture")
        .expect("origin tip");
    assert_eq!(repo.merge_bases(head, origin).expect("best bases").len(), 2);
    fixture.rejection("unambiguous merge base");
}

#[test]
fn unfinished_git_operation_is_rejected_without_recovery() {
    let fixture = Fixture::new(None);
    fixture.change();
    let repo = Repository::open(&fixture.child).expect("source");
    fs::write(
        repo.path().join("MERGE_HEAD"),
        format!("{}\n", fixture.base),
    )
    .expect("merge marker");
    fixture.rejection("unfinished Git operation");
    assert_eq!(
        fs::read_to_string(repo.path().join("MERGE_HEAD")).expect("preserved operation"),
        format!("{}\n", fixture.base)
    );
}

#[test]
fn conflicted_index_and_incomplete_workspace_transactions_are_preserved() {
    let fixture = Fixture::new(None);
    let repo = Repository::open(&fixture.child).expect("source");
    let mut index = repo.index().expect("index");
    let mut entries = Vec::new();
    for stage in 1..=3 {
        let mut entry = index.get_path(Path::new("file.txt"), 0).expect("entry");
        entry.flags = (entry.flags & !0x3000) | (stage << 12);
        entry.id = repo
            .blob(format!("stage {stage}\n").as_bytes())
            .expect("conflict blob");
        entries.push(entry);
    }
    index
        .remove_path(Path::new("file.txt"))
        .expect("remove stage zero");
    for entry in entries {
        index.add(&entry).expect("conflict stage");
    }
    index.write().expect("conflicted index");
    assert!(index.has_conflicts());
    fixture.rejection("unresolved conflicts");
    let context = readonly_workspace(&fixture.child).expect("read-only source context");
    let journal = context.store.unsubmit_transaction_path();
    fs::write(&journal, b"invalid unfinished transaction").expect("unfinished journal");
    let result = fixture.pack(&fixture.origin, "target", &fixture.archive());
    assert!(
        result
            .stdout
            .contains("unsubmit recovery evidence is invalid"),
        "{}",
        result.stdout
    );
    assert_eq!(
        fs::read(&journal).expect("preserved journal"),
        b"invalid unfinished transaction"
    );
}

#[test]
fn nonempty_split_chunk_ownership_is_preserved_exactly() {
    let fixture = Fixture::new(None);
    let middle: String = (0..12).map(|line| format!("context {line}\n")).collect();
    let head = format!("base\n{middle}last\n");
    fs::write(fixture.child.join("file.txt"), &head).expect("multiregion HEAD");
    for args in [
        vec!["assign", "-c", "default", "file.txt"],
        vec!["submit", "-c", "default", "-d", "chunk baseline"],
        vec!["change", "second"],
    ] {
        let result = render_at(&fixture.child, args);
        assert_eq!(result.exit_code, 0, "{}", result.stdout);
    }
    let final_bytes = format!("FIRST\n{middle}LAST\n");
    fs::write(fixture.child.join("file.txt"), &final_bytes).expect("two changed regions");
    let result = render_at(&fixture.child, ["assign", "-c", "default", "file.txt"]);
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    let context = readonly_workspace(&fixture.child).expect("source context");
    let mut pending = context.store.read("fixture").expect("pending state");
    pending.chunk_ownership = Some(BTreeMap::from([(
        fixture
            .child
            .join("file.txt")
            .to_string_lossy()
            .into_owned(),
        vec![
            crate::sidecar::ChunkAssignment {
                head_start: 0,
                head_lines: 1,
                cl: "default".into(),
                sig: None,
            },
            crate::sidecar::ChunkAssignment {
                head_start: 13,
                head_lines: 1,
                cl: "second".into(),
                sig: None,
            },
        ],
    )]));
    let opened = pending.changelists["default"].files[0].clone();
    pending
        .changelists
        .get_mut("second")
        .expect("second CL")
        .files
        .push(opened);
    let before = serde_json::to_vec(&pending).expect("split ownership JSON");
    fs::write(context.store.pending_path(), &before).expect("record split ownership fixture");
    let archive = fixture.success();
    assert_eq!(
        archive.manifest.records[0].changed.as_deref(),
        Some(final_bytes.as_bytes())
    );
    assert_eq!(
        fs::read(context.store.pending_path()).expect("preserved ownership"),
        before
    );
    let after = context
        .store
        .read("fixture")
        .expect("read preserved split state");
    assert_eq!(after.chunk_ownership, pending.chunk_ownership);
}

#[test]
fn changed_paths_types_modes_and_special_files_fail_explicitly() {
    for case in ["unicode", "binary", "mode", "symlink", "directory"] {
        let fixture = Fixture::new(None);
        match case {
            "unicode" => {
                fs::write(fixture.child.join("caf\u{e9}.txt"), b"new\n").expect("Unicode path")
            }
            "binary" => {
                fs::write(fixture.child.join("file.txt"), b"\0binary").expect("type change")
            }
            "directory" => {
                fs::remove_file(fixture.child.join("file.txt")).expect("remove file");
                fs::create_dir(fixture.child.join("file.txt")).expect("replacement directory");
            }
            "mode" | "symlink" => {
                let repo = Repository::open(&fixture.child).expect("source");
                let mut index = repo.index().expect("index");
                let mut entry = index.get_path(Path::new("file.txt"), 0).expect("entry");
                entry.mode = if case == "mode" { 0o100755 } else { 0o120000 };
                if case == "symlink" {
                    entry.flags |= 0x4000;
                    entry.flags_extended |= 0x4000;
                }
                index.add(&entry).expect("special index mode");
                index.write().expect("persist mode");
                if case == "symlink" {
                    fs::remove_file(fixture.child.join("file.txt")).expect("missing special path");
                }
                #[cfg(unix)]
                if case == "mode" {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(
                        fixture.child.join("file.txt"),
                        fs::Permissions::from_mode(0o755),
                    )
                    .expect("execute bit");
                }
            }
            _ => unreachable!(),
        }
        let expected = match case {
            "unicode" => "cannot represent sidequest path",
            "binary" => "text/binary type change",
            "directory" => "file/directory replacement",
            _ => "mode or special-file changes",
        };
        fixture.rejection(expected);
    }
}

#[test]
fn unmaterialized_skip_worktree_paths_are_not_deletions() {
    let fixture = Fixture::new(None);
    let repo = Repository::open(&fixture.child).expect("source");
    let mut index = repo.index().expect("index");
    let mut entry = index
        .get_path(Path::new("sparse.txt"), 0)
        .expect("sparse entry");
    entry.flags |= 0x4000;
    entry.flags_extended |= 0x4000;
    index.add(&entry).expect("skip worktree");
    index.write().expect("sparse index");
    fs::remove_file(fixture.child.join("sparse.txt")).expect("unmaterialized path");
    let before = fs::read(repo.path().join("index")).expect("sparse index bytes");
    fixture.change();
    let archive = fixture.success();
    let paths: Vec<_> = archive
        .manifest
        .records
        .iter()
        .map(|record| record.mapped_path.as_str())
        .collect();
    assert_eq!(paths, ["file.txt"]);
    assert_eq!(
        fs::read(repo.path().join("index")).expect("preserved sparse index"),
        before
    );
}

#[test]
fn base_attributes_and_exact_raw_final_bytes_survive_restore() {
    let fixture = Fixture::new(Some("file.txt text eol=crlf\n"));
    fs::write(
        fixture.child.join(".gitattributes"),
        b"file.txt text eol=lf\n",
    )
    .expect("pending LF policy");
    fixture.change();
    let archive = fixture.success();
    let record = archive
        .manifest
        .records
        .iter()
        .find(|record| record.mapped_path == "file.txt")
        .expect("text record");
    assert_eq!(record.orig.as_deref(), Some(b"base\r\n".as_slice()));
    assert_eq!(record.changed.as_deref(), Some(b"final\n".as_slice()));
    let restored = fixture.root.join("restore");
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.disable_filters(true);
    let repo = git2::build::RepoBuilder::new()
        .with_checkout(checkout)
        .clone(fixture.origin.to_str().expect("origin"), &restored)
        .expect("clone base");
    repo.config()
        .expect("config")
        .set_bool("core.autocrlf", false)
        .expect("restore policy");
    fs::write(restored.join("file.txt"), b"base\r\n").expect("exact base checkout");
    workspace_init::initialize(&restored, "restore").expect("adopt restore");
    let result = render_at(
        &restored,
        ["apply", fixture.archive().to_str().expect("archive")],
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert_eq!(
        fs::read(restored.join("file.txt")).expect("restored raw bytes"),
        b"final\n"
    );
    assert_eq!(
        fs::read(restored.join(".gitattributes")).expect("restored attributes"),
        b"file.txt text eol=lf\n"
    );
}

#[test]
fn sparse_paths_with_pending_attribute_changes_fail_explicitly() {
    let fixture = Fixture::new(Some("file.txt text eol=crlf\n"));
    let repo = Repository::open(&fixture.child).expect("source");
    let mut index = repo.index().expect("index");
    let mut entry = index
        .get_path(Path::new("sparse.txt"), 0)
        .expect("sparse entry");
    entry.flags |= 0x4000;
    entry.flags_extended |= 0x4000;
    index.add(&entry).expect("skip worktree");
    index.write().expect("sparse index");
    fs::remove_file(fixture.child.join("sparse.txt")).expect("unmaterialized path");
    fs::write(fixture.child.join(".gitattributes"), b"* text eol=lf\n")
        .expect("pending attributes");
    fixture.rejection("unmaterialized sparse files with pending attribute changes");
}

#[test]
fn case_collisions_include_unchanged_paths() {
    let capture = Capture {
        base: Oid::ZERO_SHA1,
        head: Oid::ZERO_SHA1,
        origin: Oid::ZERO_SHA1,
        refs: BTreeMap::new(),
        controls: BTreeMap::new(),
        config: Vec::new(),
        original: BTreeMap::from([(
            "file.txt".into(),
            Image {
                mode: 0o100644,
                bytes: Some(b"base\n".to_vec()),
            },
        )]),
        final_state: BTreeMap::from([
            (
                "file.txt".into(),
                Image {
                    mode: 0o100644,
                    bytes: Some(b"base\n".to_vec()),
                },
            ),
            (
                "FILE.txt".into(),
                Image {
                    mode: 0o100644,
                    bytes: Some(b"new\n".to_vec()),
                },
            ),
        ]),
    };
    let result = records(&capture).expect_err("colliding final paths");
    assert!(result.to_string().contains("case-colliding"));
}

#[cfg(unix)]
#[test]
fn removing_the_execute_bit_is_a_mode_change() {
    let capture = Capture {
        base: Oid::ZERO_SHA1,
        head: Oid::ZERO_SHA1,
        origin: Oid::ZERO_SHA1,
        refs: BTreeMap::new(),
        controls: BTreeMap::new(),
        config: Vec::new(),
        original: BTreeMap::from([(
            "file.txt".into(),
            Image {
                mode: 0o100755,
                bytes: Some(b"base\n".to_vec()),
            },
        )]),
        final_state: BTreeMap::from([(
            "file.txt".into(),
            Image {
                mode: 0o100644,
                bytes: Some(b"base\n".to_vec()),
            },
        )]),
    };
    assert!(records(&capture)
        .expect_err("execute-bit removal")
        .to_string()
        .contains("mode or special-file changes"));
}

#[test]
fn deterministic_source_races_are_detected_and_output_race_preserves_the_winner() {
    for case in ["file", "index", "pending", "ref", "registry", "output"] {
        let fixture = Fixture::new(None);
        fixture.change();
        let result = run_with_check(&fixture.origin, "target", &fixture.archive(), || {
            match case {
                "file" => fs::write(fixture.child.join("file.txt"), b"concurrent edit\n")
                    .expect("file race"),
                "pending" => {
                    let context = readonly_workspace(&fixture.child).expect("source");
                    fs::write(context.store.pending_path(), b"concurrent pending")
                        .expect("pending race");
                }
                "index" => {
                    let repo = Repository::open(&fixture.child).expect("source");
                    let mut index = repo.index().expect("index");
                    let mut entry = index.get_path(Path::new("file.txt"), 0).expect("entry");
                    entry.mode = 0o100755;
                    index.add(&entry).expect("index race");
                    index.write().expect("persist race");
                }
                "ref" => {
                    Repository::open(&fixture.child)
                        .expect("source")
                        .reference("refs/sd/race", fixture.base, true, "race")
                        .expect("ref race");
                }
                "registry" => fixture.registry(|entry| {
                    entry.metadata = Some(BTreeMap::from([("race".into(), "changed".into())]))
                }),
                "output" => {
                    fs::write(fixture.archive(), b"concurrent backup").expect("output race")
                }
                _ => unreachable!(),
            }
            Ok(())
        })
        .expect_err("race must fail");
        let error = result.to_string();
        assert!(
            error.contains(if case == "output" {
                "already exists"
            } else {
                "changed during capture"
            }),
            "{case}: {error}"
        );
        assert_eq!(
            fs::read(fixture.output.join("sentinel")).expect("retained output"),
            b"retain"
        );
        if case == "output" {
            assert_eq!(
                fs::read(fixture.archive()).expect("race winner"),
                b"concurrent backup"
            );
        }
    }
}

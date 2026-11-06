use super::*;
use crate::sidequest_registry::mutate_global_sidequests;
use crate::test_support::Required;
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
    assert_eq!(public_apply_bytes(&fixture), b"final\0\r\n");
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
    assert_eq!(public_apply_bytes(&fixture), final_bytes);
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
        expected_native.extend_from_slice(if controls == 72 {
            b"changed\r\n"
        } else {
            b"changed\n"
        });
        assert_eq!(public_apply_bytes(&fixture), expected_native);
    }
}

fn public_apply_bytes(fixture: &Fixture) -> Vec<u8> {
    let result = render_at(
        &fixture.origin,
        [
            "apply",
            "-f",
            fixture.archive().to_str().required("archive path"),
        ],
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    fs::read(fixture.origin.join("file.txt")).required("public checkout bytes")
}

#[test]
fn public_apply_preserves_automatic_existing_crlf() {
    let fixture = Fixture::new_with_baseline(Some("* text=auto eol=crlf\n"), b"base\r\nmixed\n");
    let changed = b"final\r\nmixed\n";
    fs::write(fixture.child.join("file.txt"), changed).required("mixed CRLF edit");
    let archive = fixture.success();
    let record = archive
        .manifest
        .records
        .iter()
        .find(|record| record.mapped_path == "file.txt")
        .required("mixed record");
    assert_eq!(record.changed.as_deref(), Some(changed.as_slice()));
    assert_eq!(public_apply_bytes(&fixture), changed);
}

#[test]
fn public_apply_checkout_errors_preserve_recipient_state() {
    for (attributes, payload, diagnostic) in [
        (
            "file.txt text eol=lf working-tree-encoding=UTF-16LE\n",
            b"final\0\xff".as_slice(),
            "blob is not valid UTF-8",
        ),
        (
            "file.txt filter=owned\n",
            b"final\0\n".as_slice(),
            "no filter command is configured",
        ),
    ] {
        let fixture = Fixture::new_with_baseline(None, b"base\0\n");
        fs::write(fixture.origin.join(".gitattributes"), attributes)
            .required("recipient attributes");
        let repository = Repository::open(&fixture.origin).required("recipient repository");
        repository
            .config()
            .required("config")
            .set_bool("filter.owned.required", true)
            .required("required driver");
        let record = DpkRecord::new(
            0,
            DpkAction::Edit,
            DpkFileType::Binary,
            "//depot/file.txt".to_owned(),
            1,
            "//depot/file.txt".to_owned(),
            Some(b"base\0\n".to_vec()),
            Some(payload.to_vec()),
            None,
        );
        let manifest = DpkManifest::new(
            "owned",
            "marcusm",
            "owned",
            1_700_000_032,
            Vec::new(),
            vec![record],
        );
        fs::write(
            fixture.archive(),
            encode_archive(&manifest).required("archive encoding"),
        )
        .required("controlled archive");
        let assigned = render_at(
            &fixture.origin,
            ["assign", "-c", "default", ".gitattributes"],
        );
        assert_eq!(assigned.exit_code, 0, "{}", assigned.stdout);
        let context = readonly_workspace(&fixture.origin).required("recipient context");
        let pending = read_optional(&context.store.pending_path()).required("pending snapshot");
        let protected = [
            repository.path().join("HEAD"),
            repository.path().join("index"),
            repository.path().join("config"),
            fixture.origin.join("file.txt"),
            fixture.origin.join("sparse.txt"),
            fixture.origin.join(".gitattributes"),
        ]
        .map(|path| {
            let bytes = fs::read(&path).required("protected snapshot");
            (path, bytes)
        });
        let result = render_at(
            &fixture.origin,
            [
                "apply",
                "-f",
                fixture.archive().to_str().required("archive"),
            ],
        );
        assert_eq!(result.exit_code, 1, "{}", result.stdout);
        assert!(result.stdout.contains(diagnostic), "{}", result.stdout);
        for (path, bytes) in protected {
            assert_eq!(fs::read(path).required("protected state"), bytes);
        }
        assert_eq!(
            read_optional(&context.store.pending_path()).required("preserved pending"),
            pending
        );
    }
}

#[test]
fn public_apply_encodes_preserved_bytes_before_one_smudge() {
    for label in ["UTF-16LE", "UTF-16BE", "UTF-16"] {
        let fixture = Fixture::new_with_baseline(None, b"base\0\n");
        let changed = b"final\0\r\n";
        fs::write(
            fixture.origin.join(".gitattributes"),
            format!("file.txt -text eol=lf working-tree-encoding={label} filter=owned\n"),
        )
        .required("recipient attributes");
        let repository = Repository::open(&fixture.origin).required("recipient repository");
        let helper = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("checkout_filter_fixture.mjs");
        let mut config = repository.config().required("config");
        config
            .set_str(
                "filter.owned.smudge",
                &format!("node \"{}\" smudge", helper.display()),
            )
            .required("smudge driver");
        config
            .set_bool("filter.owned.required", true)
            .required("required driver");
        let record = DpkRecord::new(
            0,
            DpkAction::Edit,
            DpkFileType::Binary,
            "//depot/file.txt".to_owned(),
            1,
            "//depot/file.txt".to_owned(),
            Some(b"base\0\n".to_vec()),
            Some(changed.to_vec()),
            None,
        );
        let manifest = DpkManifest::new(
            "owned",
            "marcusm",
            "owned",
            1_700_000_032,
            Vec::new(),
            vec![record],
        );
        fs::write(
            fixture.archive(),
            encode_archive(&manifest).required("archive encoding"),
        )
        .required("canonical archive");
        let archive = read_archive(&fixture.archive()).required("archive bytes");
        assert_eq!(
            archive.manifest.records[0].changed.as_deref(),
            Some(changed.as_slice())
        );
        let mut expected = b"WORK:".to_vec();
        if label == "UTF-16" {
            expected.extend_from_slice(&[0xfe, 0xff]);
        }
        for unit in "final\0\r\n".encode_utf16() {
            expected.extend(if label == "UTF-16LE" {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            });
        }
        assert_eq!(public_apply_bytes(&fixture), expected);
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
fn restore_base_attributes_recipient_state_and_public_assignment() {
    let fixture = Fixture::new(Some("file.txt text eol=crlf\n"));
    fs::write(
        fixture.child.join(".gitattributes"),
        b"file.txt text eol=lf\n",
    )
    .required("pending LF policy");
    fixture.change();
    let archive = fixture.success();
    let restored = fixture.root.join("qualified-restore");
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.disable_filters(true);
    let repo = git2::build::RepoBuilder::new()
        .with_checkout(checkout)
        .clone(fixture.origin.to_str().required("origin"), &restored)
        .required("clone base");
    repo.config()
        .required("config")
        .set_bool("core.autocrlf", false)
        .required("restore policy");
    fs::write(restored.join("file.txt"), b"base\r\n").required("exact base checkout");
    workspace_init::initialize(&restored, "restore").required("adopt restore");
    let context = readonly_workspace(&restored).required("recipient");
    let index = repo.index().required("index");
    let entry = index.get_path(Path::new("file.txt"), 0).required("entry");
    let head = repo.head().required("head").peel_to_tree().required("tree");
    let blob = repo
        .find_blob(
            head.get_path(Path::new("file.txt"))
                .required("head file")
                .id(),
        )
        .required("head blob");
    let pending = read_optional(&context.store.pending_path()).required("initial pending");
    let control = fs::read(repo.path().join("index")).required("initial index");
    let empty = fixture.home.join("empty.gitconfig");
    fs::write(&empty, b"").required("isolated native configuration");
    let native = std::process::Command::new("git")
        .args(["status", "--porcelain=v1", "--untracked-files=no"])
        .current_dir(&restored)
        .env("GIT_CONFIG_GLOBAL", &empty)
        .env("GIT_CONFIG_SYSTEM", &empty)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .required("native recipient status");
    assert!(native.status.success(), "{native:?}");
    let raw = repo
        .status_file(Path::new("file.txt"))
        .required("raw status");
    let canonical = context
        .repository
        .clean_worktree_form("file.txt", b"base\r\n")
        .required("canonical recipient bytes");
    let public = render_at(&restored, ["opened"]);
    let mut native_controls = Vec::new();
    for args in [
        vec!["check-attr", "--all", "--", "file.txt"],
        vec!["hash-object", "--path=file.txt", "file.txt"],
        vec!["diff", "--no-ext-diff", "--", "file.txt"],
        vec!["ls-files", "--stage", "--debug"],
        vec!["config", "--list", "--show-origin"],
    ] {
        let output = std::process::Command::new("git")
            .args(&args)
            .current_dir(&restored)
            .env("GIT_CONFIG_GLOBAL", &empty)
            .env("GIT_CONFIG_SYSTEM", &empty)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .output()
            .required("native state control");
        assert!(output.status.success(), "{output:?}");
        native_controls.push(json!({
            "args": args,
            "stdout": String::from_utf8(output.stdout).required("native UTF8"),
            "stderr": String::from_utf8(output.stderr).required("native UTF8"),
        }));
    }
    let frozen_path = fixture.root.join("frozen-restore");
    let mut frozen_checkout = git2::build::CheckoutBuilder::new();
    frozen_checkout.disable_filters(true);
    let frozen_repo = git2::build::RepoBuilder::new()
        .with_checkout(frozen_checkout)
        .clone(fixture.origin.to_str().required("origin"), &frozen_path)
        .required("clone frozen base");
    frozen_repo
        .config()
        .required("frozen config")
        .set_bool("core.autocrlf", false)
        .required("frozen restore policy");
    fs::write(frozen_path.join("file.txt"), b"base\r\n").required("frozen exact base");
    let frozen_cli = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("typescript-oracle")
        .join("ab5b5bff3dd7531804f720e3f0cbf579a425d67d")
        .join("dist")
        .join("bundle")
        .join("cli.js");
    let mut frozen_controls = Vec::new();
    for args in [
        vec!["init"],
        vec!["opened"],
        vec!["apply", fixture.archive().to_str().required("archive")],
    ] {
        let output = std::process::Command::new("node")
            .arg(&frozen_cli)
            .args(&args)
            .current_dir(&frozen_path)
            .env("HOME", &fixture.home)
            .env("USERPROFILE", &fixture.home)
            .env("LOCALAPPDATA", &fixture.home)
            .env("GIT_CONFIG_GLOBAL", &empty)
            .env("GIT_CONFIG_SYSTEM", &empty)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("NODE_OPTIONS")
            .env_remove("NODE_PATH")
            .output()
            .required("frozen public protocol");
        frozen_controls.push(json!({
            "args": args,
            "exit": output.status.code(),
            "stdout": String::from_utf8(output.stdout).required("frozen UTF8"),
            "stderr": String::from_utf8(output.stderr).required("frozen UTF8"),
        }));
    }
    assert_eq!(canonical, blob.content());
    assert_eq!(
        repo.find_blob(entry.id).required("index blob").content(),
        canonical
    );
    assert_eq!(native_controls[1]["stdout"], format!("{}\n", entry.id));
    assert_eq!(native_controls[2]["stdout"], "");
    assert_eq!(public.exit_code, 0, "{}", public.stdout);
    assert_eq!(
        serde_json::from_str::<Value>(&public.stdout).required("opened JSON")["data"],
        json!({"changelists": [], "conflicts": [], "diagnostics": []})
    );
    assert_eq!(
        read_optional(&context.store.pending_path()).required("pending"),
        pending
    );
    assert_eq!(
        fs::read(repo.path().join("index")).required("index"),
        control
    );
    assert_eq!(frozen_controls[0]["exit"], 0);
    assert_eq!(frozen_controls[1]["exit"], 0);
    assert_eq!(frozen_controls[2]["exit"], 1);
    let frozen_apply: Value = serde_json::from_str(
        frozen_controls[2]["stdout"]
            .as_str()
            .required("frozen output"),
    )
    .required("frozen apply JSON");
    assert!(
        frozen_apply["error"]
            .as_str()
            .required("frozen refusal")
            .contains("base revision mismatch"),
        "{frozen_apply}"
    );
    assert_eq!(
        fs::read(frozen_path.join("file.txt")).required("frozen raw"),
        b"base\r\n"
    );
    assert_eq!(
        archive
            .manifest
            .records
            .iter()
            .map(|r| r.mapped_path.as_str())
            .collect::<Vec<_>>(),
        [".gitattributes", "file.txt"]
    );
    assert!(raw.contains(Status::WT_MODIFIED));
    let result = render_at(
        &restored,
        ["apply", fixture.archive().to_str().required("archive")],
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert_eq!(
        fs::read(restored.join("file.txt")).required("raw final"),
        b"final\n"
    );
    assert_eq!(
        fs::read(restored.join(".gitattributes")).required("final policy"),
        b"file.txt text eol=lf\n"
    );
}

#[test]
fn restore_preimage_forms_use_base_attributes_before_archive_changes() {
    for case in [
        "checkout",
        "canonical",
        "archive-epoch",
        "current-epoch",
        "wrong-content",
    ] {
        let base_attributes = if matches!(case, "archive-epoch" | "current-epoch") {
            "file.txt text eol=lf\n"
        } else {
            "file.txt text eol=crlf\n"
        };
        let fixture = Fixture::new(Some(base_attributes));
        fs::write(
            fixture.child.join(".gitattributes"),
            b"file.txt text eol=lf\n",
        )
        .required("pending attribute record");
        fixture.change();
        fs::write(fixture.child.join("sparse.txt"), b"second final\n").required("second payload");
        let mut archive = fixture.success();
        archive.manifest.provenance.clear();
        let record = archive
            .manifest
            .records
            .iter_mut()
            .find(|record| record.mapped_path == "file.txt")
            .required("payload record");
        record.orig = Some(match case {
            "canonical" => b"base\n".to_vec(),
            "wrong-content" => b"wrong\r\n".to_vec(),
            _ => b"base\r\n".to_vec(),
        });
        if case == "archive-epoch" {
            archive.manifest.records.insert(
                0,
                DpkRecord::new(
                    0,
                    DpkAction::Edit,
                    DpkFileType::Text,
                    "//depot/.gitattributes",
                    1,
                    "//depot/.gitattributes",
                    Some(base_attributes.as_bytes().to_vec()),
                    Some(b"file.txt text eol=crlf\n".to_vec()),
                    None,
                ),
            );
        }
        for (sequence, record) in archive.manifest.records.iter_mut().enumerate() {
            record.seqno = u32::try_from(sequence).required("fixture sequence");
        }
        fs::write(
            fixture.archive(),
            encode_archive(&archive.manifest).required("archive encoding"),
        )
        .required("controlled archive");
        let restored = fixture.root.join("preimage-restore");
        let mut checkout = git2::build::CheckoutBuilder::new();
        checkout.disable_filters(true);
        let repo = git2::build::RepoBuilder::new()
            .with_checkout(checkout)
            .clone(fixture.origin.to_str().required("origin"), &restored)
            .required("clone recipient");
        repo.config()
            .required("config")
            .set_bool("core.autocrlf", false)
            .required("recipient configuration");
        let base = if base_attributes.contains("eol=crlf") {
            b"base\r\n".as_slice()
        } else {
            b"base\n".as_slice()
        };
        fs::write(restored.join("file.txt"), base).required("recipient checkout");
        assert_eq!(
            fs::read(restored.join("sparse.txt")).required("second base"),
            b"sparse base\n"
        );
        workspace_init::initialize(&restored, "restore").required("adopt recipient");
        if case == "current-epoch" {
            fs::write(restored.join(".gitattributes"), b"file.txt text eol=crlf\n")
                .required("current attribute override");
            let assigned = render_at(&restored, ["assign", "-c", "attributes", ".gitattributes"]);
            assert_eq!(assigned.exit_code, 0, "{}", assigned.stdout);
        }
        let opened = render_at(&restored, ["opened"]);
        assert_eq!(opened.exit_code, 0, "{}", opened.stdout);
        let context = readonly_workspace(&restored).required("recipient context");
        context
            .store
            .with_pending_lock("fixture", |_| Ok(()))
            .required("establish pending control");
        let pending = read_optional(&context.store.pending_path()).required("pending snapshot");
        let protected = [
            repo.path().join("index"),
            repo.path().join("HEAD"),
            repo.path().join("config"),
            restored.join("file.txt"),
            restored.join("sparse.txt"),
            restored.join(".gitattributes"),
        ]
        .map(|path| {
            let bytes = fs::read(&path).required("protected bytes");
            (path, bytes)
        });
        let result = render_at(
            &restored,
            ["apply", fixture.archive().to_str().required("archive")],
        );
        if matches!(case, "checkout" | "canonical") {
            assert_eq!(result.exit_code, 0, "{case}: {}", result.stdout);
            assert_eq!(
                fs::read(restored.join("file.txt")).required("final file"),
                b"final\n"
            );
            assert_eq!(
                fs::read(restored.join("sparse.txt")).required("second final"),
                b"second final\n"
            );
            assert_eq!(
                fs::read(restored.join(".gitattributes")).required("final attributes"),
                b"file.txt text eol=lf\n"
            );
            let pending = context.store.read("verified").required("applied ownership");
            let paths = pending
                .changelists
                .values()
                .flat_map(|cl| cl.files.iter())
                .map(|file| file.workspace_path.as_str())
                .collect::<BTreeSet<_>>();
            assert_eq!(
                paths,
                BTreeSet::from([".gitattributes", "file.txt", "sparse.txt"])
            );
        } else {
            assert_eq!(result.exit_code, 1, "{case}: {}", result.stdout);
            assert!(
                result.stdout.contains("base revision mismatch"),
                "{case}: {}",
                result.stdout
            );
            for (path, bytes) in protected {
                assert_eq!(fs::read(path).required("preserved state"), bytes, "{case}");
            }
            assert_eq!(
                read_optional(&context.store.pending_path()).required("preserved pending"),
                pending,
                "{case}"
            );
        }
    }
}

#[test]
fn restore_recovers_staged_index_and_preserves_real_pending_refusals() {
    for case in ["dirty", "opened", "staged", "conflict"] {
        let fixture = Fixture::new(Some("file.txt text eol=crlf\n"));
        fixture.change();
        let archive = fixture.success();
        assert_eq!(archive.manifest.records.len(), 1);
        let restored = fixture.root.join("protected-restore");
        let mut checkout = git2::build::CheckoutBuilder::new();
        checkout.disable_filters(true);
        let repo = git2::build::RepoBuilder::new()
            .with_checkout(checkout)
            .clone(fixture.origin.to_str().required("origin"), &restored)
            .required("clone recipient");
        repo.config()
            .required("config")
            .set_bool("core.autocrlf", false)
            .required("recipient configuration");
        fs::write(restored.join("file.txt"), b"base\r\n").required("base checkout");
        assert_eq!(
            fs::read(restored.join("sparse.txt")).required("second base"),
            b"sparse base\n"
        );
        workspace_init::initialize(&restored, "restore").required("adopt recipient");
        if matches!(case, "dirty" | "opened") {
            fs::write(restored.join("file.txt"), b"local change\r\n").required("local edit");
            let assigned = render_at(&restored, ["assign", "-c", "owned", "file.txt"]);
            assert_eq!(assigned.exit_code, 0, "{case}: {}", assigned.stdout);
            if case == "opened" {
                fs::write(restored.join("file.txt"), b"base\r\n")
                    .required("clean explicitly opened file");
            }
        } else {
            let mut index = repo.index().required("index");
            let mut entry = index.get_path(Path::new("file.txt"), 0).required("entry");
            entry.id = repo.blob(b"staged content\n").required("staged blob");
            if case == "conflict" {
                index
                    .remove_path(Path::new("file.txt"))
                    .required("remove stage zero");
                for stage in [1, 2, 3] {
                    entry.flags = (entry.flags & !0x3000) | (stage << 12);
                    index.add(&entry).required("conflict stage");
                }
            } else {
                index.add(&entry).required("staged entry");
                fs::write(restored.join("file.txt"), b"staged content\r\n")
                    .required("worktree matches staged content");
            }
            index.write().required("persist index");
        }
        let opened = render_at(&restored, ["opened"]);
        assert_eq!(opened.exit_code, 0, "{}", opened.stdout);
        let context = readonly_workspace(&restored).required("recipient");
        crate::reconcile_auto_discovered_files_with_lock(&context, "fixture")
            .required("establish pre-existing pending control");
        let pending = read_optional(&context.store.pending_path()).required("pending snapshot");
        let protected = [
            repo.path().join("index"),
            repo.path().join("HEAD"),
            repo.path().join("config"),
            restored.join("file.txt"),
            restored.join(".gitattributes"),
        ]
        .map(|path| {
            let bytes = fs::read(&path).required("protected state");
            (path, bytes)
        });
        let result = render_at(
            &restored,
            ["apply", fixture.archive().to_str().required("archive")],
        );
        assert_eq!(
            result.exit_code,
            if case == "conflict" { 0 } else { 1 },
            "{case}: {}",
            result.stdout
        );
        if case != "conflict" {
            assert!(
                result.stdout.contains("already opened"),
                "{case}: {}",
                result.stdout
            );
        }
        for (path, bytes) in protected {
            if path == repo.path().join("index") && matches!(case, "staged" | "conflict") {
                let backup = fs::read_dir(repo.path())
                    .required("read index backup directory")
                    .map(|entry| entry.required("read index backup entry").path())
                    .find(|path| {
                        path.file_name()
                            .and_then(|name| name.to_str())
                            .is_some_and(|name| {
                                name.starts_with("index.doctor-") && name.ends_with(".backup")
                            })
                    })
                    .required("find original index backup");
                assert_eq!(
                    fs::read(backup).required("read original index backup"),
                    bytes
                );
                let mut index = repo.index().required("read recovered index");
                index.read(true).required("reload recovered index");
                assert_eq!(
                    index.write_tree().required("read recovered index tree"),
                    repo.head()
                        .required("read recovered HEAD")
                        .peel_to_tree()
                        .required("read recovered HEAD tree")
                        .id()
                );
            } else if case == "conflict" && path == restored.join("file.txt") {
                assert_eq!(
                    fs::read(path).required("read recovered apply file"),
                    b"final\r\n"
                );
            } else {
                assert_eq!(fs::read(path).required("preserved state"), bytes, "{case}");
            }
        }
        if matches!(case, "staged" | "conflict") {
            let output: serde_json::Value =
                serde_json::from_str(&result.stdout).required("read recovered apply output");
            let change = if case == "conflict" {
                output["data"][0]["cl"]
                    .as_str()
                    .required("read recovered apply CL")
            } else {
                "default"
            };
            let state = context
                .store
                .read("after")
                .required("read recovered pending");
            assert!(state
                .changelists
                .get(change)
                .required("read recovered apply change")
                .files
                .iter()
                .any(|file| file.workspace_path == "file.txt"));
        } else {
            assert_eq!(
                read_optional(&context.store.pending_path()).required("preserved pending"),
                pending,
                "{case}"
            );
        }
    }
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

fn configure_preimage_driver(repo: &Repository, root: &Path, case: &str) {
    let empty = root.join("empty.attributes");
    fs::write(&empty, b"").required("owned empty attributes");
    let helper = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("support")
        .join("checkout_filter_fixture.mjs");
    let prefix = format!("node \"{}\"", helper.to_string_lossy().replace('\\', "/"));
    let mut config = repo.config().required("owned filter configuration");
    config
        .set_str(
            "core.attributesFile",
            empty.to_str().required("attributes path"),
        )
        .required("isolate ambient attributes");
    config
        .set_bool("filter.lfs.required", false)
        .required("isolate ambient LFS requirement");
    for key in ["clean", "smudge", "process"] {
        config
            .set_str(&format!("filter.lfs.{key}"), "")
            .required("isolate ambient LFS driver");
    }
    config
        .set_bool("filter.owned.required", case != "optional-smudge-failure")
        .required("owned filter requirement");
    for key in ["clean", "smudge", "process"] {
        config
            .set_str(&format!("filter.owned.{key}"), "")
            .required("isolate unselected owned driver");
    }
    if case.starts_with("process-") {
        config
            .set_str("filter.owned.process", &format!("{prefix} process"))
            .required("owned process-v2 driver");
    } else {
        config
            .set_str("filter.owned.clean", &format!("{prefix} clean"))
            .required("owned clean driver");
        let operation = if case.ends_with("smudge-failure") {
            "fail"
        } else {
            "smudge"
        };
        config
            .set_str("filter.owned.smudge", &format!("{prefix} {operation}"))
            .required("owned smudge driver");
    }
}

#[test]
fn restore_configured_filter_preimages_keep_exact_a1_and_recipient_guards() {
    let cases = [
        "oneshot-canonical",
        "oneshot-builtin",
        "oneshot-configured",
        "oneshot-clean-equivalent",
        "process-canonical",
        "process-builtin",
        "process-configured",
        "optional-smudge-failure",
        "required-smudge-failure",
        "dirty",
        "opened",
        "staged",
    ];
    let mut receipts = Vec::new();
    for case in cases {
        let attributes = "file.txt text eol=crlf filter=owned\n";
        let fixture = Fixture::new(Some(attributes));
        fixture.change();
        let mut archive = fixture.success();
        let original = if case.ends_with("-canonical") {
            b"base\n".as_slice()
        } else if case.ends_with("-configured") {
            b"WORK:base\r\n".as_slice()
        } else if case == "oneshot-clean-equivalent" {
            b"OTHERbase\r\n".as_slice()
        } else {
            b"base\r\n".as_slice()
        };
        archive.manifest.records[0].orig = Some(original.to_vec());
        fs::write(
            fixture.archive(),
            encode_archive(&archive.manifest).required("configured preimage archive"),
        )
        .required("owned configured archive");
        let restored = fixture.root.join("configured-restore");
        let mut checkout = git2::build::CheckoutBuilder::new();
        checkout.disable_filters(true);
        let repo = git2::build::RepoBuilder::new()
            .with_checkout(checkout)
            .clone(fixture.origin.to_str().required("origin"), &restored)
            .required("clone configured recipient");
        let helper = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("checkout_filter_fixture.mjs");
        let driver = format!("node \"{}\"", helper.to_string_lossy().replace('\\', "/"));
        repo.config()
            .required("pre-existing owned configuration")
            .set_str("filter.owned.process", &format!("{driver} process"))
            .required("seed pre-existing owned process");
        configure_preimage_driver(&repo, &fixture.root, case);
        let config = repo.config().required("selected owned configuration");
        let expected = if case.starts_with("process-") {
            [String::new(), String::new(), format!("{driver} process")]
        } else {
            [
                format!("{driver} clean"),
                format!(
                    "{driver} {}",
                    if case.ends_with("smudge-failure") {
                        "fail"
                    } else {
                        "smudge"
                    }
                ),
                String::new(),
            ]
        };
        let actual = ["clean", "smudge", "process"].map(|key| {
            config
                .get_string(&format!("filter.owned.{key}"))
                .required("explicit owned driver slot")
        });
        assert_eq!(actual, expected, "{case}: exact owned driver role");
        fs::write(restored.join("file.txt"), b"WORK:base\r\n")
            .required("configured clean recipient");
        workspace_init::initialize(&restored, "configured").required("adopt recipient");
        if matches!(case, "dirty" | "opened") {
            fs::write(restored.join("file.txt"), b"WORK:local\r\n")
                .required("configured local change");
            let assigned = render_at(&restored, ["assign", "-c", "owned", "file.txt"]);
            assert_eq!(assigned.exit_code, 0, "{case}: {}", assigned.stdout);
            if case == "opened" {
                fs::write(restored.join("file.txt"), b"WORK:base\r\n")
                    .required("clean explicitly opened recipient");
            }
        } else if case == "staged" {
            let mut index = repo.index().required("staged index");
            let mut entry = index.get_path(Path::new("file.txt"), 0).required("entry");
            entry.id = repo.blob(b"staged\n").required("canonical staged blob");
            index.add(&entry).required("stage canonical entry");
            index.write().required("persist staged index");
            fs::write(restored.join("file.txt"), b"WORK:staged\r\n")
                .required("configured staged checkout");
        }
        let context = readonly_workspace(&restored).required("configured context");
        let opened = render_at(&restored, ["opened"]);
        assert_eq!(opened.exit_code, 0, "{case}: {}", opened.stdout);
        if !matches!(case, "dirty" | "opened" | "staged") {
            assert_eq!(
                serde_json::from_str::<Value>(&opened.stdout).required("opened JSON")["data"],
                json!({"changelists": [], "conflicts": [], "diagnostics": []}),
                "{case}"
            );
        }
        let expected_index = if case == "staged" {
            b"staged\n".as_slice()
        } else {
            b"base\n".as_slice()
        };
        let index = repo.index().required("canonical recipient index");
        let entry = index.get_path(Path::new("file.txt"), 0).required("entry");
        assert_eq!(
            repo.find_blob(entry.id).required("index blob").content(),
            expected_index,
            "{case}"
        );
        let raw = fs::read(restored.join("file.txt")).required("configured raw bytes");
        assert_eq!(
            context
                .repository
                .clean_worktree_form("file.txt", &raw)
                .required("configured CLEAN"),
            if case == "dirty" {
                b"local\n".as_slice()
            } else {
                expected_index
            },
            "{case}"
        );
        if case == "oneshot-clean-equivalent" {
            assert_eq!(
                context
                    .repository
                    .clean_worktree_form("file.txt", original)
                    .required("deliberate CLEAN-equivalent orig"),
                b"base\n"
            );
        }
        context
            .store
            .with_pending_lock("fixture", |_| Ok(()))
            .required("establish pending control");
        let pending = read_optional(&context.store.pending_path()).required("pending bytes");
        let protected = [
            repo.path().join("index"),
            repo.path().join("HEAD"),
            repo.path().join("config"),
            restored.join("file.txt"),
            restored.join("sparse.txt"),
            restored.join(".gitattributes"),
        ]
        .map(|path| {
            let bytes = fs::read(&path).required("protected configured state");
            (path, bytes)
        });
        let result = render_at(
            &restored,
            ["apply", fixture.archive().to_str().required("archive")],
        );
        let expected_error = match case {
            "oneshot-configured" | "process-configured" | "oneshot-clean-equivalent" => {
                Some("file.txt base revision mismatch; use -f to override")
            }
            "dirty" | "opened" | "staged" => Some("file.txt is already opened in a changelist"),
            "required-smudge-failure" => {
                Some("filter 'owned' smudge failed: exit 23: owned required filter failed")
            }
            _ => None,
        };
        if let Some(expected) = expected_error {
            assert_eq!(result.exit_code, 1, "{case}: {}", result.stdout);
            let output = serde_json::from_str::<Value>(&result.stdout).required("failure JSON");
            let error = output["error"].as_str().required("native failure identity");
            assert!(error.contains(expected), "{case}: {error}");
            if case.ends_with("-configured") || case == "oneshot-clean-equivalent" {
                assert_eq!(error, format!("soda: {expected}"), "{case}");
            }
            for (path, bytes) in &protected {
                if case == "staged" && *path == repo.path().join("index") {
                    let backup = fs::read_dir(repo.path())
                        .required("read configured index backup directory")
                        .map(|entry| entry.required("read configured index backup entry").path())
                        .find(|path| {
                            path.file_name()
                                .and_then(|name| name.to_str())
                                .is_some_and(|name| {
                                    name.starts_with("index.doctor-") && name.ends_with(".backup")
                                })
                        })
                        .required("find configured original-index backup");
                    assert_eq!(
                        fs::read(backup).required("read configured index backup"),
                        *bytes
                    );
                    let mut index = repo.index().required("read configured recovered index");
                    index
                        .read(true)
                        .required("reload configured recovered index");
                    assert_eq!(
                        repo.find_blob(
                            index
                                .get_path(Path::new("file.txt"), 0)
                                .required("read configured recovered entry")
                                .id
                        )
                        .required("read configured recovered blob")
                        .content(),
                        b"base\n"
                    );
                } else {
                    assert_eq!(
                        fs::read(path).required("preserved configured state"),
                        *bytes
                    );
                }
            }
            if case == "staged" {
                let state = context
                    .store
                    .read("after")
                    .required("read configured recovered pending");
                assert!(state
                    .changelists
                    .get("default")
                    .required("read configured recovered default")
                    .files
                    .iter()
                    .any(|file| file.workspace_path == "file.txt"));
            } else {
                assert_eq!(
                    read_optional(&context.store.pending_path()).required("preserved owners"),
                    pending,
                    "{case}"
                );
            }
        } else {
            assert_eq!(result.exit_code, 0, "{case}: {}", result.stdout);
            assert_eq!(
                fs::read(restored.join("file.txt")).required("configured final bytes"),
                if case == "optional-smudge-failure" {
                    b"final\r\n".as_slice()
                } else {
                    b"WORK:final\r\n".as_slice()
                },
                "{case}"
            );
            for (path, bytes) in protected
                .iter()
                .filter(|(path, _)| path != &restored.join("file.txt"))
            {
                assert_eq!(
                    fs::read(path).required("preserved control"),
                    *bytes,
                    "{case}"
                );
            }
            let pending = context
                .store
                .read("verified")
                .required("assigned ownership");
            let paths = pending
                .changelists
                .values()
                .flat_map(|cl| cl.files.iter())
                .map(|file| file.workspace_path.as_str())
                .collect::<Vec<_>>();
            assert_eq!(paths, ["file.txt"], "{case}");
        }
        let head = repo.head().required("attached recipient HEAD");
        assert_eq!(
            head.name().required("attached reference"),
            "refs/heads/main"
        );
        assert_eq!(head.target(), Some(fixture.base));
        assert_eq!(
            repo.find_blob(entry.id)
                .required("preserved canonical blob")
                .content(),
            expected_index
        );
        let receipt = json!({
            "case": case, "original": original, "index": expected_index,
            "beforeWorktree": raw, "afterWorktree": fs::read(restored.join("file.txt")).required("final receipt"),
            "head": fixture.base.to_string(), "attachedRef": head.name().required("receipt reference"),
            "output": result.stdout, "exit": result.exit_code,
            "fixture": fixture.root, "cleanup": true,
        });
        drop(head);
        drop(index);
        drop(context);
        drop(repo);
        drop(fixture);
        receipts.push(receipt);
    }
    assert_eq!(
        receipts
            .iter()
            .map(|row| row["case"].as_str().required("completed case"))
            .collect::<Vec<_>>(),
        cases
    );
}

#[test]
fn restore_ident_preimages_distinguish_public_builtin_from_sdk_expansion() {
    let mut receipts = Vec::new();
    for case in ["canonical", "builtin", "expanded"] {
        let fixture =
            Fixture::new_with_baseline(Some("file.txt ident text eol=crlf\n"), b"$Id$\r\n");
        fs::write(fixture.child.join("file.txt"), b"changed $Id$\n")
            .required("ident pending change");
        let mut archive = fixture.success();
        let repo = Repository::open(&fixture.origin).required("ident origin");
        let canonical = repo.blob(b"$Id$\n").required("canonical ident object");
        let expanded = format!("$Id: {canonical} $\r\n");
        let original = match case {
            "canonical" => b"$Id$\n".as_slice(),
            "builtin" => b"$Id$\r\n".as_slice(),
            _ => expanded.as_bytes(),
        };
        archive.manifest.records[0].orig = Some(original.to_vec());
        fs::write(
            fixture.archive(),
            encode_archive(&archive.manifest).required("ident archive encoding"),
        )
        .required("owned ident archive");
        let restored = fixture.root.join("ident-restore");
        let mut checkout = git2::build::CheckoutBuilder::new();
        checkout.disable_filters(true);
        let recipient = git2::build::RepoBuilder::new()
            .with_checkout(checkout)
            .clone(fixture.origin.to_str().required("origin"), &restored)
            .required("clone ident recipient");
        fs::write(restored.join("file.txt"), expanded.as_bytes())
            .required("expanded ident worktree");
        workspace_init::initialize(&restored, "ident").required("adopt ident recipient");
        let context = readonly_workspace(&restored).required("ident context");
        assert_eq!(
            context
                .repository
                .read_head_worktree_form("file.txt")
                .required("public conversion read"),
            Some(b"$Id$\r\n".to_vec())
        );
        assert_eq!(
            context
                .repository
                .clean_worktree_form("file.txt", expanded.as_bytes())
                .required("ident CLEAN"),
            b"$Id$\n"
        );
        let opened = render_at(&restored, ["opened"]);
        assert_eq!(opened.exit_code, 0, "{}", opened.stdout);
        assert_eq!(
            serde_json::from_str::<Value>(&opened.stdout).required("ident opened JSON")["data"],
            json!({"changelists": [], "conflicts": [], "diagnostics": []})
        );
        context
            .store
            .with_pending_lock("fixture", |_| Ok(()))
            .required("pending control");
        let before_pending = read_optional(&context.store.pending_path()).required("ident owners");
        let protected = [
            recipient.path().join("index"),
            recipient.path().join("HEAD"),
            recipient.path().join("config"),
            restored.join(".gitattributes"),
            restored.join("sparse.txt"),
        ]
        .map(|path| {
            let bytes = fs::read(&path).required("ident protected bytes");
            (path, bytes)
        });
        let result = render_at(
            &restored,
            ["apply", fixture.archive().to_str().required("archive")],
        );
        if case == "expanded" {
            assert_eq!(result.exit_code, 1, "{}", result.stdout);
            assert_eq!(
                serde_json::from_str::<Value>(&result.stdout).required("ident failure JSON")
                    ["error"],
                "soda: file.txt base revision mismatch; use -f to override"
            );
            assert_eq!(
                fs::read(restored.join("file.txt")).required("preserved ident bytes"),
                expanded.as_bytes()
            );
            assert_eq!(
                read_optional(&context.store.pending_path()).required("preserved ident owners"),
                before_pending
            );
        } else {
            assert_eq!(result.exit_code, 0, "{}", result.stdout);
            assert_eq!(
                fs::read(restored.join("file.txt")).required("public ident output"),
                b"changed $Id$\r\n"
            );
            let pending = context
                .store
                .read("verified")
                .required("ident assigned owner");
            let paths = pending
                .changelists
                .values()
                .flat_map(|cl| cl.files.iter())
                .map(|file| file.workspace_path.as_str())
                .collect::<Vec<_>>();
            assert_eq!(paths, ["file.txt"]);
        }
        for (path, bytes) in protected {
            assert_eq!(fs::read(path).required("preserved ident controls"), bytes);
        }
        let index = recipient.index().required("ident index");
        assert_eq!(
            index
                .get_path(Path::new("file.txt"), 0)
                .required("ident entry")
                .id,
            canonical
        );
        let head = recipient.head().required("ident attached HEAD");
        assert_eq!(
            head.name().required("ident attached reference"),
            "refs/heads/main"
        );
        assert_eq!(head.target(), Some(fixture.base));
        let receipt = json!({
            "case": case, "original": original, "canonicalOid": canonical.to_string(),
            "expandedWorktree": expanded, "output": result.stdout, "exit": result.exit_code,
            "fixture": fixture.root, "cleanup": true,
        });
        drop(head);
        drop(index);
        drop(context);
        drop(recipient);
        drop(repo);
        drop(fixture);
        receipts.push(receipt);
    }
    assert_eq!(
        receipts
            .iter()
            .map(|row| row["case"].as_str().required("completed ident case"))
            .collect::<Vec<_>>(),
        ["canonical", "builtin", "expanded"]
    );
}

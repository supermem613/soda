use super::*;
use crate::dpk::{encode_archive, read_archive};
use crate::sidequest_registry::mutate_global_sidequests;
use crate::test_support::{Required, RequiredErr};
use crate::{render_at, sidequest_start, workspace_init};
use git2::{IndexAddOption, RepositoryInitOptions, Signature};

#[test]
fn absent_profile_uses_the_standard_default_without_mutation() {
    let fixture = Fixture::new(None);
    let path = fixture.origin.join(".sd").join("config.json");
    fs::write(&path, b"{}").required("legacy configuration");
    let before = fs::read(&path).required("configuration snapshot");
    let caller = readonly_workspace(&fixture.origin).required("legacy caller");
    let profile = resolve_profile(&caller, || Ok(fixture.home.join(".sd")))
        .required("standard profile for missing route");
    assert_eq!(profile, fixture.home.join(".sd"));
    let entry = selected_entry(&caller, "target", &profile).required("registered target");
    assert_eq!(PathBuf::from(entry.path), fixture.child);
    assert_eq!(fs::read(&path).required("preserved configuration"), before);
}

#[test]
fn recorded_profile_remains_authoritative_over_the_default() {
    let fixture = Fixture::new(None);
    let caller = readonly_workspace(&fixture.origin).required("recorded caller");
    let profile = resolve_profile(&caller, || Err(invalid("default must not be selected")))
        .required("recorded profile");
    assert!(same_path(&profile, &fixture.home.join(".sd")).required("profile equality"));
    let entry = selected_entry(&caller, "target", &profile).required("recorded registry");
    assert_eq!(PathBuf::from(entry.path), fixture.child);
}

#[test]
fn malformed_recorded_profile_preserves_its_error_without_default_lookup() {
    let fixture = Fixture::new(None);
    let path = fixture.origin.join(".sd").join("config.json");
    fs::write(&path, br#"{"profileDir":[]}"#).required("malformed recorded profile");
    let before = fs::read(&path).required("configuration snapshot");
    let caller = readonly_workspace(&fixture.origin).required("caller context");
    let error = resolve_profile(&caller, || Ok(fixture.home.join(".sd")))
        .required_err("recorded configuration error");
    assert!(error.to_string().contains("value must be a string"));
    assert_eq!(fs::read(&path).required("preserved configuration"), before);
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
            fs::create_dir_all(path).required("fixture directory");
        }
        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let repo = Repository::init_opts(&origin, &options).required("fixture repository");
        let mut config = repo.config().required("fixture config");
        config.set_str("user.name", "Soda Test").required("author");
        config
            .set_str("user.email", "soda-test@example.invalid")
            .required("email");
        config
            .set_bool("core.autocrlf", false)
            .required("checkout policy");
        config
            .set_str("core.hooksPath", hooks.to_str().required("hooks path"))
            .required("prior hooks");
        fs::write(origin.join(".gitignore"), b".sd/\nignored/\n").required("ignore controls");
        fs::write(origin.join("file.txt"), baseline).required("baseline");
        fs::write(origin.join("sparse.txt"), b"sparse base\n").required("sparse baseline");
        if let Some(attributes) = attributes {
            fs::write(origin.join(".gitattributes"), attributes).required("base attributes");
        }
        let mut index = repo.index().required("index");
        index
            .add_all(["*"], IndexAddOption::DEFAULT, None)
            .required("stage");
        index.write().required("persist index");
        let tree_id = index.write_tree().required("tree");
        let tree = repo.find_tree(tree_id).required("base tree");
        let signature =
            Signature::now("Soda Test", "soda-test@example.invalid").required("signature");
        let base = repo
            .commit(Some("HEAD"), &signature, &signature, "base", &tree, &[])
            .required("commit");
        workspace_init::initialize(&origin, "fixture").required("adopt");
        fs::write(
            origin.join(".sd").join("config.json"),
            serde_json::to_vec(&json!({ "version": 1, "profileDir": home.join(".sd") }))
                .required("profile JSON"),
        )
        .required("record profile");
        let started = sidequest_start::run(
            &["start".into(), "target".into(), "-s".into(), "off".into()],
            &origin,
            &home,
        )
        .required("registered sidequest");
        let child = PathBuf::from(started[0]["path"].as_str().required("child"));
        fs::write(output.join("sentinel"), b"retain").required("output sentinel");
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
        fs::write(self.child.join("file.txt"), b"final\n").required("raw edit");
    }

    fn pack(&self, caller: &Path, selector: &str, output: &Path) -> crate::CliOutput {
        render_at(
            caller,
            [
                "pack",
                "-s",
                selector,
                "-o",
                output.to_str().required("output"),
            ],
        )
    }

    fn success(&self) -> crate::dpk::DpkArchive {
        let result = self.pack(&self.origin, "target", &self.archive());
        assert_eq!(result.exit_code, 0, "{}", result.stdout);
        read_archive(&self.archive()).required("verified archive")
    }

    fn rejection(&self, expected: &str) {
        let context = readonly_workspace(&self.child).required("source context");
        let pending = read_optional(&context.store.pending_path()).required("pending snapshot");
        let repo = Repository::open(&self.child).required("source");
        let index = fs::read(repo.path().join("index")).required("index snapshot");
        let output = fs::read(self.output.join("sentinel")).required("sentinel snapshot");
        let result = self.pack(&self.origin, "target", &self.archive());
        assert_ne!(result.exit_code, 0, "{}", result.stdout);
        assert!(result.stdout.contains(expected), "{}", result.stdout);
        assert_eq!(
            read_optional(&context.store.pending_path()).required("pending"),
            pending
        );
        assert_eq!(fs::read(repo.path().join("index")).required("index"), index);
        assert_eq!(
            fs::read(self.output.join("sentinel")).required("sentinel"),
            output
        );
        let names: BTreeSet<_> = fs::read_dir(&self.output)
            .required("output inventory")
            .map(|entry| entry.required("output entry").file_name())
            .collect();
        assert_eq!(names, BTreeSet::from(["sentinel".into()]));
    }

    fn registry(&self, change: impl FnOnce(&mut SidequestEntry)) {
        mutate_global_sidequests(&self.home, |registry| {
            change(
                registry
                    .sidequests
                    .get_mut("target")
                    .required("registered entry"),
            );
        })
        .required("fixture registry mutation");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).required("clean isolated fixture");
    }
}

#[test]
fn small_export_is_v6_and_preserves_staged_index() {
    let fixture = Fixture::new(None);
    fs::write(fixture.child.join("file.txt"), b"staged\n").required("staged edit");
    let repo = Repository::open(&fixture.child).required("source");
    let mut index = repo.index().required("index");
    index.add_path(Path::new("file.txt")).required("stage edit");
    index.write().required("persist staged index");
    let before = fs::read(repo.path().join("index")).required("staged index bytes");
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
        fs::read(repo.path().join("index")).required("preserved index"),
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
            fs::read(fixture.child.join("file.txt")).required("native baseline checkout"),
            baseline
        );
        fs::write(fixture.child.join("file.txt"), final_bytes).required("raw binary edit");
        let archive = fixture.success();
        let record = archive
            .manifest
            .records
            .iter()
            .find(|record| record.mapped_path == "file.txt")
            .required("binary record");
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
                fixture.archive().to_str().required("archive path"),
            ],
        );
        assert_eq!(restored.exit_code, 0, "{}", restored.stdout);
        assert_eq!(
            fs::read(fixture.origin.join("file.txt")).required("restored binary bytes"),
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
        fs::read(fixture.child.join("file.txt")).required("forced text checkout"),
        expected
    );
    fs::write(fixture.child.join("file.txt"), final_bytes).required("raw binary edit");
    let archive = fixture.success();
    let record = archive
        .manifest
        .records
        .iter()
        .find(|record| record.mapped_path == "file.txt")
        .required("forced text record");
    assert_eq!(record.orig.as_deref(), Some(expected.as_slice()));
    assert_eq!(record.changed.as_deref(), Some(final_bytes.as_slice()));
    assert_eq!(public_apply_bytes(&fixture), b"final\0\r\n");
}

#[test]
fn indexed_checkout_preserves_stored_crlf_when_checkout_output_is_lf() {
    let baseline = b"stored\r\n";
    let fixture = Fixture::new_with_baseline(None, baseline);
    Repository::open(&fixture.origin)
        .required("origin")
        .config()
        .required("configuration")
        .set_str("core.autocrlf", "input")
        .required("LF checkout policy");
    let final_bytes = b"final\r\n";
    fs::write(fixture.child.join("file.txt"), final_bytes).required("raw edit");
    let archive = fixture.success();
    let record = archive
        .manifest
        .records
        .iter()
        .find(|record| record.mapped_path == "file.txt")
        .required("stored CRLF record");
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
        let expected = fs::read(fixture.child.join("file.txt")).required("native checkout");
        let mut expected_native = vec![b'x'; 72 * 128];
        expected_native.extend_from_slice(if controls == 72 { b"\r\n" } else { b"\n" });
        expected_native.extend(std::iter::repeat_n(b'\x01', controls));
        assert_eq!(expected, expected_native, "{controls} control bytes");
        let mut final_bytes = baseline;
        final_bytes.extend_from_slice(b"changed\n");
        fs::write(fixture.child.join("file.txt"), &final_bytes).required("raw edit");
        let archive = fixture.success();
        let record = archive
            .manifest
            .records
            .iter()
            .find(|record| record.mapped_path == "file.txt")
            .required("automatic checkout record");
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
            "supermem613",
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
        let prefix = soda_test_support::checkout_filter_command_prefix();
        let mut config = repository.config().required("config");
        config
            .set_str("filter.owned.smudge", &format!("{prefix} smudge"))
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
            "supermem613",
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
        let expected = fs::read(fixture.child.join("file.txt")).required("native default checkout");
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
            .required("explicit text record");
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
    fs::write(fixture.archive(), b"existing backup").required("existing output");
    let result = fixture.pack(&fixture.origin, "target", &fixture.archive());
    assert!(
        result.stdout.contains("already exists"),
        "{}",
        result.stdout
    );
    assert_eq!(
        fs::read(fixture.archive()).required("retained backup"),
        b"existing backup"
    );
    let repo = Repository::open(&fixture.child).required("source");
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
        fs::read(fixture.child.join("file.txt")).required("source bytes"),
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
    .required("unrelated stale registration");
    let result = fixture.pack(&fixture.child, ".", &fixture.archive());
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert_eq!(
        read_archive(&fixture.archive())
            .required("current archive")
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
    fs::create_dir(&profile).required("custom recorded profile");
    fs::copy(
        fixture.home.join(".sd").join("sidequests.json"),
        profile.join("sidequests.json"),
    )
    .required("recorded registry");
    fs::write(
        fixture.origin.join(".sd").join("config.json"),
        serde_json::to_vec(&json!({ "profileDir": profile })).required("profile route"),
    )
    .required("custom profile route");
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
            fs::read(fixture.child.join("file.txt")).required("retained source"),
            b"final\n"
        );
        assert_eq!(
            fs::read(fixture.output.join("sentinel")).required("retained output"),
            b"retain"
        );
    }
}

#[test]
fn copied_identity_cannot_bind_an_origin_from_another_git_store() {
    let fixture = Fixture::new(None);
    let foreign = Fixture::new(None);
    fixture.change();
    let source = readonly_workspace(&fixture.origin).required("source origin");
    let other = readonly_workspace(&foreign.origin).required("foreign origin");
    let source_paths = crate::workspace_paths::WorkspacePaths::new(source.store.workspace_root());
    let other_paths = crate::workspace_paths::WorkspacePaths::new(other.store.workspace_root());
    fs::copy(source_paths.repo_id_path(), other_paths.repo_id_path())
        .required("copied adoption identity");
    fixture.registry(|entry| entry.repo_root = foreign.origin.to_string_lossy().into_owned());
    fixture.rejection("registration does not match");
}

#[test]
fn registered_paths_must_name_worktree_roots_not_descendants() {
    let fixture = Fixture::new(None);
    fixture.change();
    let nested = fixture.child.join("nested");
    fs::create_dir(&nested).required("child subdirectory");
    fixture.registry(|entry| entry.path = nested.to_string_lossy().into_owned());
    fixture.rejection("registration does not match");
}

#[test]
fn unrelated_origin_and_diverged_stream_tips_are_rejected() {
    let fixture = Fixture::new(None);
    fixture.change();
    let repo = Repository::open(&fixture.origin).required("origin");
    let tree = repo
        .find_commit(fixture.base)
        .required("base")
        .tree()
        .required("tree");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid").required("signature");
    let unrelated = repo
        .commit(None, &signature, &signature, "unrelated", &tree, &[])
        .required("independent root");
    repo.reference("refs/heads/main", unrelated, true, "fixture")
        .required("unrelated origin");
    fixture.rejection("recorded base is not an ancestor");
    repo.reference("refs/heads/main", fixture.base, true, "fixture")
        .required("restore origin");
    repo.reference("refs/sd/streams/target", unrelated, true, "fixture")
        .required("diverged stream");
    fixture.rejection("HEAD does not match");
}

#[test]
fn ambiguous_merge_bases_are_rejected_instead_of_selecting_one() {
    let fixture = Fixture::new(None);
    fixture.change();
    let repo = Repository::open(&fixture.child).required("source");
    let base = repo.find_commit(fixture.base).required("base");
    let tree = base.tree().required("base tree");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid").required("signature");
    let left = repo
        .commit(None, &signature, &signature, "left", &tree, &[&base])
        .required("left");
    let right = repo
        .commit(None, &signature, &signature, "right", &tree, &[&base])
        .required("right");
    let left = repo.find_commit(left).required("left commit");
    let right = repo.find_commit(right).required("right commit");
    let head = repo
        .commit(
            None,
            &signature,
            &signature,
            "left merge",
            &tree,
            &[&left, &right],
        )
        .required("sidequest merge");
    let origin = repo
        .commit(
            None,
            &signature,
            &signature,
            "right merge",
            &tree,
            &[&right, &left],
        )
        .required("origin merge");
    repo.set_head_detached(head).required("source HEAD");
    repo.reference("refs/sd/streams/target", head, true, "fixture")
        .required("stream tip");
    repo.reference("refs/heads/main", origin, true, "fixture")
        .required("origin tip");
    assert_eq!(
        repo.merge_bases(head, origin).required("best bases").len(),
        2
    );
    fixture.rejection("unambiguous merge base");
}

#[test]
fn unfinished_git_operation_is_rejected_without_recovery() {
    let fixture = Fixture::new(None);
    fixture.change();
    let repo = Repository::open(&fixture.child).required("source");
    fs::write(
        repo.path().join("MERGE_HEAD"),
        format!("{}\n", fixture.base),
    )
    .required("merge marker");
    fixture.rejection("unfinished Git operation");
    assert_eq!(
        fs::read_to_string(repo.path().join("MERGE_HEAD")).required("preserved operation"),
        format!("{}\n", fixture.base)
    );
}

#[test]
fn conflicted_index_and_incomplete_workspace_transactions_are_preserved() {
    let fixture = Fixture::new(None);
    let repo = Repository::open(&fixture.child).required("source");
    let mut index = repo.index().required("index");
    let mut entries = Vec::new();
    for stage in 1..=3 {
        let mut entry = index.get_path(Path::new("file.txt"), 0).required("entry");
        entry.flags = (entry.flags & !0x3000) | (stage << 12);
        entry.id = repo
            .blob(format!("stage {stage}\n").as_bytes())
            .required("conflict blob");
        entries.push(entry);
    }
    index
        .remove_path(Path::new("file.txt"))
        .required("remove stage zero");
    for entry in entries {
        index.add(&entry).required("conflict stage");
    }
    index.write().required("conflicted index");
    assert!(index.has_conflicts());
    fixture.rejection("unresolved conflicts");
    let context = readonly_workspace(&fixture.child).required("read-only source context");
    let journal = context.store.unsubmit_transaction_path();
    fs::write(&journal, b"invalid unfinished transaction").required("unfinished journal");
    let result = fixture.pack(&fixture.origin, "target", &fixture.archive());
    assert!(
        result
            .stdout
            .contains("unsubmit recovery evidence is invalid"),
        "{}",
        result.stdout
    );
    assert_eq!(
        fs::read(&journal).required("preserved journal"),
        b"invalid unfinished transaction"
    );
}

#[test]
fn nonempty_split_chunk_ownership_is_preserved_exactly() {
    let fixture = Fixture::new(None);
    let middle: String = (0..12).map(|line| format!("context {line}\n")).collect();
    let head = format!("base\n{middle}last\n");
    fs::write(fixture.child.join("file.txt"), &head).required("multiregion HEAD");
    for args in [
        vec!["assign", "-c", "default", "file.txt"],
        vec!["submit", "-c", "default", "-d", "chunk baseline"],
        vec!["change", "second"],
    ] {
        let result = render_at(&fixture.child, args);
        assert_eq!(result.exit_code, 0, "{}", result.stdout);
    }
    let final_bytes = format!("FIRST\n{middle}LAST\n");
    fs::write(fixture.child.join("file.txt"), &final_bytes).required("two changed regions");
    let result = render_at(&fixture.child, ["assign", "-c", "default", "file.txt"]);
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    let context = readonly_workspace(&fixture.child).required("source context");
    let mut pending = context.store.read("fixture").required("pending state");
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
        .required("second CL")
        .files
        .push(opened);
    let before = serde_json::to_vec(&pending).required("split ownership JSON");
    fs::write(context.store.pending_path(), &before).required("record split ownership fixture");
    let archive = fixture.success();
    assert_eq!(
        archive.manifest.records[0].changed.as_deref(),
        Some(final_bytes.as_bytes())
    );
    assert_eq!(
        fs::read(context.store.pending_path()).required("preserved ownership"),
        before
    );
    let after = context
        .store
        .read("fixture")
        .required("read preserved split state");
    assert_eq!(after.chunk_ownership, pending.chunk_ownership);
}

#[test]
fn changed_paths_types_modes_and_special_files_fail_explicitly() {
    for case in ["unicode", "binary", "mode", "symlink", "directory"] {
        let fixture = Fixture::new(None);
        match case {
            "unicode" => {
                fs::write(fixture.child.join("caf\u{e9}.txt"), b"new\n").required("Unicode path")
            }
            "binary" => {
                fs::write(fixture.child.join("file.txt"), b"\0binary").required("type change")
            }
            "directory" => {
                fs::remove_file(fixture.child.join("file.txt")).required("remove file");
                fs::create_dir(fixture.child.join("file.txt")).required("replacement directory");
            }
            "mode" | "symlink" => {
                let repo = Repository::open(&fixture.child).required("source");
                let mut index = repo.index().required("index");
                let mut entry = index.get_path(Path::new("file.txt"), 0).required("entry");
                entry.mode = if case == "mode" { 0o100755 } else { 0o120000 };
                if case == "symlink" {
                    entry.flags |= 0x4000;
                    entry.flags_extended |= 0x4000;
                }
                index.add(&entry).required("special index mode");
                index.write().required("persist mode");
                if case == "symlink" {
                    fs::remove_file(fixture.child.join("file.txt"))
                        .required("missing special path");
                }
                #[cfg(unix)]
                if case == "mode" {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(
                        fixture.child.join("file.txt"),
                        fs::Permissions::from_mode(0o755),
                    )
                    .required("execute bit");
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

mod more;

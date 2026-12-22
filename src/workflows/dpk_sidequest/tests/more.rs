use super::*;

#[test]
fn unmaterialized_skip_worktree_paths_are_not_deletions() {
    let fixture = Fixture::new(None);
    let repo = Repository::open(&fixture.child).required("source");
    let mut index = repo.index().required("index");
    let mut entry = index
        .get_path(Path::new("sparse.txt"), 0)
        .required("sparse entry");
    entry.flags |= 0x4000;
    entry.flags_extended |= 0x4000;
    index.add(&entry).required("skip worktree");
    index.write().required("sparse index");
    fs::remove_file(fixture.child.join("sparse.txt")).required("unmaterialized path");
    let before = fs::read(repo.path().join("index")).required("sparse index bytes");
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
        fs::read(repo.path().join("index")).required("preserved sparse index"),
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
    let native = soda_test_support::run_isolated_git(
        &restored,
        &empty,
        &["status", "--porcelain=v1", "--untracked-files=no"],
    )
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
        let output = soda_test_support::run_isolated_git(&restored, &empty, &args)
            .required("native state control");
        assert!(output.status.success(), "{output:?}");
        native_controls.push(json!({
            "args": args,
            "stdout": String::from_utf8(output.stdout).required("native UTF8"),
            "stderr": String::from_utf8(output.stderr).required("native UTF8"),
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

fn assert_restore_preimage_form_uses_base_attributes(case: &str) {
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
                DpkPayloads::new(
                    Some(base_attributes.as_bytes().to_vec()),
                    Some(b"file.txt text eol=crlf\n".to_vec()),
                    None,
                ),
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

#[test]
fn restore_preimage_form_checkout_uses_base_attributes() {
    assert_restore_preimage_form_uses_base_attributes("checkout");
}

#[test]
fn restore_preimage_form_canonical_uses_base_attributes() {
    assert_restore_preimage_form_uses_base_attributes("canonical");
}

#[test]
fn restore_preimage_form_archive_epoch_uses_base_attributes() {
    assert_restore_preimage_form_uses_base_attributes("archive-epoch");
}

#[test]
fn restore_preimage_form_current_epoch_uses_base_attributes() {
    assert_restore_preimage_form_uses_base_attributes("current-epoch");
}

#[test]
fn restore_preimage_form_wrong_content_uses_base_attributes() {
    assert_restore_preimage_form_uses_base_attributes("wrong-content");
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
        assert_eq!(result.exit_code, 1, "{case}: {}", result.stdout);
        assert!(
            match case {
                "dirty" | "opened" => result.stdout.contains("already opened"),
                "staged" | "conflict" => result.stdout.contains("Git index state is"),
                _ => false,
            },
            "{case}: {}",
            result.stdout
        );
        for (path, bytes) in protected {
            if path == repo.path().join("index") && matches!(case, "staged" | "conflict") {
                assert_eq!(fs::read(path).required("preserved index"), bytes);
                let mut index = repo.index().required("read staged index");
                index.read(true).required("reload staged index");
                if case == "staged" {
                    assert!(index.get_path(Path::new("file.txt"), 0).is_some());
                } else {
                    assert!(index.get_path(Path::new("file.txt"), 0).is_none());
                    assert!(index.get_path(Path::new("file.txt"), 1).is_some());
                    assert!(index.get_path(Path::new("file.txt"), 2).is_some());
                    assert!(index.get_path(Path::new("file.txt"), 3).is_some());
                }
            } else {
                assert_eq!(fs::read(path).required("preserved state"), bytes, "{case}");
            }
        }
        assert_eq!(
            read_optional(&context.store.pending_path()).required("preserved pending"),
            pending,
            "{case}"
        );
    }
}

#[test]
fn base_attributes_and_exact_raw_final_bytes_survive_restore() {
    let fixture = Fixture::new(Some("file.txt text eol=crlf\n"));
    fs::write(
        fixture.child.join(".gitattributes"),
        b"file.txt text eol=lf\n",
    )
    .required("pending LF policy");
    fixture.change();
    let archive = fixture.success();
    let record = archive
        .manifest
        .records
        .iter()
        .find(|record| record.mapped_path == "file.txt")
        .required("text record");
    assert_eq!(record.orig.as_deref(), Some(b"base\r\n".as_slice()));
    assert_eq!(record.changed.as_deref(), Some(b"final\n".as_slice()));
    let restored = fixture.root.join("restore");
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
    let result = render_at(
        &restored,
        ["apply", fixture.archive().to_str().required("archive")],
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert_eq!(
        fs::read(restored.join("file.txt")).required("restored raw bytes"),
        b"final\n"
    );
    assert_eq!(
        fs::read(restored.join(".gitattributes")).required("restored attributes"),
        b"file.txt text eol=lf\n"
    );
}

#[test]
fn sparse_paths_with_pending_attribute_changes_fail_explicitly() {
    let fixture = Fixture::new(Some("file.txt text eol=crlf\n"));
    let repo = Repository::open(&fixture.child).required("source");
    let mut index = repo.index().required("index");
    let mut entry = index
        .get_path(Path::new("sparse.txt"), 0)
        .required("sparse entry");
    entry.flags |= 0x4000;
    entry.flags_extended |= 0x4000;
    index.add(&entry).required("skip worktree");
    index.write().required("sparse index");
    fs::remove_file(fixture.child.join("sparse.txt")).required("unmaterialized path");
    fs::write(fixture.child.join(".gitattributes"), b"* text eol=lf\n")
        .required("pending attributes");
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
    let result = records(&capture, "sidequest").required_err("colliding final paths");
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
    assert!(records(&capture, "sidequest")
        .required_err("execute-bit removal")
        .to_string()
        .contains("mode or special-file changes"));
}

#[test]
fn branch_pack_rejects_a_branch_switch_at_the_same_commit() {
    let fixture = Fixture::new(None);
    let context = readonly_workspace(&fixture.origin).required("source context");
    let repo = Repository::open(&fixture.origin).required("source repository");
    repo.reference("refs/heads/other", fixture.base, false, "concurrent switch")
        .required("second branch");
    repo.set_head("refs/heads/other").required("switch branch");
    let result = run_unpushed(
        &context,
        &fixture.origin,
        Some("HEAD"),
        &fixture.archive(),
        "test",
    )
    .required_err("old branch must not be packaged");
    assert!(result.to_string().contains("source changed"), "{result}");
    assert!(!fixture.archive().exists());
}

#[test]
fn deterministic_source_races_are_detected_and_output_race_preserves_the_winner() {
    for case in [
        "file",
        "untracked",
        "gitattributes",
        "index",
        "pending",
        "ref",
        "registry",
        "output",
    ] {
        let fixture = Fixture::new(None);
        fixture.change();
        let result = run_with_check(&fixture.origin, "target", &fixture.archive(), || {
            match case {
                "file" => fs::write(fixture.child.join("file.txt"), b"concurrent edit\n")
                    .required("file race"),
                "untracked" => fs::write(fixture.child.join("race-new.txt"), b"new file\n")
                    .required("untracked race"),
                "gitattributes" => fs::write(
                    fixture.child.join(".gitattributes"),
                    "*.txt text eol=crlf\n",
                )
                .required("gitattributes race"),
                "pending" => {
                    let context = readonly_workspace(&fixture.child).required("source");
                    fs::write(context.store.pending_path(), b"concurrent pending")
                        .required("pending race");
                }
                "index" => {
                    let repo = Repository::open(&fixture.child).required("source");
                    let mut index = repo.index().required("index");
                    let mut entry = index.get_path(Path::new("file.txt"), 0).required("entry");
                    entry.mode = 0o100755;
                    index.add(&entry).required("index race");
                    index.write().required("persist race");
                }
                "ref" => {
                    Repository::open(&fixture.child)
                        .required("source")
                        .reference("refs/sd/race", fixture.base, true, "race")
                        .required("ref race");
                }
                "registry" => fixture.registry(|entry| {
                    entry.metadata = Some(BTreeMap::from([("race".into(), "changed".into())]))
                }),
                "output" => {
                    fs::write(fixture.archive(), b"concurrent backup").required("output race")
                }
                _ => unreachable!(),
            }
            Ok(())
        })
        .required_err("race must fail");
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
            fs::read(fixture.output.join("sentinel")).required("retained output"),
            b"retain"
        );
        if case == "output" {
            assert_eq!(
                fs::read(fixture.archive()).required("race winner"),
                b"concurrent backup"
            );
        }
    }
}

fn configure_preimage_driver(repo: &Repository, root: &Path, case: &str) {
    let empty = root.join("empty.attributes");
    fs::write(&empty, b"").required("owned empty attributes");
    let prefix = soda_test_support::checkout_filter_command_prefix();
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

fn restore_configured_filter_preimage(case: &str) -> String {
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
    let driver = soda_test_support::checkout_filter_command_prefix();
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
    fs::write(restored.join("file.txt"), b"WORK:base\r\n").required("configured clean recipient");
    workspace_init::initialize(&restored, "configured").required("adopt recipient");
    if matches!(case, "dirty" | "opened") {
        fs::write(restored.join("file.txt"), b"WORK:local\r\n").required("configured local change");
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
        "dirty" | "opened" => Some("file.txt is already opened in a changelist"),
        "staged" => Some("file.txt: Git index state is staged"),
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
                assert_eq!(
                    fs::read(path).required("preserved configured index bytes"),
                    *bytes,
                    "staged index bytes"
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
                    b"staged\n"
                );
            } else {
                assert_eq!(
                    fs::read(path).required("preserved configured state"),
                    *bytes
                );
            }
        }
        assert_eq!(
            read_optional(&context.store.pending_path()).required("preserved owners"),
            pending,
            "{case}"
        );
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
    let receipt_case = receipt["case"]
        .as_str()
        .required("receipt case string")
        .to_owned();
    drop(head);
    drop(index);
    drop(context);
    drop(repo);
    drop(fixture);
    receipt_case
}

macro_rules! configured_filter_preimage_tests {
    ($(($name:ident, $case:literal)),* $(,)?) => {
        $(
            #[test]
            fn $name() {
                let receipt_case = restore_configured_filter_preimage($case);
                assert_eq!(receipt_case, $case);
            }
        )*
    };
}

configured_filter_preimage_tests! {
    (
        restore_configured_filter_oneshot_canonical,
        "oneshot-canonical"
    ),
    (
        restore_configured_filter_oneshot_builtin,
        "oneshot-builtin"
    ),
    (
        restore_configured_filter_oneshot_configured,
        "oneshot-configured"
    ),
    (
        restore_configured_filter_oneshot_clean_equivalent,
        "oneshot-clean-equivalent"
    ),
    (
        restore_configured_filter_process_canonical,
        "process-canonical"
    ),
    (
        restore_configured_filter_process_builtin,
        "process-builtin"
    ),
    (
        restore_configured_filter_process_configured,
        "process-configured"
    ),
    (
        restore_configured_filter_optional_smudge_failure,
        "optional-smudge-failure"
    ),
    (
        restore_configured_filter_required_smudge_failure,
        "required-smudge-failure"
    ),
    (restore_configured_filter_dirty, "dirty"),
    (restore_configured_filter_opened, "opened"),
    (restore_configured_filter_staged, "staged"),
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

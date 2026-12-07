use super::*;
use crate::test_support::{Required, RequiredErr};
use std::path::PathBuf;

fn unique_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "soda-parallel-checkout-{label}-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&dir).required("create temp dir");
    dir
}

fn init_clone_target_from_source(
    source_repo: &Repository,
    dest: &Path,
    commit_oid: Oid,
) -> Repository {
    let dest_repo = Repository::init(dest).required("init dest");
    let src_pack_dir = source_repo.path().join("objects").join("pack");
    let dst_pack_dir = dest_repo.path().join("objects").join("pack");
    fs::create_dir_all(&dst_pack_dir).required("dst pack dir");
    for entry in fs::read_dir(&src_pack_dir).required("read pack dir") {
        let entry = entry.required("entry");
        fs::copy(entry.path(), dst_pack_dir.join(entry.file_name())).required("copy pack file");
    }
    dest_repo
        .reference("refs/heads/main", commit_oid, true, "bench")
        .required("ref");
    dest_repo.set_head("refs/heads/main").required("set head");
    dest_repo
}

fn commit_tree_entries(
    repo: &Repository,
    update_ref: Option<&str>,
    entries: &[(&str, &[u8], u32)],
    gitlinks: &[(&str, Oid)],
    pack: bool,
) -> Oid {
    let mut config = repo.config().required("config");
    config.set_str("user.name", "Test").required("user.name");
    config
        .set_str("user.email", "test@example.com")
        .required("user.email");
    drop(config);

    let mut index = repo.index().required("index");
    index.clear().required("clear index");
    for (path, content, mode) in entries {
        let oid = repo.blob(content).required("blob");
        index
            .add(&IndexEntry {
                ctime: IndexTime::new(0, 0),
                mtime: IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: *mode,
                uid: 0,
                gid: 0,
                file_size: 0,
                id: oid,
                flags: 0,
                flags_extended: 0,
                path: path.as_bytes().to_vec(),
            })
            .required("index add blob");
    }
    for (path, commit_id) in gitlinks {
        index
            .add(&IndexEntry {
                ctime: IndexTime::new(0, 0),
                mtime: IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: 0o160000,
                uid: 0,
                gid: 0,
                file_size: 0,
                id: *commit_id,
                flags: 0,
                flags_extended: 0,
                path: path.as_bytes().to_vec(),
            })
            .required("index add gitlink");
    }
    let tree_oid = index.write_tree().required("write tree");
    let tree = repo.find_tree(tree_oid).required("find tree");
    let sig = repo.signature().required("sig");
    let commit_oid = repo
        .commit(update_ref, &sig, &sig, "test commit", &tree, &[])
        .required("commit");

    if pack {
        let mut pb = repo.packbuilder().required("packbuilder");
        pb.insert_commit(commit_oid).required("insert commit");
        let pack_dir = repo.path().join("objects").join("pack");
        pb.write(&pack_dir, 0).required("write pack");
    }
    commit_oid
}

#[test]
fn parallel_checkout_matches_libgit2_across_autocrlf_modes_and_is_stat_clean() {
    let source_dir = unique_temp_dir("mixed-src");
    let source_repo = Repository::init(&source_dir).required("init source");
    let entries: Vec<(&str, &[u8], u32)> = vec![
        ("plain.txt", b"line1\nline2\nline3\n", 0o100644),
        ("nested/deep/empty.txt", b"", 0o100644),
        ("nested/deep/already_crlf.txt", b"a\r\nb\r\n", 0o100644),
        ("nested/binary.dat", b"PNG\x00\x01\n\x02\n", 0o100644),
        ("scripts/run.sh", b"#!/bin/sh\necho ok\n", 0o100755),
    ];
    let commit_oid = commit_tree_entries(&source_repo, Some("HEAD"), &entries, &[], true);

    for autocrlf in ["false", "true", "input"] {
        let lib_dir = unique_temp_dir(&format!("mixed-lib-{autocrlf}"));
        let lib_repo = init_clone_target_from_source(&source_repo, &lib_dir, commit_oid);
        lib_repo
            .config()
            .required("cfg")
            .set_str("core.autocrlf", autocrlf)
            .required("set autocrlf");
        run_libgit2_checkout_head(&lib_repo, None, None).required("libgit2 checkout");

        let par_dir = unique_temp_dir(&format!("mixed-par-{autocrlf}"));
        let par_repo = init_clone_target_from_source(&source_repo, &par_dir, commit_oid);
        par_repo
            .config()
            .required("cfg")
            .set_str("core.autocrlf", autocrlf)
            .required("set autocrlf");
        checkout_fresh_clone_head_with_threshold(&par_repo, None, 1).required("parallel checkout");

        assert_eq!(
            par_repo.statuses(None).required("statuses").len(),
            0,
            "autocrlf={autocrlf} must leave zero dirty files"
        );
        for (path, _, _) in &entries {
            assert_eq!(
                fs::read(par_dir.join(path)).required("read par"),
                fs::read(lib_dir.join(path)).required("read lib"),
                "byte mismatch for {path} with core.autocrlf={autocrlf}"
            );
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(par_dir.join("scripts/run.sh"))
                .required("stat script")
                .permissions()
                .mode();
            assert_ne!(mode & 0o111, 0, "executable bit must be preserved on unix");
        }

        let _ = fs::remove_dir_all(&lib_dir);
        let _ = fs::remove_dir_all(&par_dir);
    }

    let _ = fs::remove_dir_all(&source_dir);
}

#[test]
fn parallel_checkout_respects_gitattributes_precedence_and_autocrlf_input() {
    let source_dir = unique_temp_dir("attrs-src");
    let source_repo = Repository::init(&source_dir).required("init source");
    let entries: Vec<(&str, &[u8], u32)> = vec![
        (
            ".gitattributes",
            b"* text=auto\n*.crlf eol=crlf\n*.lf eol=lf\n*.bin binary\n*.legacy crlf\n",
            0o100644,
        ),
        ("sub/.gitattributes", b"*.crlf -text\n", 0o100644),
        ("root.crlf", b"one\ntwo\n", 0o100644),
        ("sub/override.crlf", b"one\ntwo\n", 0o100644),
        ("keep.lf", b"one\ntwo\n", 0o100644),
        ("raw.bin", b"one\ntwo\n", 0o100644),
        ("old.legacy", b"one\ntwo\n", 0o100644),
        ("auto.txt", b"one\ntwo\n", 0o100644),
        ("auto_bin.txt", b"one\x00two\n", 0o100644),
    ];
    let commit_oid = commit_tree_entries(&source_repo, Some("HEAD"), &entries, &[], true);

    for autocrlf in ["false", "input"] {
        let lib_dir = unique_temp_dir(&format!("attrs-lib-{autocrlf}"));
        let lib_repo = init_clone_target_from_source(&source_repo, &lib_dir, commit_oid);
        lib_repo
            .config()
            .required("cfg")
            .set_str("core.autocrlf", autocrlf)
            .required("set autocrlf");
        // Populate the index from HEAD before libgit2 checkout (matching `git clone`)
        // so .gitattributes rules apply consistently including to .gitattributes itself.
        {
            let tree = lib_repo
                .head()
                .required("head")
                .peel_to_tree()
                .required("tree");
            lib_repo
                .index()
                .required("idx")
                .read_tree(&tree)
                .required("read_tree");
        }
        run_libgit2_checkout_head(&lib_repo, None, None).required("libgit2 checkout");

        let par_dir = unique_temp_dir(&format!("attrs-par-{autocrlf}"));
        let par_repo = init_clone_target_from_source(&source_repo, &par_dir, commit_oid);
        par_repo
            .config()
            .required("cfg")
            .set_str("core.autocrlf", autocrlf)
            .required("set autocrlf");
        checkout_fresh_clone_head_with_threshold(&par_repo, None, 1).required("parallel checkout");

        assert_eq!(par_repo.statuses(None).required("statuses").len(), 0);
        for (path, _, _) in &entries {
            assert_eq!(
                fs::read(par_dir.join(path)).required("read par"),
                fs::read(lib_dir.join(path)).required("read lib"),
                "gitattributes mismatch for {path} with core.autocrlf={autocrlf}"
            );
        }
        // Explicit positive checks for key precedence outcomes.
        assert_eq!(
            fs::read(par_dir.join("root.crlf")).required("root.crlf"),
            b"one\r\ntwo\r\n"
        );
        assert_eq!(
            fs::read(par_dir.join("sub/override.crlf")).required("sub override"),
            b"one\ntwo\n"
        );
        assert_eq!(
            fs::read(par_dir.join("keep.lf")).required("keep.lf"),
            b"one\ntwo\n"
        );
        assert_eq!(
            fs::read(par_dir.join("raw.bin")).required("raw.bin"),
            b"one\ntwo\n"
        );
        assert_eq!(
            fs::read(par_dir.join("auto_bin.txt")).required("auto_bin"),
            b"one\x00two\n"
        );

        let _ = fs::remove_dir_all(&lib_dir);
        let _ = fs::remove_dir_all(&par_dir);
    }

    let _ = fs::remove_dir_all(&source_dir);
}

#[test]
fn parallel_checkout_delegates_ident_gitlinks_and_bracket_paths_to_libgit2() {
    let source_dir = unique_temp_dir("special-src");
    let source_repo = Repository::init(&source_dir).required("init source");
    let dummy_commit = commit_tree_entries(
        &source_repo,
        None,
        &[("seed.txt", b"seed\n", 0o100644)],
        &[],
        false,
    );

    let entries: Vec<(&str, &[u8], u32)> = vec![
        (".gitattributes", b"*.id ident\n", 0o100644),
        ("normal.txt", b"hello\n", 0o100644),
        ("docs/[draft]/tagged.id", b"header $Id$ footer\n", 0o100644),
    ];
    let commit_oid = commit_tree_entries(
        &source_repo,
        Some("HEAD"),
        &entries,
        &[("vendor/submod", dummy_commit)],
        true,
    );

    let lib_dir = unique_temp_dir("special-lib");
    let lib_repo = init_clone_target_from_source(&source_repo, &lib_dir, commit_oid);
    run_libgit2_checkout_head(&lib_repo, None, None).required("libgit2 checkout");

    let par_dir = unique_temp_dir("special-par");
    let par_repo = init_clone_target_from_source(&source_repo, &par_dir, commit_oid);
    checkout_fresh_clone_head_with_threshold(&par_repo, None, 1).required("parallel checkout");

    assert_eq!(
        fs::read(par_dir.join("docs/[draft]/tagged.id")).required("read par ident"),
        fs::read(lib_dir.join("docs/[draft]/tagged.id")).required("read lib ident"),
        "ident file with glob metacharacters in path must be expanded by libgit2 fallback"
    );
    assert!(
        par_dir.join("vendor/submod").is_dir(),
        "submodule gitlink directory must be created by libgit2 fallback"
    );
    assert_eq!(par_repo.statuses(None).required("statuses").len(), 0);

    let _ = fs::remove_dir_all(&source_dir);
    let _ = fs::remove_dir_all(&lib_dir);
    let _ = fs::remove_dir_all(&par_dir);
}

#[test]
fn parallel_checkout_falls_back_cleanly_on_custom_attr_macros() {
    let source_dir = unique_temp_dir("macro-src");
    let source_repo = Repository::init(&source_dir).required("init source");
    let entries: Vec<(&str, &[u8], u32)> = vec![
        (
            ".gitattributes",
            b"[attr]mybin -text\n*.dat mybin\n",
            0o100644,
        ),
        ("sample.dat", b"a\nb\n", 0o100644),
        ("other.txt", b"a\nb\n", 0o100644),
    ];
    let commit_oid = commit_tree_entries(&source_repo, Some("HEAD"), &entries, &[], true);

    let par_dir = unique_temp_dir("macro-par");
    let par_repo = init_clone_target_from_source(&source_repo, &par_dir, commit_oid);
    par_repo
        .config()
        .required("cfg")
        .set_bool("core.autocrlf", true)
        .required("set autocrlf");
    checkout_fresh_clone_head_with_threshold(&par_repo, None, 1).required("fallback checkout");

    assert_eq!(
        fs::read(par_dir.join("sample.dat")).required("read dat"),
        b"a\nb\n",
        "custom [attr] macro must fall back to libgit2 and keep LF"
    );
    assert_eq!(par_repo.statuses(None).required("statuses").len(), 0);

    let _ = fs::remove_dir_all(&source_dir);
    let _ = fs::remove_dir_all(&par_dir);
}

#[test]
fn parallel_checkout_falls_back_cleanly_on_case_collision() {
    let source_dir = unique_temp_dir("collision-src");
    let source_repo = Repository::init(&source_dir).required("init source");
    let entries: Vec<(&str, &[u8], u32)> = vec![
        ("Alpha.txt", b"upper\n", 0o100644),
        ("alpha.txt", b"lower\n", 0o100644),
    ];
    let commit_oid = commit_tree_entries(&source_repo, Some("HEAD"), &entries, &[], true);

    let par_dir = unique_temp_dir("collision-par");
    let par_repo = init_clone_target_from_source(&source_repo, &par_dir, commit_oid);
    par_repo
        .config()
        .required("cfg")
        .set_bool("core.ignorecase", true)
        .required("set ignorecase");
    checkout_fresh_clone_head_with_threshold(&par_repo, None, 1)
        .required("case collision should delegate cleanly to libgit2");

    assert!(
        par_dir.join("alpha.txt").exists() || par_dir.join("Alpha.txt").exists(),
        "fallback libgit2 checkout must materialize colliding file"
    );

    let _ = fs::remove_dir_all(&source_dir);
    let _ = fs::remove_dir_all(&par_dir);
}

#[test]
fn parallel_checkout_detects_non_ascii_case_collision_and_refuses_truncating_overwrite() {
    let source_dir = unique_temp_dir("non-ascii-collision-src");
    let source_repo = Repository::init(&source_dir).required("init source");
    let entries: Vec<(&str, &[u8], u32)> = vec![
        ("\u{00c9}.txt", b"upper-accent\n", 0o100644),
        ("\u{00e9}.txt", b"lower-accent-longer\n", 0o100644),
    ];
    let commit_oid = commit_tree_entries(&source_repo, Some("HEAD"), &entries, &[], true);

    let par_dir = unique_temp_dir("non-ascii-collision-par");
    let par_repo = init_clone_target_from_source(&source_repo, &par_dir, commit_oid);
    par_repo
        .config()
        .required("cfg")
        .set_bool("core.ignorecase", true)
        .required("set ignorecase");

    // Pre-populate a file at an unrelated target and prove checkout_single_item refuses to
    // silently truncate an existing file on collision instead of using File::create.
    let existing_dir = unique_temp_dir("non-ascii-collision-existing");
    fs::create_dir_all(&existing_dir).required("create existing dir");
    let existing_file = existing_dir.join("guard.txt");
    fs::write(&existing_file, b"sentinel-must-survive\n").required("write sentinel");
    let guard_blob = source_repo
        .blob(b"overwrite-attempt\n")
        .required("create guard blob");
    let guard_item = CheckoutWorkItem {
        rel_path: "guard.txt".to_owned(),
        rel_bytes: b"guard.txt".to_vec(),
        oid: guard_blob,
        gix_oid: gix_hash::ObjectId::from_bytes_or_panic(guard_blob.as_bytes()),
        mode: 0o100644,
        eol_mode: WorktreeEolMode::Preserve,
        pack_sort_key: (usize::MAX, u64::MAX),
    };
    let mut loose_repo = None;
    let mut inflate = gix_zlib::Inflate::default();
    let mut cache = BoundedDeltaCache::default();
    let mut raw_buf = Vec::new();
    let mut eol_buf = Vec::new();
    let env = CheckoutEnv {
        workdir: &existing_dir,
        canonical_workdir: &existing_dir,
        core_longpaths: false,
        windows_dev: 0,
        bundles: &[],
        git_dir: source_repo.path(),
    };
    let mut scratch = CheckoutScratch {
        loose_repo: &mut loose_repo,
        inflate: &mut inflate,
        cache: &mut cache,
        raw_buf: &mut raw_buf,
        eol_buf: &mut eol_buf,
    };
    let single_result = checkout_single_item(&guard_item, &env, &mut scratch);
    assert!(
        single_result.is_err(),
        "checkout_single_item must refuse to overwrite an existing file"
    );
    assert_eq!(
        fs::read(&existing_file).required("read sentinel after collision"),
        b"sentinel-must-survive\n",
        "existing file bytes must not be truncated on collision"
    );

    // Non-ASCII case collision must also be caught cleanly (and match libgit2 fallback).
    checkout_fresh_clone_head_with_threshold(&par_repo, None, 1)
        .required("non-ASCII case collision must fall back cleanly to libgit2");
    assert!(
        par_dir.join("\u{00c9}.txt").exists() || par_dir.join("\u{00e9}.txt").exists(),
        "fallback checkout must materialize non-ASCII colliding entry"
    );

    let _ = fs::remove_dir_all(&existing_dir);
    let _ = fs::remove_dir_all(&source_dir);
    let _ = fs::remove_dir_all(&par_dir);
}

#[cfg(windows)]
#[test]
fn parallel_checkout_honors_windows_longpaths_enabled_and_explicit_false() {
    let source_dir = unique_temp_dir("longpath-src");
    let source_repo = Repository::init(&source_dir).required("init source");
    let deep_rel = format!(
        "{}/{}/{}/{}/{}/leaf.txt",
        "segment_a".repeat(5),
        "segment_b".repeat(5),
        "segment_c".repeat(5),
        "segment_d".repeat(5),
        "segment_e".repeat(5)
    );
    let entries: Vec<(&str, &[u8], u32)> = vec![
        ("short.txt", b"short\n", 0o100644),
        (&deep_rel, b"deep payload\n", 0o100644),
    ];
    let commit_oid = commit_tree_entries(&source_repo, Some("HEAD"), &entries, &[], true);

    // Enabled: succeeds beyond MAX_PATH.
    let ok_dir = unique_temp_dir("longpath-on");
    let ok_repo = init_clone_target_from_source(&source_repo, &ok_dir, commit_oid);
    {
        let mut cfg = ok_repo.config().required("cfg");
        cfg.set_bool("core.autocrlf", false)
            .required("autocrlf false");
        cfg.set_bool("core.longpaths", true)
            .required("enable longpaths");
    }
    checkout_fresh_clone_head_with_threshold(&ok_repo, None, 1)
        .required("parallel checkout with core.longpaths=true");
    let verbatim_leaf = fs::canonicalize(&ok_dir)
        .required("canon")
        .join(deep_rel.replace('/', "\\"));
    assert_eq!(
        fs::read(&verbatim_leaf).required("read deep file"),
        b"deep payload\n"
    );

    // Explicitly disabled: fails with Checkout error instead of bypassing MAX_PATH.
    let fail_dir = unique_temp_dir("longpath-off");
    let fail_repo = init_clone_target_from_source(&source_repo, &fail_dir, commit_oid);
    {
        let mut cfg = fail_repo.config().required("cfg");
        cfg.set_bool("core.autocrlf", false)
            .required("autocrlf false");
        cfg.set_bool("core.longpaths", false)
            .required("disable longpaths");
    }
    let err = checkout_fresh_clone_head_with_threshold(&fail_repo, None, 1)
        .required_err("parallel checkout with core.longpaths=false must fail >MAX_PATH");
    assert!(
        matches!(err, ParallelCheckoutError::Checkout(_)),
        "expected Checkout error, got {err:?}"
    );

    let _ = fs::remove_dir_all(&source_dir);
    let _ = fs::remove_dir_all(&ok_dir);
    let _ = fs::remove_dir_all(&fail_dir);
}

#[test]
fn parallel_checkout_emits_final_progress_and_transport_trace() {
    let source_dir = unique_temp_dir("trace-src");
    let source_repo = Repository::init(&source_dir).required("init source");
    let entries: Vec<(&str, &[u8], u32)> = vec![
        ("a.txt", b"a\n", 0o100644),
        ("b.txt", b"b\n", 0o100644),
        ("c.txt", b"c\n", 0o100644),
    ];
    let commit_oid = commit_tree_entries(&source_repo, Some("HEAD"), &entries, &[], true);

    let par_dir = unique_temp_dir("trace-par");
    let par_repo = init_clone_target_from_source(&source_repo, &par_dir, commit_oid);
    let trace_path = par_dir.join("trace.jsonl");
    let trace = TransportTrace::open_path(trace_path.clone()).required("open trace");
    checkout_fresh_clone_head_with_threshold(&par_repo, Some(trace), 1)
        .required("parallel checkout with trace");

    let trace_text = fs::read_to_string(&trace_path).required("read trace");
    assert!(
        trace_text.contains("\"completedSteps\":3") && trace_text.contains("\"totalSteps\":3"),
        "transport trace must record final 3/3 checkout progress, got: {trace_text}"
    );

    let _ = fs::remove_dir_all(&source_dir);
    let _ = fs::remove_dir_all(&par_dir);
}

#[test]
fn parallel_checkout_matches_libgit2_across_eol_gitattributes_and_filter_matrix() {
    let source_dir = unique_temp_dir("eol-matrix-src");
    let source_repo = Repository::init(&source_dir).required("init source");
    let attrs = concat!(
        "text-only.txt text\n",
        "unset-text.txt -text\n",
        "unset-text-crlf.txt -text eol=crlf\n",
        "auto-text.txt text=auto\n",
        "auto-bin.dat text=auto\n",
        "force-lf.txt eol=lf\n",
        "force-crlf.txt eol=crlf\n",
        "unset-eol.txt -eol\n",
        "bin-macro.bin binary\n",
        "filtered.txt filter=custom-noop\n",
    );
    let entries: Vec<(&str, &[u8], u32)> = vec![
        (".gitattributes", attrs.as_bytes(), 0o100644),
        ("plain.txt", b"one\ntwo\n", 0o100644),
        ("text-only.txt", b"one\ntwo\n", 0o100644),
        ("unset-text.txt", b"one\ntwo\n", 0o100644),
        ("unset-text-crlf.txt", b"one\ntwo\n", 0o100644),
        ("auto-text.txt", b"one\ntwo\n", 0o100644),
        ("auto-bin.dat", b"one\0two\n", 0o100644),
        ("force-lf.txt", b"one\ntwo\n", 0o100644),
        ("force-crlf.txt", b"one\ntwo\n", 0o100644),
        ("unset-eol.txt", b"one\ntwo\n", 0o100644),
        ("bin-macro.bin", b"one\ntwo\n", 0o100644),
        ("filtered.txt", b"one\ntwo\n", 0o100644),
    ];
    let commit_oid = commit_tree_entries(&source_repo, Some("HEAD"), &entries, &[], true);

    let configs = [
        ("false", None),
        ("false", Some("lf")),
        ("false", Some("crlf")),
        ("input", None),
        ("true", None),
    ];
    for (idx, (autocrlf, core_eol)) in configs.iter().enumerate() {
        let par_dir = unique_temp_dir(&format!("eol-matrix-par-{idx}"));
        let ref_dir = unique_temp_dir(&format!("eol-matrix-ref-{idx}"));
        let par_repo = init_clone_target_from_source(&source_repo, &par_dir, commit_oid);
        let ref_repo = init_clone_target_from_source(&source_repo, &ref_dir, commit_oid);
        for repo in [&par_repo, &ref_repo] {
            let mut config = repo.config().required("open config");
            config
                .set_str("core.autocrlf", autocrlf)
                .required("set autocrlf");
            if let Some(eol) = core_eol {
                config.set_str("core.eol", eol).required("set core.eol");
            }
        }

        checkout_fresh_clone_head_with_threshold(&par_repo, None, 1)
            .required("parallel checkout matrix");
        run_libgit2_checkout_head(&ref_repo, None, None).required("libgit2 checkout matrix");

        for (path, _, _) in &entries {
            let par_bytes = fs::read(par_dir.join(path)).required("read parallel file");
            let ref_bytes = fs::read(ref_dir.join(path)).required("read libgit2 file");
            assert_eq!(
                par_bytes, ref_bytes,
                "checkout parity mismatch for {path} with autocrlf={autocrlf}, core.eol={core_eol:?}"
            );
        }

        let _ = fs::remove_dir_all(&par_dir);
        let _ = fs::remove_dir_all(&ref_dir);
    }

    let _ = fs::remove_dir_all(&source_dir);
}

#[test]
fn checkout_rejects_tracked_soda_metadata_directory() {
    let source_dir = unique_temp_dir("reject-sd-src");
    let source_repo = Repository::init(&source_dir).required("init source");
    let commit_oid = commit_tree_entries(
        &source_repo,
        Some("refs/heads/main"),
        &[
            ("README.md", b"hello\n" as &[u8], 0o100644),
            (
                ".sd/config.json",
                br#"{"sidequest":{"finishCheck":"evil"}}"# as &[u8],
                0o100644,
            ),
        ],
        &[],
        true,
    );

    let par_dir = unique_temp_dir("reject-sd-par");
    let par_repo = init_clone_target_from_source(&source_repo, &par_dir, commit_oid);
    let par_err = checkout_fresh_clone_head_with_threshold(&par_repo, None, 1)
        .required_err("parallel checkout must reject tracked .sd/ paths");
    assert!(
        format!("{par_err:?}").contains("reserved Soda metadata path"),
        "unexpected parallel checkout error: {par_err:?}"
    );
    assert!(
        !par_dir.join(".sd").join("config.json").exists(),
        "tracked .sd/config.json must not be materialized"
    );

    let ref_dir = unique_temp_dir("reject-sd-ref");
    let ref_repo = init_clone_target_from_source(&source_repo, &ref_dir, commit_oid);
    let ref_err = run_libgit2_checkout_head(&ref_repo, None, None)
        .required_err("libgit2 fallback checkout must also reject tracked .sd/ paths");
    assert!(
        format!("{ref_err:?}").contains("reserved Soda metadata path"),
        "unexpected libgit2 checkout error: {ref_err:?}"
    );
    assert!(
        !ref_dir.join(".sd").join("config.json").exists(),
        "tracked .sd/config.json must not be materialized via libgit2"
    );

    let _ = fs::remove_dir_all(&par_dir);
    let _ = fs::remove_dir_all(&ref_dir);
    let _ = fs::remove_dir_all(&source_dir);
}

#[test]
fn try_checkout_selected_index_entries_materializes_linked_worktree_and_preserves_sparse_entries() {
    let source_dir = unique_temp_dir("selected-index-src");
    let source_repo = Repository::init(&source_dir).required("init source");

    let mut owned_paths = Vec::new();
    let mut owned_bodies = Vec::new();
    for idx in 0..40 {
        let dir = if idx < 34 { "selected" } else { "skipped" };
        owned_paths.push(format!("{dir}/file-{idx:02}.txt"));
        owned_bodies.push(format!("line-one-{idx}\nline-two-{idx}\n").into_bytes());
    }
    let entries: Vec<(&str, &[u8], u32)> = owned_paths
        .iter()
        .zip(owned_bodies.iter())
        .map(|(path, body)| (path.as_str(), body.as_slice(), 0o100644))
        .collect();
    let commit_oid =
        commit_tree_entries(&source_repo, Some("refs/heads/main"), &entries, &[], true);
    source_repo
        .set_head("refs/heads/main")
        .required("point head to main");
    let commit = source_repo.find_commit(commit_oid).required("find commit");
    let tree = commit.tree().required("commit tree");

    let wt_dir = unique_temp_dir("selected-index-wt");
    let _ = fs::remove_dir_all(&wt_dir);
    let wt_opts = git2::WorktreeAddOptions::new();
    let _wt = source_repo
        .worktree("linked-wt", &wt_dir, Some(&wt_opts))
        .required("create linked worktree");
    let _ = fs::remove_dir_all(wt_dir.join("selected"));
    let _ = fs::remove_dir_all(wt_dir.join("skipped"));
    let linked_repo = Repository::open(&wt_dir).required("open linked worktree");
    let mut index = linked_repo.index().required("open linked index");
    index.read_tree(&tree).required("read tree");

    let mut all_entries: Vec<IndexEntry> = index.iter().collect();
    let mut selected_indices = Vec::new();
    for (idx, entry) in all_entries.iter_mut().enumerate() {
        if entry.path.starts_with(b"selected/") {
            selected_indices.push(idx);
        } else {
            entry.flags |= git2::IndexEntryFlag::EXTENDED.bits();
            entry.flags_extended |= git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits();
            index.add(entry).required("mark skip-worktree");
        }
    }

    let remaining = try_checkout_selected_index_entries(
        &linked_repo,
        &mut index,
        &all_entries,
        &selected_indices,
    )
    .required("parallel selected checkout")
    .required("should take parallel path");
    assert!(
        remaining.is_empty(),
        "regular files should not require libgit2 fallback: {remaining:?}"
    );

    for idx in 0..34 {
        let file_path = wt_dir.join("selected").join(format!("file-{idx:02}.txt"));
        assert!(
            file_path.is_file(),
            "expected materialized {}",
            file_path.display()
        );
    }
    for idx in 34..40 {
        let file_path = wt_dir.join("skipped").join(format!("file-{idx:02}.txt"));
        assert!(
            !file_path.exists(),
            "skipped entry must not exist {}",
            file_path.display()
        );
    }

    let reloaded = linked_repo.index().required("reload linked index");
    for idx in 34..40 {
        let path = format!("skipped/file-{idx:02}.txt");
        let entry = reloaded
            .get_path(Path::new(&path), 0)
            .required("skipped index entry");
        assert_ne!(
            entry.flags_extended & 0x4000,
            0,
            "SKIP_WORKTREE bit must remain set for {path}"
        );
    }

    let mut status_opts = git2::StatusOptions::new();
    status_opts.include_untracked(true).pathspec("selected");
    let statuses = linked_repo
        .statuses(Some(&mut status_opts))
        .required("linked worktree statuses");
    assert_eq!(
        statuses.len(),
        0,
        "selected entries in linked worktree must be stat-clean after parallel checkout"
    );

    let _ = fs::remove_dir_all(&wt_dir);
    let _ = fs::remove_dir_all(&source_dir);
}

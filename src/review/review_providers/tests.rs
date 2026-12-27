use super::*;
use crate::dpk::{self, DpkAction, DpkFileType, DpkManifest, DpkPayloads, DpkRecord};
use crate::review_source::{ResolvedReviewSource, ReviewSourceKind};
use git2::{Repository, Signature};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct Fixture {
    root: PathBuf,
    first: Oid,
    second: Oid,
}

impl Fixture {
    fn new(name: &str) -> TestResult<Self> {
        let root = std::env::temp_dir().join(format!(
            "soda-review-provider-{name}-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root)?;
        let repository = Repository::init(&root)?;
        let first = commit(&repository, &root, "one\n", "first", None)?;
        fs::write(root.join("tracked.txt"), "two\n")?;
        let second = commit(&repository, &root, "two\n", "second", Some(first))?;
        Ok(Self {
            root,
            first,
            second,
        })
    }

    fn options(&self) -> ReviewProviderOptions {
        let mut options = ReviewProviderOptions::for_repository(&self.root, &self.root, "main");
        options.workspace_dir = self.root.join(".sd");
        options.wt_name = "main".to_owned();
        options
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn commit(
    repository: &Repository,
    root: &Path,
    content: &str,
    message: &str,
    parent: Option<Oid>,
) -> TestResult<Oid> {
    fs::write(root.join("tracked.txt"), content)?;
    let mut index = repository.index()?;
    index.add_path(Path::new("tracked.txt"))?;
    index.write()?;
    let tree_id = index.write_tree()?;
    let tree = repository.find_tree(tree_id)?;
    let signature = Signature::now("Review Test", "review@example.invalid")?;
    let parents = parent
        .as_ref()
        .map(|oid| repository.find_commit(*oid))
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
    let parent_refs = parents.iter().collect::<Vec<_>>();
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            message,
            &tree,
            &parent_refs,
        )
        .map_err(Into::into)
}

fn source(kind: ReviewSourceKind, id: &str, c: Option<&str>) -> ResolvedReviewSource {
    ResolvedReviewSource {
        kind,
        id: id.to_owned(),
        stream: None,
        c: c.map(str::to_owned),
        dpk_path: None,
    }
}

fn write_pending(root: &Path, file: OpenedFile, cl: &str) -> TestResult {
    let paths = WorkspacePaths::new(root.join(".sd"));
    let mut pending = default_pending_state("0");
    pending
        .changelists
        .get_mut(DEFAULT_CHANGELIST)
        .ok_or_else(|| std::io::Error::other("default changelist was missing"))?
        .files
        .clear();
    pending.changelists.insert(
        cl.to_owned(),
        crate::sidecar::PendingChangelist {
            description: "review".to_owned(),
            files: vec![file],
            created_at: "0".to_owned(),
            updated_at: "0".to_owned(),
            blocks: None,
        },
    );
    sidecar::write_pending(&paths.pending_path("main"), &pending)?;
    Ok(())
}

#[test]
fn working_tree_and_changelist_records_have_expected_source_shape() -> TestResult {
    let fixture = Fixture::new("worktree")?;
    let clean_bundle = create_review_providers(fixture.options()).get_bundle()?;
    assert_eq!(
        clean_bundle.first().and_then(|record| record.get("kind")),
        Some(&json!("meta"))
    );
    assert_eq!(
        clean_bundle.first().and_then(|record| record.get("head")),
        Some(&json!(fixture.second.to_string()))
    );
    let worktree_file = OpenedFile {
        workspace_path: fixture
            .root
            .join("tracked.txt")
            .to_string_lossy()
            .into_owned(),
        depot_path: "//depot/tracked.txt".to_owned(),
        action: "edit".to_owned(),
        file_type: "text".to_owned(),
        have_rev: "head".to_owned(),
        opened_at: "0".to_owned(),
        auto: None,
        moved_from: None,
    };
    write_pending(&fixture.root, worktree_file, DEFAULT_CHANGELIST)?;
    fs::write(fixture.root.join("tracked.txt"), "three\n")?;
    let providers = create_review_providers(fixture.options());
    let bundle = providers.get_bundle()?;
    let worktree_file_record = bundle
        .iter()
        .find(|record| {
            record.get("kind") == Some(&json!("file"))
                && record.get("path") == Some(&json!("tracked.txt"))
        })
        .ok_or_else(|| std::io::Error::other("worktree file record was missing"))?;
    assert_eq!(worktree_file_record.get("action"), Some(&json!("edit")));
    assert_eq!(worktree_file_record.get("type"), Some(&json!("text")));
    assert!(bundle
        .iter()
        .any(|record| record.get("kind") == Some(&json!("meta"))));
    let worktree_chunks: Vec<_> = bundle
        .iter()
        .filter(|record| record.get("kind") == Some(&json!("chunk")))
        .collect();
    assert_eq!(worktree_chunks.len(), 1, "bundle records: {bundle:?}");
    assert_eq!(worktree_chunks[0].get("path"), Some(&json!("tracked.txt")));
    assert_eq!(
        worktree_chunks[0].get("cl"),
        Some(&json!(DEFAULT_CHANGELIST))
    );

    let file = OpenedFile {
        workspace_path: fixture
            .root
            .join("tracked.txt")
            .to_string_lossy()
            .into_owned(),
        depot_path: "//depot/tracked.txt".to_owned(),
        action: "edit".to_owned(),
        file_type: "text".to_owned(),
        have_rev: "head".to_owned(),
        opened_at: "0".to_owned(),
        auto: None,
        moved_from: None,
    };
    write_pending(&fixture.root, file, "review")?;
    let mut options = fixture.options();
    options.active_diff_options.c = Some("review".to_owned());
    options.resolved_source = Some(source(
        ReviewSourceKind::Changelist,
        "review",
        Some("review"),
    ));
    let changelist = create_review_providers(options).get_bundle()?;
    assert_eq!(
        changelist
            .iter()
            .filter(|record| record.get("kind") == Some(&json!("file")))
            .count(),
        1
    );
    assert_eq!(
        changelist
            .iter()
            .find(|record| record.get("kind") == Some(&json!("meta")))
            .and_then(|record| record.get("sourceKind")),
        Some(&json!("changelist"))
    );
    Ok(())
}

#[test]
fn commit_stream_and_dpk_sources_are_read_only() -> TestResult {
    let fixture = Fixture::new("sources")?;
    let mut commit_options = fixture.options();
    commit_options.resolved_source = Some(source(
        ReviewSourceKind::Commit,
        &fixture.second.to_string(),
        Some(&fixture.second.to_string()),
    ));
    commit_options.active_diff_options.c = Some(fixture.second.to_string());
    let commit_records = create_review_providers(commit_options).get_bundle()?;
    assert!(commit_records.iter().any(|record| {
        record.get("kind") == Some(&json!("file")) && record.get("readOnly") == Some(&json!(true))
    }));

    let repository = GitRepository::discover(&fixture.root)?;
    let stream_ref = "refs/sd/streams/topic".to_string();
    repository.update_reference_cas(&stream_ref, fixture.second, None)?;
    fs::create_dir_all(fixture.root.join(".sd"))?;
    fs::write(
        fixture.root.join(".sd").join("streams.json"),
        serde_json::to_vec(&json!({
            "current": { "main": "topic" },
            "streams": { "topic": { "baseSha": fixture.first.to_string() } }
        }))?,
    )?;
    write_pending(
        &fixture.root,
        OpenedFile {
            workspace_path: fixture
                .root
                .join("tracked.txt")
                .to_string_lossy()
                .into_owned(),
            depot_path: "//depot/tracked.txt".to_owned(),
            action: "edit".to_owned(),
            file_type: "text".to_owned(),
            have_rev: "head".to_owned(),
            opened_at: "0".to_owned(),
            auto: None,
            moved_from: None,
        },
        "review",
    )?;
    let mut stream_options = fixture.options();
    stream_options.active_diff_options.stream = Some("topic".to_owned());
    stream_options.resolved_source = Some(ResolvedReviewSource {
        kind: ReviewSourceKind::Stream,
        id: "topic".to_owned(),
        stream: Some("topic".to_owned()),
        c: None,
        dpk_path: None,
    });
    let stream_records = create_review_providers(stream_options).get_bundle()?;
    assert!(stream_records.iter().any(|record| {
        record.get("kind") == Some(&json!("meta"))
            && record.get("previewKind") == Some(&json!("stream"))
    }));
    assert!(stream_records.iter().any(|record| {
        record.get("kind") == Some(&json!("file"))
            && record.get("path") == Some(&json!("tracked.txt"))
            && record.get("cl") == Some(&json!("review"))
            && record.get("oldContent") == Some(&json!("one\n"))
            && record.get("newContent") == Some(&json!("two\n"))
    }));

    fs::write(
        fixture.root.join(".sd").join("streams.json"),
        serde_json::to_vec(&json!({
            "current": { "main": "topic" },
            "streams": { "topic": {} }
        }))?,
    )?;
    // `sd stream create` records no base, so the base is the merge base with the default stream.
    Repository::open(&fixture.root)?
        .head()?
        .set_target(fixture.first, "move the default stream back")?;
    let stream_without_base = create_review_providers({
        let mut options = fixture.options();
        options.active_diff_options.stream = Some("topic".to_owned());
        options.resolved_source = Some(ResolvedReviewSource {
            kind: ReviewSourceKind::Stream,
            id: "topic".to_owned(),
            stream: Some("topic".to_owned()),
            c: None,
            dpk_path: None,
        });
        options
    })
    .get_bundle()?;
    assert!(stream_without_base.iter().any(|record| {
        record.get("kind") == Some(&json!("file"))
            && record.get("path") == Some(&json!("tracked.txt"))
            && record.get("cl") == Some(&json!("review"))
            && record.get("action") == Some(&json!("edit"))
            && record.get("oldContent") == Some(&json!("one\n"))
            && record.get("newContent") == Some(&json!("two\n"))
    }));
    let mut absent = fixture.options();
    absent.active_diff_options.stream = Some("absent".to_owned());
    let Err(error) = create_review_providers(absent).get_manifest() else {
        return Err(std::io::Error::other("an unknown stream must not show HEAD").into());
    };
    assert!(
        error.to_string().contains("unknown stream absent"),
        "{error}"
    );

    let archive = DpkManifest::new(
        "soda",
        "review",
        "client",
        1_757_000_000,
        vec!["dpk review".to_owned()],
        vec![DpkRecord::new(
            1,
            DpkAction::Edit,
            DpkFileType::Text,
            "//depot/tracked.txt",
            1,
            "tracked.txt",
            DpkPayloads::new(Some(b"one\n".to_vec()), Some(b"two\n".to_vec()), None),
        )],
    );
    let dpk_path = fixture.root.join("review.dpk");
    dpk::write_archive(&dpk_path, &archive)?;
    let mut dpk_options = fixture.options();
    dpk_options.resolved_source = Some(ResolvedReviewSource {
        kind: ReviewSourceKind::Dpk,
        id: "review.dpk".to_owned(),
        stream: None,
        c: None,
        dpk_path: Some(dpk_path.to_string_lossy().into_owned()),
    });
    let conflict = json!({
        "version": 3,
        "conflicts": [{
            "path": "tracked.txt",
            "cls": ["default"],
            "createdAt": "2026-09-29T00:00:00.000Z",
            "origin": "carry",
            "currentRef": {"ref": "refs/heads/main", "name": "main", "kind": "branch", "location": "local", "current": true, "commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
            "otherRef": {"ref": "refs/heads/topic", "name": "topic", "kind": "branch", "location": "local", "current": false, "commit": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"},
            "base": "b25lCg==",
            "ours": "dHdvCg==",
            "theirs": "dGhyZWUK"
        }]
    });
    fs::write(
        WorkspacePaths::new(fixture.root.join(".sd")).conflicts_path("main"),
        serde_json::to_vec(&conflict)?,
    )?;
    let dpk_records = create_review_providers(dpk_options).get_bundle()?;
    assert_eq!(
        dpk_records
            .iter()
            .find(|record| record.get("kind") == Some(&json!("meta")))
            .and_then(|record| record.get("sourceKind")),
        Some(&json!("dpk"))
    );
    assert!(dpk_records.iter().any(|record| {
        record.get("kind") == Some(&json!("meta"))
            && record.get("archive") == Some(&json!(dpk_path.to_string_lossy().into_owned()))
            && record.get("description") == Some(&json!("dpk review"))
            && record.get("readOnly") == Some(&json!(true))
    }));
    assert!(dpk_records.iter().any(|record| {
        record.get("kind") == Some(&json!("file"))
            && record.get("path") == Some(&json!("tracked.txt"))
            && record.get("readOnly") == Some(&json!(true))
    }));
    assert!(dpk_records
        .iter()
        .any(|record| record.get("kind") == Some(&json!("merge"))));
    Ok(())
}

#[test]
fn blame_merge_preview_and_history_alias_behavior_match_provider_contract() -> TestResult {
    let fixture = Fixture::new("surfaces")?;
    fs::write(fixture.root.join("tracked.txt"), "three\n")?;
    write_pending(
        &fixture.root,
        OpenedFile {
            workspace_path: fixture
                .root
                .join("tracked.txt")
                .to_string_lossy()
                .into_owned(),
            depot_path: "//depot/tracked.txt".to_owned(),
            action: "edit".to_owned(),
            file_type: "text".to_owned(),
            have_rev: "head".to_owned(),
            opened_at: "0".to_owned(),
            auto: None,
            moved_from: None,
        },
        "default",
    )?;
    let mut options = fixture.options();
    options.active_diff_options.c = Some("default".to_owned());
    let providers = create_review_providers(options.clone());
    let default_file = providers
        .get_file("tracked.txt", DEFAULT_CHANGELIST)?
        .ok_or_else(|| std::io::Error::other("default changelist file was unavailable"))?;
    assert!(default_file.iter().any(|record| {
        record.get("kind") == Some(&json!("file"))
            && record.get("cl") == Some(&json!(DEFAULT_CHANGELIST))
            && record.get("newContent") == Some(&json!("three\n"))
    }));
    let blame = providers
        .get_blame("tracked.txt", "default", "new")?
        .ok_or_else(|| std::io::Error::other("blame was unavailable"))?;
    assert_eq!(blame.len(), 1);
    assert_eq!(
        (blame[0].line, blame[0].sha.as_str()),
        (1, "0000000000000000000000000000000000000000")
    );
    assert_eq!(
        (blame[0].author.as_str(), blame[0].email.as_str()),
        ("", "")
    );

    let paths = WorkspacePaths::new(fixture.root.join(".sd"));
    let conflict = json!({
        "version": 3,
        "conflicts": [{
            "path": "tracked.txt",
            "cls": ["default"],
            "createdAt": "2026-09-29T00:00:00.000Z",
            "origin": "carry",
            "currentRef": {"ref": "refs/heads/main", "name": "main", "kind": "branch", "location": "local", "current": true, "commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
            "otherRef": {"ref": "refs/heads/topic", "name": "topic", "kind": "branch", "location": "local", "current": false, "commit": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"},
            "base": "b25lCg==",
            "ours": "dHdvCg==",
            "theirs": "dGhyZWUK",
        }]
    });
    fs::write(paths.conflicts_path("main"), serde_json::to_vec(&conflict)?)?;
    let merge = providers.get_bundle()?;
    assert!(merge
        .iter()
        .any(|record| record.get("kind") == Some(&json!("merge"))));

    let mut preview = fixture.options();
    preview.committed_preview_mode = true;
    preview.active_diff_options.c = Some(fixture.second.to_string());
    preview.resolved_source = Some(source(
        ReviewSourceKind::Commit,
        &fixture.second.to_string(),
        Some(&fixture.second.to_string()),
    ));
    let preview_provider = create_review_providers(preview);
    assert!(preview_provider
        .get_file("tracked.txt", "default")?
        .is_none());
    let preview_bundle = preview_provider.get_bundle()?;
    assert!(preview_bundle.iter().any(|record| {
        record.get("kind") == Some(&json!("file"))
            && record.get("readOnly") == Some(&json!(true))
            && record.get("newContent") == Some(&json!("two\n"))
    }));
    assert!(preview_bundle.iter().any(|record| {
        record.get("kind") == Some(&json!("meta"))
            && record.get("previewKind") == Some(&json!("commit"))
    }));

    let mut history = fixture.options();
    history.ellipsis_alias = true;
    history.history_depth = 2;
    let history_provider = create_review_providers(history);
    assert_eq!(
        history_provider
            .get_sources()?
            .ok_or_else(|| std::io::Error::other("history alias was unavailable"))?
            .len(),
        2
    );
    assert!(history_provider
        .get_source(&fixture.second.to_string())?
        .is_some());
    Ok(())
}

#[test]
fn merge_records_project_each_conflict_and_its_decision() -> TestResult {
    let fixture = Fixture::new("merge-chunks")?;
    let paths = WorkspacePaths::new(fixture.root.join(".sd"));
    let first_id = "2aa5a044316fef5200fea83f8712c2fd358fef2d";
    let second_id = "60b29b5dd7f80b16c4211c8ea70fddfaa575d105";
    let conflicts = json!({
        "version": 3,
        "conflicts": [{
            "path": "tracked.txt",
            "cls": ["default"],
            "createdAt": "2026-09-29T00:00:00.000Z",
            "origin": "carry",
            "currentRef": {"ref": "refs/heads/main", "name": "main", "kind": "branch", "location": "local", "current": true, "commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
            "otherRef": {"ref": "refs/heads/topic", "name": "topic", "kind": "branch", "location": "local", "current": false, "commit": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"},
            "base": "dG9wCk9SSUcKbWlkCk9SSUcyCmJvdAo=",
            "ours": "dG9wCkFBQQptaWQKWFhYCmJvdAo=",
            "theirs": "dG9wCkJCQgptaWQKWVlZCmJvdAo=",
            "decisions": {first_id: {"kind": "take-ref", "ref": "ours"}}
        }]
    });
    fs::create_dir_all(
        paths
            .conflicts_path("main")
            .parent()
            .ok_or_else(|| std::io::Error::other("conflicts path has no parent"))?,
    )?;
    fs::write(
        paths.conflicts_path("main"),
        serde_json::to_vec(&conflicts)?,
    )?;

    let records = create_review_providers(fixture.options()).get_bundle()?;
    let merge = records
        .iter()
        .find(|record| record.get("kind") == Some(&json!("merge")))
        .ok_or_else(|| std::io::Error::other("merge header was missing"))?;
    assert_eq!(merge.get("total"), Some(&json!(2)));
    assert_eq!(merge.get("unresolved"), Some(&json!(1)));
    let chunks: Vec<_> = records
        .iter()
        .filter(|record| record.get("kind") == Some(&json!("mergeChunk")))
        .collect();
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0].get("chunk"), Some(&json!(first_id)));
    assert_eq!(chunks[0].get("ordinal"), Some(&json!(0)));
    assert_eq!(chunks[0].get("base"), Some(&json!("ORIG\n")));
    assert_eq!(chunks[0].get("current"), Some(&json!("AAA\n")));
    assert_eq!(chunks[0].get("other"), Some(&json!("BBB\n")));
    assert_eq!(chunks[0].get("status"), Some(&json!("resolved")));
    assert_eq!(chunks[0].get("accepted"), Some(&json!("refs/heads/main")));
    assert_eq!(chunks[1].get("chunk"), Some(&json!(second_id)));
    assert_eq!(chunks[1].get("ordinal"), Some(&json!(1)));
    assert_eq!(chunks[1].get("status"), Some(&json!("unresolved")));
    assert_eq!(chunks[1].get("accepted"), Some(&Value::Null));

    let invalid = json!({
        "version": 3,
        "conflicts": [{
            "path": "tracked.txt",
            "cls": ["default"],
            "createdAt": "2026-09-29T00:00:00.000Z",
            "origin": "carry",
            "base": "dG9wCk9SSUcKbWlkCk9SSUcyCmJvdAo=",
            "ours": "dG9wCkFBQQptaWQKWFhYCmJvdAo=",
            "theirs": "dG9wCkJCQgptaWQKWVlZCmJvdAo=",
            "decisions": {first_id: {"kind": "take-ref", "ref": "missing"}}
        }]
    });
    fs::write(paths.conflicts_path("main"), serde_json::to_vec(&invalid)?)?;
    let error = match create_review_providers(fixture.options()).get_bundle() {
        Ok(_) => return Err(std::io::Error::other("invalid positional ref was accepted").into()),
        Err(error) => error,
    };
    let message = error.to_string();
    assert!(message.contains("conflicts[0].decisions"));
    assert!(message.contains("is invalid"));
    Ok(())
}

#[test]
fn blame_reports_missing_and_unsupported_sides() -> TestResult {
    let fixture = Fixture::new("blame-errors")?;
    let providers = create_review_providers(fixture.options());
    let missing = match providers.get_blame("missing.txt", "default", "new") {
        Ok(_) => return Err(std::io::Error::other("missing blame path was accepted").into()),
        Err(error) => error,
    };
    assert_eq!(
        missing.to_string(),
        "vdiff blame is unavailable for missing.txt in default"
    );
    write_pending(
        &fixture.root,
        OpenedFile {
            workspace_path: fixture
                .root
                .join("tracked.txt")
                .to_string_lossy()
                .into_owned(),
            depot_path: "//depot/tracked.txt".to_owned(),
            action: "edit".to_owned(),
            file_type: "text".to_owned(),
            have_rev: "head".to_owned(),
            opened_at: "0".to_owned(),
            auto: None,
            moved_from: None,
        },
        "default",
    )?;
    let unsupported = providers.get_blame("tracked.txt", "default", "unknown");
    let unsupported = match unsupported {
        Ok(_) => return Err(std::io::Error::other("unsupported blame side was accepted").into()),
        Err(error) => error,
    };
    assert_eq!(
        unsupported.to_string(),
        "vdiff blame is unsupported for unknown side of tracked.txt"
    );
    Ok(())
}

#[test]
fn mixed_case_opened_adds_and_deletes_resolve_without_missing_text() -> TestResult {
    let fixture = Fixture::new("mixed-case-add-delete")?;
    let repository = Repository::open(&fixture.root)?;
    fs::write(fixture.root.join("MixedCaseDeleted.txt"), "before delete\n")?;
    let head = repository.head()?.peel_to_commit()?;
    let mut index = repository.index()?;
    index.add_path(Path::new("MixedCaseDeleted.txt"))?;
    index.write()?;
    let tree = repository.find_tree(index.write_tree()?)?;
    let signature = Signature::now("Review Test", "review@example.invalid")?;
    let head_oid = repository.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "add mixed case file",
        &tree,
        &[&head],
    )?;
    fs::remove_file(fixture.root.join("MixedCaseDeleted.txt"))?;
    fs::write(fixture.root.join("MixedCaseAdded.txt"), "brand new\n")?;

    let paths = WorkspacePaths::new(fixture.root.join(".sd"));
    let mut state = default_pending_state("0");
    let default_cl = state
        .changelists
        .get_mut(DEFAULT_CHANGELIST)
        .ok_or_else(|| std::io::Error::other("default changelist missing"))?;
    default_cl.files.push(OpenedFile {
        workspace_path: fixture
            .root
            .join("MixedCaseAdded.txt")
            .to_string_lossy()
            .into_owned(),
        depot_path: "//depot/mixedcaseadded.txt".to_owned(),
        action: "add".to_owned(),
        file_type: "text".to_owned(),
        have_rev: "0".to_owned(),
        opened_at: "0".to_owned(),
        auto: Some(true),
        moved_from: None,
    });
    default_cl.files.push(OpenedFile {
        workspace_path: "MixedCaseDeleted.txt".to_owned(),
        depot_path: "//depot/mixedcasedeleted.txt".to_owned(),
        action: "delete".to_owned(),
        file_type: "text".to_owned(),
        have_rev: "head".to_owned(),
        opened_at: "0".to_owned(),
        auto: Some(true),
        moved_from: None,
    });
    sidecar::write_pending(&paths.pending_path("main"), &state)?;

    let providers = create_review_providers(fixture.options());
    let manifest = providers.get_manifest()?;
    let manifest_paths: Vec<String> = manifest
        .iter()
        .filter(|record| record.get("kind") == Some(&json!("file")))
        .filter_map(|record| {
            record
                .get("path")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    assert_eq!(
        manifest_paths,
        vec![
            "MixedCaseAdded.txt".to_owned(),
            "MixedCaseDeleted.txt".to_owned()
        ]
    );

    let added = providers
        .get_file("MixedCaseAdded.txt", DEFAULT_CHANGELIST)?
        .unwrap_or_default();
    let added_record = added
        .into_iter()
        .find(|record| record.get("kind") == Some(&json!("file")))
        .ok_or_else(|| std::io::Error::other("added file record was missing"))?;
    let added_view = crate::review_display::project_captured_file(&Value::Object(added_record))?;
    assert_eq!(added_view.notice, None);
    assert_eq!(added_view.old.text(), "");
    assert_eq!(added_view.new.text(), "brand new\n");

    let deleted = providers
        .get_file("MixedCaseDeleted.txt", DEFAULT_CHANGELIST)?
        .unwrap_or_default();
    let deleted_record = deleted
        .into_iter()
        .find(|record| record.get("kind") == Some(&json!("file")))
        .ok_or_else(|| std::io::Error::other("deleted file record was missing"))?;
    let deleted_view =
        crate::review_display::project_captured_file(&Value::Object(deleted_record))?;
    assert_eq!(deleted_view.notice, None);
    assert_eq!(deleted_view.old.text(), "before delete\n");
    assert_eq!(deleted_view.new.text(), "");

    // Also verify commit-OID have_rev resolves the file's blob instead of failing read_blob.
    let mut commit_rev_state = default_pending_state("0");
    commit_rev_state
        .changelists
        .get_mut(DEFAULT_CHANGELIST)
        .ok_or_else(|| std::io::Error::other("default changelist missing"))?
        .files
        .push(OpenedFile {
            workspace_path: "MixedCaseDeleted.txt".to_owned(),
            depot_path: "//depot/mixedcasedeleted.txt".to_owned(),
            action: "delete".to_owned(),
            file_type: "text".to_owned(),
            have_rev: head_oid.to_string(),
            opened_at: "0".to_owned(),
            auto: None,
            moved_from: None,
        });
    sidecar::write_pending(&paths.pending_path("main"), &commit_rev_state)?;
    let commit_deleted = providers
        .get_file("MixedCaseDeleted.txt", DEFAULT_CHANGELIST)?
        .unwrap_or_default();
    let commit_deleted_record = commit_deleted
        .into_iter()
        .find(|record| record.get("kind") == Some(&json!("file")))
        .ok_or_else(|| std::io::Error::other("commit have_rev deleted record was missing"))?;
    let commit_deleted_view =
        crate::review_display::project_captured_file(&Value::Object(commit_deleted_record))?;
    assert_eq!(commit_deleted_view.notice, None);
    assert_eq!(commit_deleted_view.old.text(), "before delete\n");
    Ok(())
}

#[test]
fn stream_overlay_edited_file_absent_from_base_projects_as_added() -> TestResult {
    let fixture = Fixture::new("stream-overlay-add")?;
    let repository = Repository::open(&fixture.root)?;
    fs::write(fixture.root.join("stream_only.txt"), "v1\n")?;
    let head = repository.head()?.peel_to_commit()?;
    let mut index = repository.index()?;
    index.add_path(Path::new("stream_only.txt"))?;
    index.write()?;
    let tree = repository.find_tree(index.write_tree()?)?;
    let signature = Signature::now("Review Test", "review@example.invalid")?;
    let stream_tip = repository.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "add stream_only",
        &tree,
        &[&head],
    )?;
    let git_repo = GitRepository::discover(&fixture.root)?;
    git_repo.update_reference_cas("refs/sd/streams/topic", stream_tip, None)?;
    fs::create_dir_all(fixture.root.join(".sd"))?;
    fs::write(
        fixture.root.join(".sd").join("streams.json"),
        serde_json::to_vec(&json!({
            "current": { "main": "topic" },
            "streams": { "topic": { "baseSha": fixture.second.to_string() } }
        }))?,
    )?;
    fs::write(fixture.root.join("stream_only.txt"), "v2\n")?;
    write_pending(
        &fixture.root,
        OpenedFile {
            workspace_path: "stream_only.txt".to_owned(),
            depot_path: "//depot/stream_only.txt".to_owned(),
            action: "edit".to_owned(),
            file_type: "text".to_owned(),
            have_rev: "head".to_owned(),
            opened_at: "0".to_owned(),
            auto: None,
            moved_from: None,
        },
        DEFAULT_CHANGELIST,
    )?;
    let mut options = fixture.options();
    options.active_diff_options.stream = Some("topic".to_owned());
    options.resolved_source = Some(ResolvedReviewSource {
        kind: ReviewSourceKind::Stream,
        id: "topic".to_owned(),
        stream: Some("topic".to_owned()),
        c: None,
        dpk_path: None,
    });
    let records = create_review_providers(options)
        .get_file("stream_only.txt", DEFAULT_CHANGELIST)?
        .unwrap_or_default();
    let file_record = records
        .into_iter()
        .find(|record| record.get("kind") == Some(&json!("file")))
        .ok_or_else(|| std::io::Error::other("stream overlay file record was missing"))?;
    assert_eq!(file_record.get("action"), Some(&json!("add")));
    let view = crate::review_display::project_captured_file(&Value::Object(file_record))?;
    assert_eq!(view.notice, None);
    assert_eq!(view.old.text(), "");
    assert_eq!(view.new.text(), "v2\n");
    Ok(())
}

#[test]
fn review_providers_exclude_phantom_dirty_files_in_worktree_and_default_changelist() -> TestResult {
    let fixture = Fixture::new("review-phantom-dirty")?;
    let repository = Repository::open(&fixture.root)?;
    repository.config()?.set_bool("core.autocrlf", false)?;
    fs::write(fixture.root.join("phantom.txt"), "unchanged\n")?;
    fs::write(fixture.root.join("real.txt"), "before\n")?;
    let head = repository.head()?.peel_to_commit()?;
    let mut index = repository.index()?;
    index.add_path(Path::new("phantom.txt"))?;
    index.add_path(Path::new("real.txt"))?;
    index.write()?;
    let tree = repository.find_tree(index.write_tree()?)?;
    let signature = Signature::now("Review Test", "review@example.invalid")?;
    repository.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "add phantom and real files",
        &tree,
        &[&head],
    )?;
    drop(tree);
    drop(head);

    let mut stale = index
        .get_path(Path::new("phantom.txt"), 0)
        .ok_or_else(|| std::io::Error::other("phantom.txt missing from index"))?;
    stale.mtime = git2::IndexTime::new(1, 0);
    stale.file_size = 999;
    index.add(&stale)?;
    index.write()?;
    drop(index);
    drop(repository);

    fs::write(fixture.root.join("real.txt"), "after\n")?;

    let worktree_manifest = create_review_providers(fixture.options()).get_manifest()?;
    let worktree_paths: Vec<&str> = worktree_manifest
        .iter()
        .filter(|record| record.get("kind") == Some(&json!("file")))
        .filter_map(|record| record.get("path").and_then(Value::as_str))
        .collect();
    assert_eq!(
        worktree_paths,
        vec!["real.txt"],
        "worktree vdiff/tdiff manifest must exclude phantom-dirty path"
    );

    let mut default_cl_options = fixture.options();
    default_cl_options.active_diff_options.c = Some(DEFAULT_CHANGELIST.to_owned());
    default_cl_options.resolved_source = Some(ResolvedReviewSource {
        kind: ReviewSourceKind::Changelist,
        id: DEFAULT_CHANGELIST.to_owned(),
        stream: None,
        c: Some(DEFAULT_CHANGELIST.to_owned()),
        dpk_path: None,
    });
    let cl_manifest = create_review_providers(default_cl_options).get_manifest()?;
    let cl_paths: Vec<&str> = cl_manifest
        .iter()
        .filter(|record| record.get("kind") == Some(&json!("file")))
        .filter_map(|record| record.get("path").and_then(Value::as_str))
        .collect();
    assert_eq!(
        cl_paths,
        vec!["real.txt"],
        "default-changelist vdiff/tdiff manifest must exclude phantom-dirty path"
    );
    Ok(())
}

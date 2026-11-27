#[cfg(windows)]
mod windows {
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    use git2::{IndexAddOption, Repository, Signature};
    use indexmap::IndexMap;
    use serde_json::Value;
    use soda_rs::sidecar::{
        self, ChunkAssignment, OpenedFile, PendingChangelist, PendingState, PENDING_VERSION,
    };
    use soda_rs::workspace_paths::WorkspacePaths;
    use uuid::Uuid;

    const EDIT_BYTES: &[u8] = b"canonical edit bytes\n";
    const ADD_BYTES: &[u8] = b"canonical add bytes\n";
    const SETTINGS_BYTES: &[u8] = b"settings edited outside the cleanup owner\n";
    const ALREADY_HEAD_ERROR: &str =
        "soda: changelist already matches HEAD; closed the pending files without a new commit";

    struct DisposableRepository {
        root: PathBuf,
    }

    impl DisposableRepository {
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("soda-legacy-recovery-{}", Uuid::new_v4()));
            fs::create_dir(&root).expect("create disposable Git repository");
            Self { root }
        }

        fn root(&self) -> &Path {
            &self.root
        }
    }

    impl Drop for DisposableRepository {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.root) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    let message = format!(
                        "could not remove disposable Git repository {}: {error}",
                        self.root.display()
                    );
                    if std::thread::panicking() {
                        eprintln!("{message}");
                    } else {
                        panic!("{message}");
                    }
                }
            }
        }
    }

    fn opened_file(
        workspace_path: &str,
        depot_path: &str,
        action: &str,
        have_rev: &str,
    ) -> OpenedFile {
        OpenedFile {
            workspace_path: workspace_path.into(),
            depot_path: depot_path.into(),
            action: action.into(),
            file_type: "text".into(),
            have_rev: have_rev.into(),
            opened_at: "fixture-time".into(),
            auto: None,
            moved_from: None,
        }
    }

    fn changelist(description: &str, files: Vec<OpenedFile>) -> PendingChangelist {
        PendingChangelist {
            description: description.into(),
            files,
            created_at: "fixture-created".into(),
            updated_at: "fixture-updated".into(),
            blocks: None,
        }
    }

    fn case_edit_file() -> OpenedFile {
        opened_file("CaseEdit.txt", "//depot/CaseEdit.txt", "edit", "head")
    }

    fn fixture_pending() -> PendingState {
        let changelists = IndexMap::from([
            (
                "recovery".into(),
                changelist(
                    "close already-HEAD aliases",
                    vec![
                        opened_file("caseedit.txt", "//depot/CaseEdit.txt", "edit", "head"),
                        opened_file("caseadd.txt", "//depot/CaseAdd.txt", "add", "0"),
                    ],
                ),
            ),
            (
                "legacy".into(),
                changelist("legacy duplicate owner", vec![case_edit_file()]),
            ),
            (
                "partial".into(),
                changelist("partial edit owner", vec![case_edit_file()]),
            ),
            (
                "unrelated".into(),
                changelist(
                    "unrelated settings owner",
                    vec![opened_file(
                        "settings.txt",
                        "//depot/settings.txt",
                        "edit",
                        "head",
                    )],
                ),
            ),
        ]);
        let chunk_ownership = std::collections::BTreeMap::from([(
            "CaseEdit.txt".into(),
            vec![ChunkAssignment {
                head_start: 0,
                head_lines: 1,
                cl: "partial".into(),
                sig: None,
            }],
        )]);
        PendingState {
            version: PENDING_VERSION,
            changelists,
            chunk_ownership: Some(chunk_ownership),
            ownership: None,
            transition: None,
        }
    }

    fn commit_fixture(root: &Path) -> git2::Oid {
        let repository = Repository::init(root).expect("initialize disposable Git repository");
        fs::write(root.join("CaseEdit.txt"), EDIT_BYTES).expect("write canonical edit file");
        fs::write(root.join("CaseAdd.txt"), ADD_BYTES).expect("write canonical add file");
        fs::write(root.join("settings.txt"), b"settings at HEAD\n").expect("write settings file");

        let mut index = repository.index().expect("open fixture Git index");
        index
            .add_all(
                ["CaseEdit.txt", "CaseAdd.txt", "settings.txt"],
                IndexAddOption::DEFAULT,
                None,
            )
            .expect("stage fixture files");
        index.write().expect("write fixture Git index");
        let tree_id = index.write_tree().expect("write fixture Git tree");
        let tree = repository
            .find_tree(tree_id)
            .expect("read fixture Git tree");
        let signature = Signature::now("Soda recovery fixture", "fixture@example.invalid")
            .expect("create fixture Git signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "legacy recovery fixture",
                &tree,
                &[],
            )
            .expect("commit fixture Git tree")
    }

    fn head_oid(repository: &Repository) -> git2::Oid {
        repository
            .head()
            .expect("read fixture HEAD")
            .target()
            .expect("fixture HEAD has no target")
    }

    #[test]
    fn already_head_legacy_alias_recovery_preserves_source_and_other_owners() {
        let fixture = DisposableRepository::new();
        let root = fixture.root();
        let original_head = commit_fixture(root);
        fs::write(root.join("settings.txt"), SETTINGS_BYTES).expect("edit unrelated settings file");
        soda_rs::workspace_init::initialize(root, "fixture-init")
            .expect("initialize native fixture workspace");
        let paths = WorkspacePaths::from_repo_root(root);
        let pending_path = paths.pending_path("main");
        let original_pending = fixture_pending();
        sidecar::write_pending(&pending_path, &original_pending)
            .expect("seed fixture pending sidecar");
        soda_rs::config::run_cli(
            root,
            &[
                "set".to_owned(),
                "commit.blocked".to_owned(),
                "true".to_owned(),
            ],
        )
        .expect("block new commits while preserving already-HEAD cleanup");

        let mut expected_pending = original_pending;
        expected_pending
            .changelists
            .retain(|name, _| name == "partial" || name == "unrelated");
        let output = soda_rs::render_at(
            root,
            [
                "submit",
                "-c",
                "recovery",
                "-d",
                "Close already-HEAD aliases",
            ],
        );
        let observed_error = serde_json::from_str::<Value>(&output.stdout)
            .ok()
            .and_then(|value| value.get("error")?.as_str().map(str::to_owned));
        let observed_pending = sidecar::read_pending(
            &pending_path,
            soda_rs::workspace::default_pending_state("fallback"),
        )
        .ok();
        let observed = (
            output.exit_code,
            observed_error,
            head_oid(&Repository::open(root).expect("reopen fixture Git repository")),
            observed_pending,
            fs::read(root.join("CaseEdit.txt")).ok(),
            fs::read(root.join("CaseAdd.txt")).ok(),
            fs::read(root.join("settings.txt")).ok(),
        );
        let expected = (
            1,
            Some(ALREADY_HEAD_ERROR.to_owned()),
            original_head,
            Some((expected_pending, true)),
            Some(EDIT_BYTES.to_vec()),
            Some(ADD_BYTES.to_vec()),
            Some(SETTINGS_BYTES.to_vec()),
        );

        assert_eq!(
            observed,
            expected,
            "already-HEAD cleanup must remove the stale add and consumed sibling without changing Git or another owner's state"
        );
    }
}

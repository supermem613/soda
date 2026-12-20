use super::*;
use crate::test_support::Required;
use git2::{Repository, RepositoryInitOptions, Signature};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

struct UniqueTempRepository {
    root: PathBuf,
}

impl UniqueTempRepository {
    fn new() -> Self {
        let root = std::env::temp_dir()
            .join("soda-auto-discover")
            .join(Uuid::new_v4().to_string());
        fs::create_dir_all(&root).required("create test repository directory");

        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let repository =
            Repository::init_opts(&root, &options).required("initialize test repository");
        let mut config = repository.config().required("open test repository config");
        config
            .set_str("core.autocrlf", "false")
            .required("disable test repository autocrlf");
        config
            .set_str("core.eol", "lf")
            .required("set test repository eol");
        config
            .set_str("user.name", "Soda Status Test")
            .required("set test repository user name");
        config
            .set_str("user.email", "soda-status@example.invalid")
            .required("set test repository user email");

        for name in ["clean.txt", "edit.txt", "delete.txt", "staged.txt"] {
            fs::write(root.join(name), format!("{name}\n")).required("write initial tracked file");
        }

        let mut index = repository.index().required("open test repository index");
        for name in ["clean.txt", "edit.txt", "delete.txt", "staged.txt"] {
            index
                .add_path(Path::new(name))
                .required("add initial tracked file");
        }
        index.write().required("write initial test index");

        let tree_id = index.write_tree().required("write initial test tree");
        let tree = repository
            .find_tree(tree_id)
            .required("find initial test tree");
        let signature = Signature::now("Soda Status Test", "soda-status@example.invalid")
            .required("create test signature");
        repository
            .commit(
                Some("refs/heads/main"),
                &signature,
                &signature,
                "initial status fixture",
                &tree,
                &[],
            )
            .required("create initial test commit");
        repository
            .set_head("refs/heads/main")
            .required("set test repository head");
        repository
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .required("check out initial test commit");

        Self { root }
    }
}

impl Drop for UniqueTempRepository {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn scoped_status_scan_plan_probes_clean_modified_deleted() {
    let fixture = UniqueTempRepository::new();
    fs::write(fixture.root.join("edit.txt"), "edited\n").required("modify edit.txt");
    fs::remove_file(fixture.root.join("delete.txt")).required("delete delete.txt");

    let repository = crate::git_engine::GitRepository::discover(&fixture.root)
        .required("discover status fixture");
    let specs = vec![
        "clean.txt".to_owned(),
        "edit.txt".to_owned(),
        "delete.txt".to_owned(),
    ];
    let plan = scoped_status_scan_plan(&repository, &specs).required("scan scoped status");

    assert_eq!(
        plan.fallback,
        Vec::<String>::new(),
        "known tracked paths should not need a Git status scan"
    );
    assert_eq!(
        plan.changes,
        vec![
            ("edit.txt".to_owned(), git2::Status::WT_MODIFIED),
            ("delete.txt".to_owned(), git2::Status::WT_DELETED),
        ]
    );
}

#[test]
fn scoped_status_scan_plan_retains_staged_and_untracked_fallback() {
    let fixture = UniqueTempRepository::new();
    fs::write(fixture.root.join("staged.txt"), "staged changed\n").required("modify staged.txt");

    let native = Repository::open(&fixture.root).required("open staged status fixture");
    let mut index = native.index().required("open staged status fixture index");
    index
        .add_path(Path::new("staged.txt"))
        .required("stage staged.txt");
    index.write().required("write staged status fixture index");
    fs::write(fixture.root.join("untracked.txt"), "untracked\n").required("write untracked.txt");

    let repository = crate::git_engine::GitRepository::discover(&fixture.root)
        .required("discover staged status fixture");
    let specs = vec!["staged.txt".to_owned(), "untracked.txt".to_owned()];
    let plan =
        scoped_status_scan_plan(&repository, &specs).required("scan staged and untracked status");

    assert!(plan.changes.is_empty());
    assert_eq!(plan.fallback, specs);
}

#[test]
fn scoped_status_scan_plan_keeps_one_tracked_path_on_status_fallback() {
    let fixture = UniqueTempRepository::new();
    fs::write(fixture.root.join("edit.txt"), "edited\n").required("modify edit.txt");

    let repository = crate::git_engine::GitRepository::discover(&fixture.root)
        .required("discover one-path status fixture");
    let plan = scoped_status_scan_plan(&repository, &["edit.txt".to_owned()])
        .required("scan one scoped path");

    assert!(
        plan.changes.is_empty(),
        "one scoped path must stay on the status scan"
    );
    assert_eq!(plan.fallback, vec!["edit.txt".to_owned()]);
}

#[test]
fn scoped_status_scan_plan_one_path_does_not_require_resolvable_head() {
    let fixture = UniqueTempRepository::new();
    let blob_id = {
        let repository = Repository::open(&fixture.root).required("open one-path fixture");
        repository
            .blob(b"not-a-commit\n")
            .required("write non-commit HEAD target")
    };
    fs::write(
        fixture
            .root
            .join(".git")
            .join("refs")
            .join("heads")
            .join("main"),
        format!("{blob_id}\n"),
    )
    .required("point HEAD at a non-commit");

    let repository = crate::git_engine::GitRepository::discover(&fixture.root)
        .required("discover one-path fixture with unresolved HEAD");
    let plan = scoped_status_scan_plan(&repository, &["edit.txt".to_owned()])
        .required("one scoped path must not read HEAD");

    assert!(plan.changes.is_empty());
    assert_eq!(plan.fallback, vec!["edit.txt".to_owned()]);
}

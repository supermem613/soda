#[cfg(windows)]
#[test]
fn reconciliation_retains_current_revision_edits_when_an_unrelated_file_is_busy() {
    use git2::{Repository, RepositoryInitOptions, Signature};
    use soda_rs::git_engine::GitRepository;
    use soda_rs::sidecar::{OpenedFile, WorkspaceState, STATE_VERSION};
    use soda_rs::workspace::default_pending_state;
    use std::fs::{self, OpenOptions};
    use std::os::windows::fs::OpenOptionsExt;
    use uuid::Uuid;

    let root = std::env::temp_dir().join(format!("soda-opened-reconciliation-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create isolated repository");
    let raw = Repository::init_opts(&root, RepositoryInitOptions::new().initial_head("main"))
        .expect("initialize isolated repository");
    raw.config()
        .expect("open repository config")
        .set_str("core.autocrlf", "false")
        .expect("disable line-ending conversion");
    fs::write(root.join("opened.txt"), b"base\n").expect("write opened base");
    fs::write(root.join("unrelated.txt"), b"base\n").expect("write unrelated base");
    let mut index = raw.index().expect("read fixture index");
    index
        .add_path("opened.txt".as_ref())
        .expect("stage opened base");
    index
        .add_path("unrelated.txt".as_ref())
        .expect("stage unrelated base");
    index.write().expect("persist fixture index");
    let tree_id = index.write_tree().expect("write fixture tree");
    let tree = raw.find_tree(tree_id).expect("read fixture tree");
    let have_rev = tree
        .get_path("opened.txt".as_ref())
        .expect("read opened base blob")
        .id()
        .to_string();
    let signature = Signature::now("Soda Contract", "soda-contract@example.invalid")
        .expect("create fixture author");
    let head = raw
        .commit(Some("HEAD"), &signature, &signature, "base", &tree, &[])
        .expect("commit fixture base");
    drop(tree);
    fs::write(root.join("opened.txt"), b"reported edit\n").expect("write opened edit");
    fs::write(root.join("unrelated.txt"), b"another writer's edit\n")
        .expect("write unrelated edit");
    let busy = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(root.join("unrelated.txt"))
        .expect("hold unrelated file exclusively");
    let repository = GitRepository::discover(&root).expect("discover isolated repository");
    let observed = repository
        .worktree_status()
        .expect("observe worktree without reading busy file");
    eprintln!(
        "observed paths: {:?}",
        observed.iter().map(|entry| &entry.path).collect::<Vec<_>>()
    );

    // An edit still based on its current HEAD blob is not a consumed submit.
    let file = OpenedFile {
        workspace_path: "opened.txt".to_owned(),
        depot_path: "//depot/opened.txt".to_owned(),
        action: "edit".to_owned(),
        file_type: "text".to_owned(),
        have_rev,
        opened_at: "fixture".to_owned(),
        auto: Some(true),
        moved_from: None,
    };
    let mut pending = default_pending_state("fixture");
    pending
        .changelists
        .get_mut("default")
        .expect("default changelist")
        .files
        .push(file.clone());
    let mut state = WorkspaceState {
        version: STATE_VERSION,
        last_known_head: Some(head.to_string()),
        last_reconcile_at: Some("fixture".to_owned()),
        stale_checkout: None,
    };
    let result = soda_rs::reconcile::reconcile(&repository, &mut pending, &mut state, "probe");
    let actual = result
        .map(|_| pending.changelists["default"].files.clone())
        .map_err(|error| error.to_string());
    drop(busy);
    drop(repository);
    drop(index);
    drop(raw);
    fs::remove_dir_all(&root).expect("remove isolated fixture");
    assert_eq!(
        actual,
        Ok(vec![file]),
        "reconciliation must retain the opened edit without reading unrelated busy content"
    );
}

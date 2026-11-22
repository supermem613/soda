use git2::{build::CheckoutBuilder, CheckoutNotificationType, Index, Repository, Signature};
use std::{
    collections::BTreeMap,
    error::Error,
    fs,
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("remove owned API witness fixture");
    }
}

fn snapshot(root: &Path) -> Result<BTreeMap<PathBuf, Vec<u8>>> {
    fn visit(root: &Path, dir: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                visit(root, &entry.path(), files)?;
            } else {
                files.insert(
                    entry.path().strip_prefix(root)?.to_owned(),
                    fs::read(entry.path())?,
                );
            }
        }
        Ok(())
    }
    let mut files = BTreeMap::new();
    visit(root, root, &mut files)?;
    Ok(files)
}

fn fixture(name: &str) -> Result<(Fixture, Repository, Index)> {
    let root = std::env::temp_dir().join(format!("soda-q3-api-{}-{name}", std::process::id()));
    fs::create_dir(&root)?;
    let owned = Fixture(root);
    let repo = Repository::init(&owned.0)?;
    repo.config()?.set_bool("core.autocrlf", false)?;
    let mut index = repo.index()?;
    for (path, bytes) in [
        (".gitattributes", "*.txt text eol=crlf\n"),
        ("a.txt", "old a\n"),
        ("b[1].txt", "old b\n"),
        ("z.txt", "same\n"),
    ] {
        fs::write(owned.0.join(path), bytes)?;
        index.add_path(Path::new(path))?;
    }
    index.write()?;
    let tree = repo.find_tree(index.write_tree()?)?;
    let sig = Signature::now("Marcus Markiewicz", "audit@example.invalid")?;
    repo.commit(Some("HEAD"), &sig, &sig, "base", &tree, &[])?;
    let mut target = Index::new()?;
    target.read_tree(&tree)?;
    for (path, bytes) in [("a.txt", b"new a\n"), ("b[1].txt", b"new b\n")] {
        let mut entry = target
            .get_path(Path::new(path), 0)
            .ok_or("missing target entry")?;
        entry.id = repo.blob(bytes)?;
        entry.file_size = bytes.len() as u32;
        target.add(&entry)?;
    }
    drop(tree);
    Ok((owned, repo, target))
}

fn options<'a>(paths: impl IntoIterator<Item = &'a Path>) -> CheckoutBuilder<'static> {
    let mut options = CheckoutBuilder::new();
    options
        .force()
        .disable_filters(true)
        .update_index(false)
        .refresh(false)
        .disable_pathspec_match(true);
    for path in paths {
        options.path(path);
    }
    options
}

#[test]
fn safe_batch_must_match_existing_force_selection() -> Result<()> {
    let _serial = crate::git2_test_lock()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (owned, repo, mut target) = fixture("dry-run")?;
    let before = snapshot(&owned.0)?;
    let target_before: Vec<_> = target.iter().map(|entry| format!("{entry:?}")).collect();
    let original = repo.index()?;
    let fields_before: Vec<_> = original.iter().map(|entry| format!("{entry:?}")).collect();
    let mut expected = Vec::new();
    for entry in target.iter() {
        let path = PathBuf::from(std::str::from_utf8(&entry.path)?);
        let mut single = Index::new()?;
        single.add(&entry)?;
        let mut selected = false;
        let mut options = options([path.as_path()]);
        options
            .notify_on(CheckoutNotificationType::UPDATED)
            .notify(|_, _, _, _, _| {
                selected = true;
                false
            });
        repo.checkout_index(Some(&mut single), Some(&mut options))?;
        drop(options);
        if selected {
            expected.push(path);
        }
    }
    assert_eq!(
        expected,
        [PathBuf::from("a.txt"), PathBuf::from("b[1].txt")]
    );
    assert_eq!(snapshot(&owned.0)?, before);
    assert_eq!(
        target
            .iter()
            .map(|entry| format!("{entry:?}"))
            .collect::<Vec<_>>(),
        target_before
    );
    let paths: Vec<_> = target
        .iter()
        .map(|entry| PathBuf::from(std::str::from_utf8(&entry.path).unwrap()))
        .collect();
    let mut outcomes = Vec::new();
    for restore_force in [false, true] {
        let mut actual = Vec::new();
        let mut batch = options(paths.iter().map(PathBuf::as_path));
        batch.dry_run_with_notifications();
        if restore_force {
            batch.force();
        }
        batch
            .notify_on(CheckoutNotificationType::UPDATED)
            .notify(|_, path, _, _, _| {
                actual.push(path.unwrap().to_owned());
                true
            });
        repo.checkout_index(Some(&mut target), Some(&mut batch))?;
        drop(batch);
        assert_eq!(snapshot(&owned.0)?, before);
        assert_eq!(
            original
                .iter()
                .map(|entry| format!("{entry:?}"))
                .collect::<Vec<_>>(),
            fields_before
        );
        eprintln!("Q3_API restore_force={restore_force} per_file={expected:?} batch={actual:?} protected_disk_and_index=unchanged");
        outcomes.push(actual);
    }
    for actual in outcomes {
        assert_eq!(actual, expected, "Q3_SAFE_BATCH_SELECTION_PARITY");
    }
    Ok(())
}

#[test]
fn literal_scope_and_safe_conflict_preserve_full_state() -> Result<()> {
    let _serial = crate::git2_test_lock()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (owned, repo, mut target) = fixture("literal-safe")?;
    fs::write(owned.0.join("b[1].txt"), b"user modified\n")?;
    let before = snapshot(&owned.0)?;
    let fields: Vec<_> = target.iter().map(|entry| format!("{entry:?}")).collect();
    for safe_after in [false, true] {
        let mut batch = options([Path::new("b[1].txt")]);
        if !safe_after {
            batch.safe();
        }
        batch.dry_run_with_notifications();
        if safe_after {
            batch.safe();
        }
        let error = repo
            .checkout_index(Some(&mut target), Some(&mut batch))
            .expect_err("SAFE must retain conflict policy");
        assert_eq!(error.code(), git2::ErrorCode::Conflict);
        assert_eq!(snapshot(&owned.0)?, before);
    }
    let mut actual = Vec::new();
    let mut batch = options([Path::new("b[1].txt")]);
    batch.dry_run().dry_run_with_notifications().force();
    batch
        .notify_on(CheckoutNotificationType::UPDATED)
        .notify(|_, path, _, _, _| {
            actual.push(path.unwrap().to_owned());
            true
        });
    repo.checkout_index(Some(&mut target), Some(&mut batch))?;
    drop(batch);
    assert_eq!(actual, [PathBuf::from("b[1].txt")]);
    assert_eq!(snapshot(&owned.0)?, before);
    assert_eq!(
        target
            .iter()
            .map(|entry| format!("{entry:?}"))
            .collect::<Vec<_>>(),
        fields
    );
    Ok(())
}

#[test]
fn native_missing_baseline_error_preserves_full_state() -> Result<()> {
    let _serial = crate::git2_test_lock()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (owned, repo, mut target) = fixture("native-error")?;
    let id = repo.head()?.peel_to_commit()?.tree_id().to_string();
    fs::remove_file(repo.path().join("objects").join(&id[..2]).join(&id[2..]))?;
    let before = snapshot(&owned.0)?;
    let fields: Vec<_> = target.iter().map(|entry| format!("{entry:?}")).collect();
    let selector = Repository::open(&owned.0)?;
    let native = selector
        .checkout_index(
            Some(&mut target),
            Some(&mut options([Path::new("a.txt"), Path::new("b[1].txt")])),
        )
        .expect_err("native FORCE baseline control");
    assert_eq!(snapshot(&owned.0)?, before);
    let mut batch = options([Path::new("a.txt"), Path::new("b[1].txt")]);
    batch.dry_run_with_notifications();
    let error = selector
        .checkout_index(Some(&mut target), Some(&mut batch))
        .expect_err("missing baseline must remain a native error");
    assert_eq!(error.code(), git2::ErrorCode::NotFound);
    assert_eq!(
        (error.class(), error.message()),
        (native.class(), native.message())
    );
    assert_eq!(snapshot(&owned.0)?, before);
    assert_eq!(
        target
            .iter()
            .map(|entry| format!("{entry:?}"))
            .collect::<Vec<_>>(),
        fields
    );
    Ok(())
}

#[test]
fn force_batch_notifications_proceed_to_content_writes() -> Result<()> {
    let _serial = crate::git2_test_lock()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (owned, repo, mut target) = fixture("force")?;
    let index_before = fs::read(repo.path().join("index"))?;
    let paths: Vec<_> = target
        .iter()
        .map(|entry| PathBuf::from(std::str::from_utf8(&entry.path).unwrap()))
        .collect();
    let mut actual = Vec::new();
    let mut batch = options(paths.iter().map(PathBuf::as_path));
    batch
        .notify_on(CheckoutNotificationType::UPDATED)
        .notify(|_, path, _, _, _| {
            actual.push(path.unwrap().to_owned());
            true
        });
    repo.checkout_index(Some(&mut target), Some(&mut batch))?;
    drop(batch);
    assert_eq!(actual, [PathBuf::from("a.txt"), PathBuf::from("b[1].txt")]);
    assert_eq!(fs::read(owned.0.join("a.txt"))?, b"new a\n");
    assert_eq!(fs::read(owned.0.join("b[1].txt"))?, b"new b\n");
    assert_eq!(fs::read(repo.path().join("index"))?, index_before);
    eprintln!("Q3_API force_batch={actual:?} worktree=target_bytes index=unchanged");
    Ok(())
}

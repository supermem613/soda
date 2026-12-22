use super::*;
use crate::test_support::{Required, RequiredErr};

struct Fixture {
    root: PathBuf,
    repository: GitRepository,
    base: Oid,
    fold: Oid,
    target: Oid,
}

impl Fixture {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        Self::with_mode(0o100644)
    }

    fn with_mode(mode: u32) -> Result<Self, Box<dyn std::error::Error>> {
        let root =
            std::env::temp_dir().join(format!("soda-finish-rollback-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join(".sd"))?;
        let native = Repository::init(&root)?;
        native.config()?.set_bool("core.autocrlf", false)?;
        fs::write(root.join("existing.txt"), b"base\n")?;
        fs::write(root.join(".sd/meta.json"), b"live metadata\n")?;
        let mut index = native.index()?;
        index.add_path(Path::new("existing.txt"))?;
        let mut existing = index
            .get_path(Path::new("existing.txt"), 0)
            .required("existing file");
        existing.mode = mode;
        index.add(&existing)?;
        index.add_path(Path::new(".sd/meta.json"))?;
        let tree = native.find_tree(index.write_tree()?)?;
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")?;
        let base = native.commit(None, &signature, &signature, "base", &tree, &[])?;
        index.write()?;
        let blob = native.blob(b"folded work\n")?;
        let mut nested = native.treebuilder(None)?;
        nested.insert("new.txt", blob, 0o100644)?;
        let mut builder = native.treebuilder(Some(&tree))?;
        builder.insert("existing.txt", blob, mode as i32)?;
        builder.insert("nested", nested.write()?, 0o040000)?;
        let folded_tree = native.find_tree(builder.write()?)?;
        let parent = native.find_commit(base)?;
        let fold = native.commit(
            None,
            &signature,
            &signature,
            "fold",
            &folded_tree,
            &[&parent],
        )?;
        native.reference("refs/heads/main", fold, true, "simulate partial finish")?;
        native.set_head("refs/heads/main")?;
        let repository = GitRepository::discover(&root)?;
        let clean_tree = repository.tree_without_reserved_soda_metadata(fold)?;
        let target_tree = native.find_tree(clean_tree)?;
        let folded_commit = native.find_commit(fold)?;
        let target = native.commit(
            None,
            &signature,
            &signature,
            "cleanup",
            &target_tree,
            &[&folded_commit],
        )?;
        Ok(Self {
            root,
            repository,
            base,
            fold,
            target,
        })
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).required("remove rollback fixture");
    }
}

#[test]
fn partial_finish_rolls_back_index_and_ref_publication_failures(
) -> Result<(), Box<dyn std::error::Error>> {
    for fail_index in [true, false] {
        let fixture = Fixture::new()?;
        let original_index = fs::read(fixture.root.join(".git/index"))?;
        let _index_failure = fail_index.then(TestFailIndexPublishGuard::arm);
        let _ref_failure = (!fail_index).then(TestFailRefCommitGuard::arm);
        let plan = fixture.repository.plan_partial_finish_checkout(
            fixture.base,
            fixture.fold,
            fixture.fold,
            fixture.fold,
        )?;
        let recover = || {
            fixture.repository.recover_partial_finish_checkout(
                "refs/heads/main",
                fixture.fold,
                fixture.target,
                &plan,
                None,
            )
        };
        let error = recover().required_err("publication must fail");
        assert!(error.to_string().contains("recovery backup:"), "{error}");
        assert_eq!(fixture.repository.head_commit()?, fixture.fold);
        assert_eq!(fs::read(fixture.root.join(".git/index"))?, original_index);
        assert_eq!(
            fixture
                .repository
                ._repository
                .index()?
                .get_path(Path::new("existing.txt"), 0)
                .required("restored cached index entry")
                .id,
            Oid::hash_object(git2::ObjectType::Blob, b"base\n")?
        );
        assert_eq!(fs::read(fixture.root.join("existing.txt"))?, b"base\n");
        assert_eq!(
            fs::read(fixture.root.join(".sd/meta.json"))?,
            b"live metadata\n"
        );
        assert!(
            !fixture.root.join("nested").exists(),
            "rollback must remove newly created directories"
        );
        let backup = recover()?;
        assert!(backup.is_file());
        assert_eq!(fixture.repository.head_commit()?, fixture.target);
        assert_eq!(
            fs::read(fixture.root.join("existing.txt"))?,
            b"folded work\n"
        );
        assert_eq!(
            fs::read(fixture.root.join("nested/new.txt"))?,
            b"folded work\n"
        );
    }
    Ok(())
}

#[test]
fn partial_finish_refuses_unplanned_staged_children_of_a_checkout_path(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new()?;
    let child = fixture.root.join("nested/new.txt/staged.txt");
    fs::create_dir_all(child.parent().required("staged parent"))?;
    fs::write(&child, b"staged user work\n")?;
    let mut index = fixture.repository._repository.index()?;
    index.add_path(Path::new("nested/new.txt/staged.txt"))?;
    index.write()?;
    fs::remove_file(child)?;
    fs::remove_dir(fixture.root.join("nested/new.txt"))?;
    let before = fs::read(fixture.root.join(".git/index"))?;
    let plan = fixture.repository.plan_partial_finish_checkout(
        fixture.base,
        fixture.fold,
        fixture.fold,
        fixture.fold,
    )?;
    let result = fixture.repository.recover_partial_finish_checkout(
        "refs/heads/main",
        fixture.fold,
        fixture.target,
        &plan,
        None,
    );
    let error = result.required_err("recovery must preserve staged children of checkout paths");
    assert!(
        error
            .to_string()
            .contains("overlaps an affected recovery path"),
        "{error}"
    );
    assert_eq!(fs::read(fixture.root.join(".git/index"))?, before);
    assert_eq!(fixture.repository.head_commit()?, fixture.fold);
    Ok(())
}

#[test]
fn partial_finish_refuses_special_index_flags() -> Result<(), Box<dyn std::error::Error>> {
    for (flags, extended) in [
        (git2::IndexEntryFlag::VALID.bits(), 0),
        (0, git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits()),
        (0, git2::IndexEntryExtendedFlag::INTENT_TO_ADD.bits()),
    ] {
        let fixture = Fixture::new()?;
        let mut index = fixture.repository._repository.index()?;
        let mut entry = index
            .get_path(Path::new("existing.txt"), 0)
            .required("index entry");
        entry.flags |= flags;
        entry.flags_extended |= extended;
        index.add(&entry)?;
        index.write()?;
        let before = fs::read(fixture.root.join(".git/index"))?;
        let error = fixture
            .repository
            .validate_partial_finish_checkout(&fixture.repository.plan_partial_finish_checkout(
                fixture.base,
                fixture.fold,
                fixture.fold,
                fixture.fold,
            )?)
            .required_err("special index entries must refuse");
        assert!(error.to_string().contains("special index flags"), "{error}");
        assert_eq!(fs::read(fixture.root.join(".git/index"))?, before);
        assert_eq!(fs::read(fixture.root.join("existing.txt"))?, b"base\n");
        assert_eq!(fixture.repository.head_commit()?, fixture.fold);
    }
    Ok(())
}

#[test]
fn partial_finish_refuses_unmatched_executable_mode() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::with_mode(0o100755)?;
    fixture
        .repository
        ._repository
        .config()?
        .set_bool("core.filemode", true)?;
    let error = fixture
        .repository
        .validate_partial_finish_checkout(&fixture.repository.plan_partial_finish_checkout(
            fixture.base,
            fixture.fold,
            fixture.fold,
            fixture.fold,
        )?)
        .required_err("local executable mode must refuse");
    assert!(
        error.to_string().contains("overwrite user changes"),
        "{error}"
    );
    assert_eq!(fixture.repository.head_commit()?, fixture.fold);
    assert_eq!(fs::read(fixture.root.join("existing.txt"))?, b"base\n");
    Ok(())
}

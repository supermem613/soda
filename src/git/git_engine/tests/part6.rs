use super::*;

#[test]
fn update_reference_moves_symbolic_head_without_detaching() {
    let (test_repository, repository) = committed_test_repository("update-reference-head");
    let first_target = repository
        .head()
        .required("read first symbolic-head test HEAD")
        .target()
        .required("read first symbolic-head test HEAD target");
    let branch_name = repository
        .find_reference("HEAD")
        .required("read symbolic-head test branch")
        .symbolic_target()
        .required("read symbolic-head test branch name")
        .required("symbolic-head test branch name is present")
        .to_owned();
    commit_file(&repository, "tracked.txt", "second");
    let second_target = repository
        .head()
        .required("read moved symbolic-head test HEAD")
        .target()
        .required("read moved symbolic-head test HEAD target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let updated = discovered
        .update_reference("HEAD", first_target)
        .required("move symbolic HEAD without detaching");

    assert_eq!(updated.name, branch_name);
    assert_eq!(updated.target, Some(first_target));
    assert_eq!(updated.symbolic_target, None);
    assert_eq!(
        discovered
            .resolve_reference(&branch_name)
            .required("resolve moved symbolic-head branch")
            .target,
        Some(first_target)
    );
    let head = repository
        .find_reference("HEAD")
        .required("read symbolic HEAD after update");
    assert_eq!(head.target(), None);
    assert_eq!(
        head.symbolic_target()
            .required("read symbolic HEAD target after update"),
        Some(branch_name.as_str())
    );
    assert_ne!(first_target, second_target);
    drop(head);
    drop(repository);
}

#[test]
fn update_reference_creates_an_absent_direct_reference() {
    let (test_repository, repository) = committed_test_repository("update-reference-create");
    let target = repository
        .head()
        .required("read absent-reference test HEAD")
        .target()
        .required("read absent-reference test HEAD target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let updated = discovered
        .update_reference("refs/soda/created", target)
        .required("create absent direct reference");

    assert_eq!(updated.name, "refs/soda/created");
    assert_eq!(updated.target, Some(target));
    assert_eq!(updated.symbolic_target, None);
    assert_eq!(
        discovered
            .resolve_reference("refs/soda/created")
            .required("resolve created direct reference"),
        updated
    );
    drop(repository);
}

#[test]
fn update_reference_rejects_invalid_names_and_targets() {
    let (test_repository, repository) = committed_test_repository("update-reference-errors");
    let target = repository
        .head()
        .required("read invalid-input test HEAD")
        .target()
        .required("read invalid-input test HEAD target");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing update-reference target");
    let blob = repository
        .blob(b"not a commit")
        .required("create non-commit update-reference target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    for name in ["", "refs/soda/update-bad name"] {
        let error = discovered
            .update_reference(name, target)
            .required_err("invalid reference name must fail");
        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "InvalidReferenceName"
        ));
    }
    let missing_error = discovered
        .update_reference("refs/soda/update-missing", missing)
        .required_err("missing reference target must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    let non_commit_error = discovered
        .update_reference("refs/soda/update-non-commit", blob)
        .required_err("non-commit reference target must fail");
    assert!(matches!(
        non_commit_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidReferenceTarget"
    ));
    drop(repository);
}

#[test]
fn update_reference_no_deref_replaces_direct_reference_and_preserves_unrelated_refs() {
    let (test_repository, repository) =
        committed_test_repository("update-reference-no-deref-direct");
    let first_target = repository
        .head()
        .required("read first update-reference test HEAD")
        .target()
        .required("read first update-reference test HEAD target");
    commit_file(&repository, "tracked.txt", "second");
    let second_target = repository
        .head()
        .required("read second update-reference test HEAD")
        .target()
        .required("read second update-reference test HEAD target");
    repository
        .reference(
            "refs/soda/no-deref-direct",
            first_target,
            false,
            "create direct no-deref test reference",
        )
        .required("create direct no-deref test reference");
    repository
        .reference(
            "refs/soda/no-deref-unrelated",
            first_target,
            false,
            "create unrelated no-deref test reference",
        )
        .required("create unrelated no-deref test reference");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let updated = discovered
        .update_reference_no_deref("refs/soda/no-deref-direct", second_target, None)
        .required("replace direct reference without dereferencing");

    assert_eq!(updated.name, "refs/soda/no-deref-direct");
    assert_eq!(updated.target, Some(second_target));
    assert_eq!(updated.symbolic_target, None);
    assert_eq!(
        discovered
            .resolve_reference("refs/soda/no-deref-direct")
            .required("resolve replaced direct reference")
            .target,
        Some(second_target)
    );
    assert_eq!(
        discovered
            .resolve_reference("refs/soda/no-deref-unrelated")
            .required("resolve unrelated reference")
            .target,
        Some(first_target)
    );
    drop(repository);
}

#[test]
fn update_reference_no_deref_replaces_symbolic_head_without_moving_branch_target() {
    let (test_repository, repository) = committed_test_repository("update-reference-no-deref-head");
    let first_target = repository
        .head()
        .required("read first symbolic-head test HEAD")
        .target()
        .required("read first symbolic-head test HEAD target");
    let branch_name = repository
        .find_reference("HEAD")
        .required("read symbolic-head test branch")
        .symbolic_target()
        .required("read symbolic-head test branch name")
        .required("symbolic-head test branch name is present")
        .to_owned();
    commit_file(&repository, "tracked.txt", "second");
    let branch_target = repository
        .head()
        .required("read moved symbolic-head test HEAD")
        .target()
        .required("read moved symbolic-head test HEAD target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let updated = discovered
        .update_reference_no_deref("HEAD", first_target, None)
        .required("replace symbolic HEAD without dereferencing");

    assert_eq!(updated.name, "HEAD");
    assert_eq!(updated.target, Some(first_target));
    assert_eq!(updated.symbolic_target, None);
    assert_eq!(
        discovered
            .resolve_reference(&branch_name)
            .required("resolve unchanged symbolic-head branch")
            .target,
        Some(branch_target)
    );
    let head = repository
        .find_reference("HEAD")
        .required("read replaced symbolic HEAD");
    assert_eq!(head.target(), Some(first_target));
    assert_eq!(
        head.symbolic_target()
            .required("read replaced symbolic HEAD target"),
        None
    );
    drop(head);
    drop(repository);
}

#[test]
fn update_reference_no_deref_honors_expected_old_and_rejects_stale_updates() {
    let (test_repository, repository) = committed_test_repository("update-reference-no-deref-cas");
    let first_target = repository
        .head()
        .required("read first no-deref CAS test HEAD")
        .target()
        .required("read first no-deref CAS test HEAD target");
    commit_file(&repository, "tracked.txt", "second");
    let second_target = repository
        .head()
        .required("read second no-deref CAS test HEAD")
        .target()
        .required("read second no-deref CAS test HEAD target");
    repository
        .reference(
            "refs/soda/no-deref-cas",
            first_target,
            false,
            "create no-deref CAS test reference",
        )
        .required("create no-deref CAS test reference");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .update_reference_no_deref("refs/soda/no-deref-cas", second_target, Some(first_target))
        .required("update no-deref reference with expected old target");
    let stale = discovered
        .update_reference_no_deref("refs/soda/no-deref-cas", first_target, Some(first_target))
        .required_err("stale no-deref update must fail");
    assert!(matches!(
        stale,
        GitRepositoryError::Reference(details) if details.code == "StaleReference"
    ));
    assert_eq!(
        discovered
            .resolve_reference("refs/soda/no-deref-cas")
            .required("resolve unchanged stale no-deref reference")
            .target,
        Some(second_target)
    );
    drop(repository);
}

#[test]
fn update_reference_no_deref_rejects_missing_non_commit_and_invalid_targets() {
    let (test_repository, repository) =
        committed_test_repository("update-reference-no-deref-errors");
    let target = repository
        .head()
        .required("read no-deref error test HEAD")
        .target()
        .required("read no-deref error test HEAD target");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing no-deref target");
    let blob = repository
        .blob(b"not a commit")
        .required("create non-commit no-deref target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let missing_error = discovered
        .update_reference_no_deref("refs/soda/no-deref-missing", missing, None)
        .required_err("missing no-deref target must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    let non_commit_error = discovered
        .update_reference_no_deref("refs/soda/no-deref-non-commit", blob, None)
        .required_err("non-commit no-deref target must fail");
    assert!(matches!(
        non_commit_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidReferenceTarget"
    ));
    for name in ["", "refs/soda/no-deref-bad name"] {
        let invalid_name = discovered
            .update_reference_no_deref(name, target, None)
            .required_err("invalid no-deref reference name must fail");
        assert!(matches!(
            invalid_name,
            GitRepositoryError::Reference(details) if details.code == "InvalidReferenceName"
        ));
    }
    drop(repository);
}

#[test]
fn reference_deletion_removes_an_arbitrary_direct_reference_and_reports_missing() {
    let (test_repository, repository) = committed_test_repository("reference-deletion");
    let target = repository
        .head()
        .required("read reference-deletion test HEAD")
        .target()
        .required("read reference-deletion test HEAD target");
    repository
        .reference(
            "refs/soda/arbitrary",
            target,
            false,
            "create arbitrary reference",
        )
        .required("create arbitrary reference");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .delete_reference("refs/soda/arbitrary", None)
        .required("delete arbitrary reference");
    let missing = discovered
        .delete_reference("refs/soda/arbitrary", None)
        .required_err("deleting a missing arbitrary reference must fail");

    assert!(matches!(
        missing,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    assert!(matches!(
        discovered.resolve_reference("refs/soda/arbitrary"),
        Err(GitRepositoryError::Reference(details)) if details.code == "NotFound"
    ));
    drop(repository);
}

#[test]
fn reference_deletion_honors_a_matching_expected_old_target() {
    let (test_repository, repository) = committed_test_repository("reference-deletion-cas");
    let target = repository
        .head()
        .required("read reference-deletion-cas test HEAD")
        .target()
        .required("read reference-deletion-cas test HEAD target");
    repository
        .reference(
            "refs/soda/expected-old",
            target,
            false,
            "create expected-old reference",
        )
        .required("create expected-old reference");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .delete_reference("refs/soda/expected-old", Some(target))
        .required("delete reference with matching expected old target");

    assert!(matches!(
        discovered.resolve_reference("refs/soda/expected-old"),
        Err(GitRepositoryError::Reference(details)) if details.code == "NotFound"
    ));
    drop(repository);
}

#[test]
fn reference_deletion_rejects_invalid_names_and_stale_expected_old_without_mutation() {
    let (test_repository, repository) = committed_test_repository("reference-deletion-stale");
    let first_target = repository
        .head()
        .required("read first reference-deletion-stale test HEAD")
        .target()
        .required("read first reference-deletion-stale test HEAD target");
    commit_file(&repository, "tracked.txt", "second");
    let second_target = repository
        .head()
        .required("read second reference-deletion-stale test HEAD")
        .target()
        .required("read second reference-deletion-stale test HEAD target");
    repository
        .reference(
            "refs/soda/stale",
            second_target,
            false,
            "create stale-reference test reference",
        )
        .required("create stale-reference test reference");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    for name in ["", "refs/soda/bad name"] {
        let error = discovered
            .delete_reference(name, None)
            .required_err("invalid reference name must fail");
        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "InvalidReferenceName"
        ));
    }

    let stale = discovered
        .delete_reference("refs/soda/stale", Some(first_target))
        .required_err("stale expected old target must fail");
    assert!(matches!(
        stale,
        GitRepositoryError::Reference(details) if details.code == "StaleReference"
    ));
    assert_eq!(
        discovered
            .resolve_reference("refs/soda/stale")
            .required("resolve preserved stale reference")
            .target,
        Some(second_target)
    );
    drop(repository);
}

#[test]
fn delete_reference_deref_removes_direct_reference() {
    let (test_repository, repository) = committed_test_repository("delete-reference-deref-direct");
    let target = repository
        .head()
        .required("read direct delete-reference-deref test HEAD")
        .target()
        .required("read direct delete-reference-deref test HEAD target");
    repository
        .reference(
            "refs/soda/delete-deref-direct",
            target,
            false,
            "create direct delete-reference-deref test reference",
        )
        .required("create direct delete-reference-deref test reference");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .delete_reference_deref("refs/soda/delete-deref-direct", None)
        .required("delete direct reference through dereferencing delete");

    assert!(matches!(
        discovered.resolve_reference("refs/soda/delete-deref-direct"),
        Err(GitRepositoryError::Reference(details)) if details.code == "NotFound"
    ));
    drop(repository);
}

#[test]
fn delete_reference_deref_removes_symbolic_target_and_preserves_symbolic_reference() {
    let (test_repository, repository) =
        committed_test_repository("delete-reference-deref-symbolic");
    let target = repository
        .head()
        .required("read symbolic delete-reference-deref test HEAD")
        .target()
        .required("read symbolic delete-reference-deref test HEAD target");
    let target_name = "refs/soda/delete-deref-target";
    let symbolic_name = "refs/soda/delete-deref-symbolic";
    repository
        .reference(
            target_name,
            target,
            false,
            "create symbolic delete-reference-deref target",
        )
        .required("create symbolic delete-reference-deref target");
    repository
        .reference_symbolic(
            symbolic_name,
            target_name,
            false,
            "create symbolic delete-reference-deref reference",
        )
        .required("create symbolic delete-reference-deref reference");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .delete_reference_deref(symbolic_name, None)
        .required("delete symbolic target through dereferencing delete");

    let symbolic = repository
        .find_reference(symbolic_name)
        .required("read preserved symbolic delete-reference-deref reference");
    assert_eq!(
        symbolic
            .symbolic_target()
            .required("read preserved symbolic delete-reference-deref target"),
        Some(target_name)
    );
    drop(symbolic);
    assert!(matches!(
        repository.find_reference(target_name),
        Err(error) if error.code() == git2::ErrorCode::NotFound
    ));
    drop(repository);
}

#[test]
fn delete_reference_deref_honors_matching_and_stale_expected_old() {
    let (test_repository, repository) =
        committed_test_repository("delete-reference-deref-expected-old");
    let first_target = repository
        .head()
        .required("read first delete-reference-deref expected-old HEAD")
        .target()
        .required("read first delete-reference-deref expected-old HEAD target");
    commit_file(&repository, "tracked.txt", "second");
    let second_target = repository
        .head()
        .required("read second delete-reference-deref expected-old HEAD")
        .target()
        .required("read second delete-reference-deref expected-old HEAD target");
    let target_name = "refs/soda/delete-deref-expected-target";
    let symbolic_name = "refs/soda/delete-deref-expected-symbolic";
    repository
        .reference(
            target_name,
            second_target,
            false,
            "create matching delete-reference-deref target",
        )
        .required("create matching delete-reference-deref target");
    repository
        .reference_symbolic(
            symbolic_name,
            target_name,
            false,
            "create matching delete-reference-deref reference",
        )
        .required("create matching delete-reference-deref reference");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .delete_reference_deref(symbolic_name, Some(second_target))
        .required("delete symbolic target with matching expected old target");
    assert_eq!(
        repository
            .find_reference(symbolic_name)
            .required("read symbolic reference after matching delete")
            .symbolic_target()
            .required("read symbolic target after matching delete"),
        Some(target_name)
    );
    assert!(matches!(
        repository.find_reference(target_name),
        Err(error) if error.code() == git2::ErrorCode::NotFound
    ));

    repository
        .reference(
            target_name,
            second_target,
            false,
            "recreate stale delete-reference-deref target",
        )
        .required("recreate stale delete-reference-deref target");
    let stale = discovered
        .delete_reference_deref(symbolic_name, Some(first_target))
        .required_err("stale expected old target must fail after dereferencing");
    assert!(matches!(
        stale,
        GitRepositoryError::Reference(details) if details.code == "StaleReference"
    ));
    assert_eq!(
        discovered
            .resolve_reference(target_name)
            .required("resolve preserved stale delete-reference-deref target")
            .target,
        Some(second_target)
    );
    drop(repository);
}

#[test]
fn delete_reference_deref_reports_missing_reference() {
    let (test_repository, repository) = committed_test_repository("delete-reference-deref-missing");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let missing = discovered
        .delete_reference_deref("refs/soda/delete-deref-missing", None)
        .required_err("missing delete-reference-deref reference must fail");

    assert!(matches!(
        missing,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    drop(repository);
}

#[test]
fn delete_reference_deref_rejects_invalid_names() {
    let (test_repository, repository) = committed_test_repository("delete-reference-deref-invalid");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    for name in ["", "refs/soda/delete-deref-bad name"] {
        let error = discovered
            .delete_reference_deref(name, None)
            .required_err("invalid delete-reference-deref name must fail");
        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "InvalidReferenceName"
        ));
    }
    drop(repository);
}

#[test]
fn tag_reference_creates_a_lightweight_tag_at_committed_head() {
    let (test_repository, repository) = committed_test_repository("tag-head");
    let head = repository.head().required("read test HEAD");
    let head_oid = head.target().required("read test HEAD target");
    drop(head);
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let created = discovered
        .create_lightweight_tag("v1.0.0", None)
        .required("create lightweight tag at HEAD");

    assert_eq!(created.name, "refs/tags/v1.0.0");
    assert_eq!(created.target, Some(head_oid));
    assert_eq!(created.symbolic_target, None);
    assert_eq!(
        discovered
            .resolve_reference("refs/tags/v1.0.0")
            .required("resolve created tag"),
        created
    );
    drop(repository);
}

#[test]
fn tag_reference_creates_a_lightweight_tag_at_an_explicit_target() {
    let (test_repository, repository) = committed_test_repository("tag-target");
    let first_head = repository.head().required("read first test HEAD");
    let first_target = first_head.target().required("read first test HEAD target");
    drop(first_head);
    commit_file(&repository, "tracked.txt", "second");
    let second_target = repository
        .head()
        .required("read second test HEAD")
        .target()
        .required("read second test HEAD target");
    assert_ne!(first_target, second_target);

    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let created = discovered
        .create_lightweight_tag("before-second-commit", Some(first_target))
        .required("create lightweight tag at explicit target");

    assert_eq!(created.target, Some(first_target));
    assert_eq!(
        discovered
            .resolve_reference("refs/tags/before-second-commit")
            .required("resolve explicit-target tag")
            .target,
        Some(first_target)
    );
    drop(repository);
}

#[test]
fn tag_reference_rejects_duplicate_creation_without_mutating_the_target() {
    let (test_repository, repository) = committed_test_repository("tag-duplicate");
    let target = repository
        .head()
        .required("read test HEAD")
        .target()
        .required("read test HEAD target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    discovered
        .create_lightweight_tag("stable", Some(target))
        .required("create initial lightweight tag");

    let error = discovered
        .create_lightweight_tag("stable", Some(target))
        .required_err("duplicate lightweight tag must fail");

    assert!(matches!(
        error,
        GitRepositoryError::Reference(details) if details.code == "AlreadyExists"
    ));
    assert_eq!(
        discovered
            .resolve_reference("refs/tags/stable")
            .required("resolve original tag")
            .target,
        Some(target)
    );
    drop(repository);
}

#[test]
fn tag_reference_deletes_a_lightweight_tag_and_reports_missing_delete() {
    let (test_repository, repository) = committed_test_repository("tag-delete");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    discovered
        .create_lightweight_tag("temporary", None)
        .required("create tag to delete");

    discovered
        .delete_lightweight_tag("temporary")
        .required("delete lightweight tag");
    let missing = discovered
        .delete_lightweight_tag("temporary")
        .required_err("deleting a missing tag must fail");

    assert!(matches!(
        missing,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    assert!(discovered
        .list_references("refs/tags/")
        .required("list tags after delete")
        .is_empty());
    drop(repository);
}

#[test]
fn tag_deletion_handles_an_annotated_tag_and_reports_missing_delete() {
    let (test_repository, repository) = committed_test_repository("annotated-tag-delete");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let signature = TagSignature {
        name: "Release Bot".to_owned(),
        email: "release@example.invalid".to_owned(),
        timestamp_seconds: 1_725_000_000,
        offset_minutes: 0,
    };
    discovered
        .create_annotated_tag("temporary", None, &signature, "temporary release")
        .required("create annotated tag to delete");

    discovered
        .delete_tag("temporary")
        .required("delete annotated tag");
    let missing = discovered
        .delete_tag("temporary")
        .required_err("deleting a missing annotated tag must fail");

    assert!(matches!(
        missing,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    assert!(discovered
        .list_references("refs/tags/")
        .required("list tags after annotated tag delete")
        .is_empty());
    drop(repository);
}

#[test]
fn tag_reference_rejects_invalid_names_before_repository_mutation() {
    let (test_repository, repository) = committed_test_repository("tag-invalid-name");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    for name in ["", "bad tag", "../unsafe"] {
        let error = discovered
            .create_lightweight_tag(name, None)
            .required_err("invalid tag name must fail");
        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "InvalidTagName"
        ));
    }
    assert!(discovered
        .list_references("refs/tags/")
        .required("list tags after invalid names")
        .is_empty());
    drop(repository);
}

#[test]
fn tag_reference_rejects_an_unborn_head_when_no_target_is_supplied() {
    let test_repository = TestRepository::new("tag-unborn");
    Repository::init(test_repository.path()).required("initialize repository");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let error = discovered
        .create_lightweight_tag("future", None)
        .required_err("unborn HEAD must reject implicit tag target");

    assert!(matches!(
        error,
        GitRepositoryError::Reference(details) if details.code == "UnbornHead"
    ));
    assert!(discovered
        .list_references("refs/tags/")
        .required("list tags after unborn-head rejection")
        .is_empty());
}

#[test]
fn branch_reference_creates_a_local_branch_at_committed_head_without_changing_head() {
    let (test_repository, repository) = committed_test_repository("branch-head");
    let before_head = repository.head().required("read test HEAD");
    let before_name = before_head
        .name()
        .required("read test HEAD name")
        .to_owned();
    let head_oid = before_head.target().required("read test HEAD target");
    drop(before_head);
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let created = discovered
        .create_local_branch("feature", None)
        .required("create local branch at HEAD");

    assert_eq!(created.name, "refs/heads/feature");
    assert_eq!(created.target, Some(head_oid));
    assert_eq!(created.symbolic_target, None);
    let after_head = repository.head().required("read unchanged test HEAD");
    assert_eq!(
        after_head.name().required("read unchanged test HEAD name"),
        before_name.as_str()
    );
    assert_eq!(after_head.target(), Some(head_oid));
    assert_eq!(discovered.info().head, Some(head_oid.to_string()));
    drop(after_head);
    drop(repository);
}

#[test]
fn branch_reference_creates_a_local_branch_at_an_explicit_target() {
    let (test_repository, repository) = committed_test_repository("branch-target");
    let first_target = repository
        .head()
        .required("read first test HEAD")
        .target()
        .required("read first test HEAD target");
    commit_file(&repository, "tracked.txt", "second");
    let second_target = repository
        .head()
        .required("read second test HEAD")
        .target()
        .required("read second test HEAD target");
    assert_ne!(first_target, second_target);

    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let created = discovered
        .create_local_branch("before-second-commit", Some(first_target))
        .required("create local branch at explicit target");

    assert_eq!(created.name, "refs/heads/before-second-commit");
    assert_eq!(created.target, Some(first_target));
    assert_eq!(
        discovered
            .resolve_reference("refs/heads/before-second-commit")
            .required("resolve explicit-target branch")
            .target,
        Some(first_target)
    );
    assert_eq!(discovered.info().head, Some(second_target.to_string()));
    drop(repository);
}

#[test]
fn branch_reference_rejects_duplicate_creation_without_mutating_the_target() {
    let (test_repository, repository) = committed_test_repository("branch-duplicate");
    let first_target = repository
        .head()
        .required("read first test HEAD")
        .target()
        .required("read first test HEAD target");
    commit_file(&repository, "tracked.txt", "second");
    let second_target = repository
        .head()
        .required("read second test HEAD")
        .target()
        .required("read second test HEAD target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    discovered
        .create_local_branch("stable", Some(first_target))
        .required("create initial local branch");

    let error = discovered
        .create_local_branch("stable", Some(second_target))
        .required_err("duplicate local branch must fail");

    assert!(matches!(
        error,
        GitRepositoryError::Reference(details) if details.code == "AlreadyExists"
    ));
    assert_eq!(
        discovered
            .resolve_reference("refs/heads/stable")
            .required("resolve original local branch")
            .target,
        Some(first_target)
    );
    assert_eq!(discovered.info().head, Some(second_target.to_string()));
    drop(repository);
}

#[test]
fn branch_reference_deletes_a_local_branch_and_reports_missing_delete() {
    let (test_repository, repository) = committed_test_repository("branch-delete");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    discovered
        .create_local_branch("temporary", None)
        .required("create local branch to delete");

    discovered
        .delete_local_branch("temporary")
        .required("delete local branch");
    let missing = discovered
        .delete_local_branch("temporary")
        .required_err("deleting a missing local branch must fail");

    assert!(matches!(
        missing,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    assert!(matches!(
        discovered.resolve_reference("refs/heads/temporary"),
        Err(GitRepositoryError::Reference(details)) if details.code == "NotFound"
    ));
    drop(repository);
}

#[test]
fn branch_reference_rejects_invalid_names_before_repository_mutation() {
    let (test_repository, repository) = committed_test_repository("branch-invalid-name");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    for name in ["", "bad branch", "../unsafe"] {
        let create_error = discovered
            .create_local_branch(name, None)
            .required_err("invalid branch name must fail creation");
        assert!(matches!(
            create_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidBranchName"
        ));
        let delete_error = discovered
            .delete_local_branch(name)
            .required_err("invalid branch name must fail deletion");
        assert!(matches!(
            delete_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidBranchName"
        ));
    }
    assert!(!discovered
        .list_references("refs/heads/")
        .required("list branches after invalid names")
        .is_empty());
    drop(repository);
}

#[test]
fn branch_reference_rejects_an_unborn_head_when_no_target_is_supplied() {
    let test_repository = TestRepository::new("branch-unborn");
    Repository::init(test_repository.path()).required("initialize repository");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let error = discovered
        .create_local_branch("future", None)
        .required_err("unborn HEAD must reject implicit branch target");

    assert!(matches!(
        error,
        GitRepositoryError::Reference(details) if details.code == "UnbornHead"
    ));
    assert!(discovered
        .list_references("refs/heads/")
        .required("list branches after unborn-head rejection")
        .is_empty());
}

#[test]
fn fast_forward_local_branch_allows_equal_tip_without_changing_repository_state() {
    let (test_repository, repository) = committed_test_repository("branch-fast-forward-equal");
    let current = repository
        .head()
        .required("read equal-tip test HEAD")
        .target()
        .required("read equal-tip test HEAD target");
    repository
        .reference("refs/heads/main", current, false, "create equal-tip branch")
        .required("create equal-tip branch");
    repository
        .reference(
            "refs/heads/unrelated",
            current,
            false,
            "create unrelated branch",
        )
        .required("create unrelated branch");
    let before_head = repository
        .head()
        .required("read equal-tip HEAD")
        .name()
        .required("read equal-tip HEAD name")
        .to_owned();
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let updated = discovered
        .fast_forward_local_branch("main", current)
        .required("fast-forward equal local branch");

    assert_eq!(updated.name, "refs/heads/main");
    assert_eq!(updated.target, Some(current));
    assert_eq!(discovered.info().head, Some(current.to_string()));
    assert_eq!(
        repository
            .head()
            .required("read unchanged equal-tip HEAD")
            .name()
            .required("read unchanged equal-tip HEAD name"),
        before_head
    );
    assert_eq!(
        discovered
            .resolve_reference("refs/heads/unrelated")
            .required("resolve unchanged unrelated branch")
            .target,
        Some(current)
    );
    drop(repository);
}

#[test]
fn fast_forward_local_branch_allows_a_descendant_target() {
    let (test_repository, repository) = committed_test_repository("branch-fast-forward-descendant");
    let first = repository
        .head()
        .required("read descendant test HEAD")
        .target()
        .required("read descendant test HEAD target");
    repository
        .reference(
            "refs/heads/feature",
            first,
            false,
            "create descendant branch",
        )
        .required("create descendant branch");
    commit_file(&repository, "tracked.txt", "descendant");
    let second = repository
        .head()
        .required("read descendant test updated HEAD")
        .target()
        .required("read descendant test updated HEAD target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let updated = discovered
        .fast_forward_local_branch("feature", second)
        .required("fast-forward descendant local branch");

    assert_eq!(updated.target, Some(second));
    assert_eq!(
        discovered
            .resolve_reference("refs/heads/feature")
            .required("resolve fast-forwarded branch")
            .target,
        Some(second)
    );
    drop(repository);
}

#[test]
fn fast_forward_local_branch_rejects_a_non_descendant_without_mutation() {
    let (test_repository, repository) =
        committed_test_repository("branch-fast-forward-non-descendant");
    let first = repository
        .head()
        .required("read non-descendant test HEAD")
        .target()
        .required("read non-descendant test HEAD target");
    repository
        .reference(
            "refs/heads/feature",
            first,
            false,
            "create non-descendant branch",
        )
        .required("create non-descendant branch");
    commit_file(&repository, "tracked.txt", "second");
    let second = repository
        .head()
        .required("read non-descendant updated HEAD")
        .target()
        .required("read non-descendant updated HEAD target");
    let tree = repository
        .treebuilder(None)
        .required("create non-descendant tree builder")
        .write()
        .required("write non-descendant tree");
    let tree = repository
        .find_tree(tree)
        .required("find non-descendant tree");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .required("create non-descendant test signature");
    let unrelated = repository
        .commit(None, &signature, &signature, "unrelated", &tree, &[])
        .required("create non-descendant commit");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let error = discovered
        .fast_forward_local_branch("feature", unrelated)
        .required_err("non-descendant fast-forward must fail");

    assert!(matches!(
        error,
        GitRepositoryError::Reference(details) if details.code == "FastForwardRequired"
    ));
    assert_eq!(
        discovered
            .resolve_reference("refs/heads/feature")
            .required("resolve unchanged non-descendant branch")
            .target,
        Some(first)
    );
    assert_eq!(discovered.info().head, Some(second.to_string()));
    drop(tree);
    drop(repository);
}

#[test]
fn fast_forward_local_branch_rejects_missing_and_invalid_inputs() {
    let (test_repository, repository) = committed_test_repository("branch-fast-forward-invalid");
    let current = repository
        .head()
        .required("read invalid-input test HEAD")
        .target()
        .required("read invalid-input test HEAD target");
    repository
        .reference(
            "refs/heads/feature",
            current,
            false,
            "create invalid-input branch",
        )
        .required("create invalid-input branch");
    let blob = repository
        .blob(b"not a commit")
        .required("create invalid fast-forward target");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing fast-forward target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    for (name, target, expected_code) in [
        ("missing", missing, "NotFound"),
        ("invalid", blob, "InvalidCommitStart"),
    ] {
        let error = discovered
            .fast_forward_local_branch("feature", target)
            .required_err("invalid fast-forward target must fail");
        assert!(
            matches!(
                error,
                GitRepositoryError::Reference(details) if details.code == expected_code
            ),
            "{name} target returned an unexpected error"
        );
    }
    for name in ["", "bad branch"] {
        let error = discovered
            .fast_forward_local_branch(name, current)
            .required_err("invalid branch name must fail");
        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "InvalidBranchName"
        ));
    }
    let missing_branch = discovered
        .fast_forward_local_branch("missing", current)
        .required_err("missing branch must fail");
    assert!(matches!(
        missing_branch,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    assert_eq!(
        discovered
            .resolve_reference("refs/heads/feature")
            .required("resolve unchanged invalid-input branch")
            .target,
        Some(current)
    );
    drop(repository);
}

#[test]
fn fast_forward_local_branch_preserves_head_index_worktree_and_unrelated_refs() {
    let (test_repository, repository) = committed_test_repository("branch-fast-forward-preserve");
    let first = repository
        .head()
        .required("read preservation test HEAD")
        .target()
        .required("read preservation test HEAD target");
    repository
        .reference(
            "refs/heads/feature",
            first,
            false,
            "create preservation branch",
        )
        .required("create preservation branch");
    repository
        .reference(
            "refs/heads/unrelated",
            first,
            false,
            "create preservation unrelated branch",
        )
        .required("create preservation unrelated branch");
    let before_head = repository
        .head()
        .required("read preservation HEAD")
        .name()
        .required("read preservation HEAD name")
        .to_owned();
    commit_file(&repository, "tracked.txt", "preserved");
    let second = repository
        .head()
        .required("read preservation updated HEAD")
        .target()
        .required("read preservation updated HEAD target");
    fs::write(test_repository.path().join("untracked.txt"), "untracked")
        .required("write preservation untracked file");
    fs::write(test_repository.path().join("staged.txt"), "staged")
        .required("write preservation staged file");
    let mut index = repository.index().required("read preservation index");
    index
        .add_path(Path::new("staged.txt"))
        .required("stage preservation file");
    index.write().required("write preservation index");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_status = discovered
        .worktree_status()
        .required("read preservation worktree status");

    discovered
        .fast_forward_local_branch("feature", second)
        .required("fast-forward preservation branch");

    assert_eq!(
        repository
            .head()
            .required("read preserved HEAD")
            .name()
            .required("read preserved HEAD name"),
        before_head
    );
    assert_eq!(
        discovered
            .worktree_status()
            .required("read preserved worktree status"),
        before_status
    );
    assert_eq!(
        discovered
            .resolve_reference("refs/heads/unrelated")
            .required("resolve preserved unrelated branch")
            .target,
        Some(first)
    );
    drop(repository);
}

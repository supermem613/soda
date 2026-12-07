use super::*;
use crate::dpk::{decode_archive, DpkAction, DpkFileType, DpkManifest, DpkPayloads, DpkRecord};
use crate::test_support::{Required, RequiredErr};

#[test]
fn current_text_type_decodes_explicit_encoding_and_preserves_validation(
) -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!("soda-dpk-encoded-type-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root)?;
    let results = (|| -> Result<_, Box<dyn std::error::Error>> {
        git2::Repository::init(&root)?;
        fs::write(
            root.join(".gitattributes"),
            "tracked.txt text working-tree-encoding=UTF-16LE\n",
        )?;
        let repository = GitRepository::discover(&root)?;
        let path = root.join("tracked.txt");
        fs::write(&path, b"a\0\n\0")?;
        let text = ensure_current_type(&repository, &DpkFileType::Text, &path, "tracked.txt");
        fs::write(&path, [0, 0xd8])?;
        let malformed = ensure_current_type(&repository, &DpkFileType::Text, &path, "tracked.txt");
        fs::write(&path, [0, 0])?;
        let binary = ensure_current_type(&repository, &DpkFileType::Text, &path, "tracked.txt");
        fs::write(root.join(".gitattributes"), "tracked.txt -text\n")?;
        let repository = GitRepository::discover(&root)?;
        let raw = ensure_current_type(&repository, &DpkFileType::Binary, &path, "tracked.txt");
        Ok((text, malformed, binary, raw))
    })();
    fs::remove_dir_all(&root)?;
    let (text, malformed, binary, raw) = results?;
    assert!(text.is_ok(), "encoded text: {text:?}");
    assert!(matches!(malformed, Err(DpkOpsError::Failed(_))));
    assert!(matches!(binary, Err(DpkOpsError::Invalid(_))));
    assert!(raw.is_ok(), "unencoded binary: {raw:?}");
    Ok(())
}

#[cfg(windows)]
struct LegacyAliasPackFixture {
    root: PathBuf,
}

#[cfg(windows)]
impl LegacyAliasPackFixture {
    fn new() -> std::io::Result<Self> {
        let root =
            std::env::temp_dir().join(format!("soda-legacy-alias-pack-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root)?;
        Ok(Self { root })
    }
}

#[cfg(windows)]
impl Drop for LegacyAliasPackFixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.root).required("remove legacy alias pack fixture");
    }
}

#[cfg(windows)]
#[test]
fn pack_refuses_case_equivalent_head_file_and_directory() -> Result<(), Box<dyn std::error::Error>>
{
    let fixture = LegacyAliasPackFixture::new()?;
    let canonical_relative = Path::new("Case.txt");
    let canonical_absolute = fixture.root.join(canonical_relative);
    std::fs::write(&canonical_absolute, b"original\n")?;

    let git = git2::Repository::init(&fixture.root)?;
    let mut index = git.index()?;
    index.add_path(canonical_relative)?;
    index.write()?;
    let base_tree_id = index.write_tree()?;
    let base_tree = git.find_tree(base_tree_id)?;
    let signature = git2::Signature::now("Soda fixture", "case-equivalent-pack@example.invalid")?;
    let original_commit_id = git.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "Synthetic Case.txt base",
        &base_tree,
        &[],
    )?;
    let original_blob_id = git
        .find_commit(original_commit_id)?
        .tree()?
        .get_path(canonical_relative)?
        .id();
    drop(index);
    drop(base_tree);
    drop(git);

    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis()
        .to_string();
    crate::workspace_init::initialize(&fixture.root, timestamp.clone())?;
    let context = crate::workspace_init::cli_workspace(&fixture.root, timestamp)?;

    let git = git2::Repository::open(&fixture.root)?;
    let inside_blob_id = git.blob(b"directory child\n")?;
    let mut directory_builder = git.treebuilder(None)?;
    directory_builder.insert("inside.txt", inside_blob_id, 0o100644)?;
    let directory_tree_id = directory_builder.write()?;
    let mut collision_builder = git.treebuilder(None)?;
    collision_builder.insert("Case.txt", original_blob_id, 0o100644)?;
    collision_builder.insert("case.txt", directory_tree_id, 0o040000)?;
    let collision_tree_id = collision_builder.write()?;
    let collision_tree = git.find_tree(collision_tree_id)?;
    let original_commit = git.find_commit(original_commit_id)?;
    let collision_commit_id = git.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "Synthetic case-equivalent file and directory",
        &collision_tree,
        &[&original_commit],
    )?;

    let requested = ["case.txt".to_owned()];
    let resolved = PackPathResolver::build(context.repository.native_repository(), &requested)
        .and_then(|resolver| resolver.resolve("case.txt"))
        .map_err(|error| error.to_string());
    let head_commit_id = git.head()?.peel_to_commit()?.id();
    let filesystem_bytes = std::fs::read(&canonical_absolute)?;
    assert_eq!(
        (resolved, head_commit_id, filesystem_bytes,),
        (
            Err("ambiguous HEAD paths match case.txt".to_owned()),
            collision_commit_id,
            b"original\n".to_vec(),
        ),
    );
    Ok(())
}

#[cfg(windows)]
#[test]
fn legacy_alias_pack_preserves_canonical_head_and_worktree(
) -> Result<(), Box<dyn std::error::Error>> {
    const CANONICAL_PATH: &str = "src/features/integrations/IntegrationsContent.tsx";
    const LOWERCASE_PATH: &str = "src/features/integrations/integrationscontent.tsx";
    const CHANGE: &str = "photon-manual-verified";

    let fixture = LegacyAliasPackFixture::new()?;
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis()
        .to_string();
    let canonical_relative = Path::new(CANONICAL_PATH);
    let lowercase_relative = Path::new(LOWERCASE_PATH);
    let canonical_absolute = fixture.root.join(canonical_relative);
    std::fs::create_dir_all(
        canonical_absolute
            .parent()
            .ok_or("canonical fixture path has no parent")?,
    )?;
    std::fs::write(&canonical_absolute, b"base\n")?;

    let git = git2::Repository::init(&fixture.root)?;
    let mut index = git.index()?;
    index.add_path(canonical_relative)?;
    index.write()?;
    let tree_id = index.write_tree()?;
    let tree = git.find_tree(tree_id)?;
    let signature = git2::Signature::now("Soda fixture", "legacy-alias-pack@example.invalid")?;
    let commit_id = git.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "Synthetic canonical base",
        &tree,
        &[],
    )?;
    let original_blob_id = git
        .find_commit(commit_id)?
        .tree()?
        .get_path(canonical_relative)?
        .id();
    drop(index);
    drop(tree);
    drop(git);

    crate::workspace_init::initialize(&fixture.root, timestamp.clone())?;
    let context = crate::workspace_init::cli_workspace(&fixture.root, timestamp.clone())?;

    let lowercase_absolute = fixture.root.join(lowercase_relative);
    std::fs::write(&lowercase_absolute, b"edited\n")?;
    let opened_file = OpenedFile {
        workspace_path: LOWERCASE_PATH.to_owned(),
        depot_path: "//depot/src/features/integrations/integrationscontent.tsx".to_owned(),
        action: "edit".to_owned(),
        file_type: "text".to_owned(),
        have_rev: original_blob_id.to_string(),
        opened_at: timestamp.clone(),
        auto: None,
        moved_from: None,
    };
    let changelist = PendingChangelist {
        description: "Legacy lowercase path fixture".to_owned(),
        files: vec![opened_file],
        created_at: timestamp.clone(),
        updated_at: timestamp.clone(),
        blocks: None,
    };
    context
        .store
        .with_pending_lock(&timestamp, move |pending| {
            pending.changelists.insert(CHANGE.to_owned(), changelist);
            pending.chunk_ownership = None;
            Ok(())
        })?;

    let filesystem_bytes = std::fs::read(&lowercase_absolute)?;
    let worktree_lowercase = context
        .repository
        .read_worktree_file_mode(lowercase_relative)?;
    let worktree_canonical = context
        .repository
        .read_worktree_file_mode(canonical_relative)?;
    let head_lowercase = context.repository.read_head_file_mode(lowercase_relative)?;
    let head_canonical = context.repository.read_head_file_mode(canonical_relative)?;
    if filesystem_bytes.as_slice() != b"edited\n" {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("lowercase fixture probe did not read edited bytes: {filesystem_bytes:?}"),
        )
        .into());
    }
    if !matches!(head_canonical, GitFileMode::Regular) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("canonical HEAD probe was not regular: {head_canonical:?}"),
        )
        .into());
    }

    let archive_path = fixture.root.join("photon-manual-verified.dpk");
    let arguments = vec![
        CHANGE.to_owned(),
        "-o".to_owned(),
        archive_path.to_string_lossy().into_owned(),
    ];
    let pack_result = run("pack", &arguments, &fixture.root, None);
    let projected_facets = match pack_result {
        Ok(_) => {
            let archive_bytes = std::fs::read(&archive_path)?;
            let archive = decode_archive(&archive_bytes).map_err(|error| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string())
            })?;
            let record = archive.manifest.records.first().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "decoded pack archive contains no records",
                )
            })?;
            Ok((record.orig.clone(), record.changed.clone()))
        }
        Err(error) => Err(error.to_string()),
    };
    assert_eq!(
        projected_facets,
        Ok((Some(b"base\n".to_vec()), Some(b"edited\n".to_vec()))),
        "legacy pack must preserve canonical HEAD and edited worktree facets; filesystem bytes via lowercase={filesystem_bytes:?}; worktree modes lowercase={worktree_lowercase:?}, canonical={worktree_canonical:?}; HEAD modes lowercase={head_lowercase:?}, canonical={head_canonical:?}"
    );
    Ok(())
}

#[test]
fn path_policy_rejects_traversal_and_absolute_paths() {
    assert!(safe_relative_path("../outside").is_err());
    assert!(safe_relative_path("nested/../../outside").is_err());
    assert!(safe_relative_path("/absolute").is_err());
    assert!(safe_relative_path("nested/file.txt").is_ok());
}

#[test]
fn binary_materialization_is_gated_and_hashes_are_stable() {
    let value = materialize_value(
        "image.bin",
        DpkAction::Add,
        DpkFileType::Binary,
        None,
        Some(vec![0, 255, 1]),
    )
    .required("materialize binary");
    assert_eq!(value["base"], Value::Null);
    assert_eq!(value["post"], Value::Null);
    assert_eq!(value["postSize"], 3);
    assert_eq!(value["postSha"], "046f393ee9d8a6a0754b8ddadce727b4ce35f272");
}

#[test]
fn dpk_record_order_and_bytes_are_deterministic() {
    let first = DpkRecord::new(
        1,
        DpkAction::Add,
        DpkFileType::Text,
        "//depot/b.txt",
        0,
        "//depot/b.txt",
        DpkPayloads::new(None, Some(b"b\n".to_vec()), None),
    );
    let second = DpkRecord::new(
        0,
        DpkAction::Add,
        DpkFileType::Text,
        "//depot/a.txt",
        0,
        "//depot/a.txt",
        DpkPayloads::new(None, Some(b"a\n".to_vec()), None),
    );
    let manifest = DpkManifest::new(
        "soda-native",
        "soda",
        "native",
        0,
        vec!["test".to_owned()],
        vec![first, second],
    );
    let encoded = crate::dpk::encode_archive(&manifest).required("encode DPK archive");
    let decoded = decode_archive(&encoded).required("decode DPK archive");
    assert_eq!(decoded.manifest.records[0].depot_path, "//depot/a.txt");
    assert_eq!(decoded.manifest.records[1].depot_path, "//depot/b.txt");
    assert_eq!(
        crate::dpk::encode_archive(&decoded.manifest).required("re-encode DPK archive"),
        encoded
    );
}

#[test]
fn text_materialization_preserves_sizes_and_hashes() {
    let value = materialize_value(
        "file.txt",
        DpkAction::Edit,
        DpkFileType::Text,
        Some(b"base\n".to_vec()),
        Some(b"post\n".to_vec()),
    )
    .required("materialize text");
    assert_eq!(value["base"], "base\n");
    assert_eq!(value["post"], "post\n");
    assert_eq!(value["baseSize"], 5);
    assert_eq!(value["postSize"], 5);
    assert_eq!(value["binary"], false);
    assert_eq!(value["baseSha"], "df967b96a579e45a18b8251732d16804b2e56a55");
    assert_eq!(value["postSha"], "8b1e502f812c151f7787a41e4c49c12862fe3e7e");
}

#[test]
fn dpk_materialize_reports_default_changelist() {
    let archive = DpkArchive {
        manifest: DpkManifest::new(
            "soda-native",
            "soda",
            "native",
            0,
            Vec::new(),
            vec![DpkRecord::new(
                0,
                DpkAction::Add,
                DpkFileType::Text,
                "//depot/file.txt",
                0,
                "//depot/file.txt",
                DpkPayloads::new(None, Some(b"content\n".to_vec()), None),
            )],
        ),
    };
    let value = materialize_record(&archive, None).required("materialize record");
    assert_eq!(value["cl"], DEFAULT_CHANGELIST);
}

#[test]
fn dpk_safe_relative_path_rejects_vcs_metadata_and_windows_aliases() {
    for unsafe_path in [
        ".git/hooks/pre-commit",
        ".GIT/config",
        ".git./config",
        "sub/.git/config",
        "GIT~1/hooks/pre-commit",
        ".sd/config.json",
        ".SD/git-hooks/pre-commit",
        ".sd./config.json",
        "sub/.sd/config.json",
        "SD~1/config.json",
        r"dir\..\evil.txt",
        "dir\0evil.txt",
    ] {
        let err = safe_relative_path(unsafe_path).required_err(&format!(
            "expected unsafe path {unsafe_path:?} to be rejected"
        ));
        assert!(
            err.to_string().contains("unsafe repository path"),
            "unexpected error for {unsafe_path:?}: {err}"
        );
    }
}

#[test]
fn dpk_apply_rejects_symlinked_parent_directory_escape() {
    let run_id = uuid::Uuid::new_v4();
    let outside = std::env::temp_dir().join(format!("soda-dpk-symlink-outside-{run_id}"));
    let repo_dir = std::env::temp_dir().join(format!("soda-dpk-symlink-repo-{run_id}"));
    let _ = fs::remove_dir_all(&outside);
    let _ = fs::remove_dir_all(&repo_dir);
    fs::create_dir_all(&outside).required("create outside dir");
    fs::create_dir_all(&repo_dir).required("create repo dir");

    let link_path = repo_dir.join("escape");
    #[cfg(unix)]
    let link_created = std::os::unix::fs::symlink(&outside, &link_path).is_ok();
    #[cfg(windows)]
    let link_created = std::os::windows::fs::symlink_dir(&outside, &link_path).is_ok();

    if link_created {
        let err =
            crate::workspace_paths::ensure_no_symlink_ancestors(&repo_dir, "escape/pwned.txt")
                .required_err("symlinked parent directory must be rejected");
        assert!(
            err.to_lowercase().contains("symlink") || err.to_lowercase().contains("escape"),
            "unexpected symlink guard error: {err}"
        );
    }

    let _ = fs::remove_dir_all(&repo_dir);
    let _ = fs::remove_dir_all(&outside);
}

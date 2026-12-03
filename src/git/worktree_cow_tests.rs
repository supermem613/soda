use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct TestDir(PathBuf);

impl TestDir {
    fn new(label: &str) -> TestResult<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("soda-cow-{label}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct FakeRefsBackend {
    supported_platform: bool,
    volumes: HashMap<PathBuf, CowVolumeInfo>,
    cluster_size: u64,
    fail_clone_paths: HashSet<PathBuf>,
    cloned_destinations: Mutex<Vec<PathBuf>>,
}

impl FakeRefsBackend {
    fn new_refs(roots: &[(&Path, u32, bool)]) -> Self {
        let mut volumes = HashMap::new();
        for (root, serial, supports) in roots {
            volumes.insert(
                canonical_or_normalized(root),
                CowVolumeInfo {
                    volume_serial: *serial,
                    supports_block_cloning: *supports,
                },
            );
        }
        Self {
            supported_platform: true,
            volumes,
            cluster_size: 4096,
            fail_clone_paths: HashSet::new(),
            cloned_destinations: Mutex::new(Vec::new()),
        }
    }

    fn volume_for(&self, path: &Path) -> io::Result<CowVolumeInfo> {
        let candidate = canonical_or_normalized(path);
        let mut best: Option<(usize, CowVolumeInfo)> = None;
        for (root, info) in &self.volumes {
            if candidate.starts_with(root) {
                let depth = root.components().count();
                if best.is_none_or(|(best_depth, _)| depth > best_depth) {
                    best = Some((depth, *info));
                }
            }
        }
        best.map(|(_, info)| info)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "unmapped fake volume"))
    }
}

impl CowBackend for FakeRefsBackend {
    type DirHandle = PathBuf;
    type FileHandle = PathBuf;

    fn is_supported_platform(&self) -> bool {
        self.supported_platform
    }

    fn probe_volume(&self, path: &Path) -> io::Result<CowVolumeInfo> {
        self.volume_for(path)
    }

    fn open_directory_locked(&self, path: &Path) -> io::Result<Self::DirHandle> {
        if !path.is_dir() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "not a directory"));
        }
        Ok(path.to_path_buf())
    }

    fn open_relative_regular_file_locked(
        &self,
        root: &Self::DirHandle,
        relative_path: &Path,
    ) -> io::Result<Self::FileHandle> {
        let full = root.join(relative_path);
        let meta = fs::symlink_metadata(&full)?;
        if !meta.file_type().is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not regular file",
            ));
        }
        Ok(full)
    }

    fn stat_open_file(&self, file: &Self::FileHandle) -> io::Result<CowFileStat> {
        let meta = fs::metadata(file)?;
        let (mtime_seconds, mtime_nanoseconds) = file_mtime_unix(file).unwrap_or((0, 0));
        Ok(CowFileStat {
            file_size: meta.len(),
            ctime_seconds: mtime_seconds,
            ctime_nanoseconds: mtime_nanoseconds,
            mtime_seconds,
            mtime_nanoseconds,
        })
    }

    fn open_file_matches_bytes(
        &self,
        file: &Self::FileHandle,
        expected: &[u8],
    ) -> io::Result<bool> {
        use std::io::Read;
        let mut reader = fs::File::open(file)?;
        let mut buf = [0u8; 64 * 1024];
        let mut offset = 0usize;
        while offset < expected.len() {
            let want = (expected.len() - offset).min(buf.len());
            let read = reader.read(&mut buf[..want])?;
            if read == 0 {
                return Ok(false);
            }
            if buf[..read] != expected[offset..offset + read] {
                return Ok(false);
            }
            offset += read;
        }
        let mut extra = [0u8; 1];
        Ok(reader.read(&mut extra)? == 0)
    }

    fn clone_open_file(
        &self,
        source: &Self::FileHandle,
        destination: &Path,
    ) -> io::Result<(CowCloneOutcome, CowFileStat)> {
        if self
            .fail_clone_paths
            .iter()
            .any(|suffix| destination.ends_with(suffix))
        {
            return Err(io::Error::other("simulated clone failure"));
        }
        let bytes = fs::read(source)?;
        fs::write(destination, &bytes)?;
        if let Ok(mut guard) = self.cloned_destinations.lock() {
            guard.push(destination.to_path_buf());
        }
        let bytes_len = bytes.len() as u64;
        let outcome = if bytes.is_empty() {
            CowCloneOutcome::EmptyCreated
        } else if bytes_len < self.cluster_size {
            CowCloneOutcome::ResidentCopied { bytes: bytes_len }
        } else {
            CowCloneOutcome::BlockCloned {
                bytes: bytes_len,
                cluster_size: self.cluster_size as u32,
            }
        };
        let stat = self.stat_open_file(&destination.to_path_buf())?;
        Ok((outcome, stat))
    }
}

fn init_repo_with_files(files: &[(&str, &[u8])]) -> TestResult<(TestDir, Repository, Oid)> {
    let dir = TestDir::new("repo")?;
    let repo = Repository::init(dir.path())?;
    repo.config()?.set_bool("core.autocrlf", false)?;
    for (rel, content) in files {
        let full = dir.path().join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&full, content)?;
    }
    let mut index = repo.index()?;
    index.add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)?;
    index.write()?;
    let tree_id = index.write_tree()?;
    let tree = repo.find_tree(tree_id)?;
    let sig = git2::Signature::now("Marcus Markiewicz", "supermem613@example.com")?;
    let commit_id = repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])?;
    drop(tree);
    drop(index);
    Ok((dir, repo, commit_id))
}

fn register_empty_worktree(repo: &Repository, name: &str, dest: &Path) -> TestResult<Repository> {
    let mut opts = git2::WorktreeAddOptions::new();
    opts.checkout_none(true);
    let _wt = repo.worktree(name, dest, Some(&opts))?;
    Ok(Repository::open(dest)?)
}

fn blob_bytes(repo: &Repository, oid: Oid) -> Result<Vec<u8>, String> {
    repo.find_blob(oid)
        .map(|blob| blob.content().to_vec())
        .map_err(|error| error.to_string())
}

type ExpectedBytesFn = Box<dyn Fn(Oid, &Path) -> Result<Vec<u8>, String>>;

fn raw_blob_reader(worktree_path: &Path) -> impl Fn() -> Result<ExpectedBytesFn, String> + Sync {
    let root = worktree_path.to_path_buf();
    move || {
        let repo = Repository::open(&root).map_err(|error| error.to_string())?;
        Ok(Box::new(move |oid, _rel: &Path| blob_bytes(&repo, oid)))
    }
}

fn checkout_form_reader(
    worktree_path: &Path,
) -> impl Fn() -> Result<ExpectedBytesFn, String> + Sync {
    let root = worktree_path.to_path_buf();
    move || {
        let git =
            crate::git_engine::GitRepository::discover(&root).map_err(|error| error.to_string())?;
        Ok(Box::new(move |oid, rel: &Path| {
            git.read_blob_checkout_worktree_form(oid, rel)
                .map_err(|error| error.to_string())
        }))
    }
}

#[test]
fn clones_large_resident_and_empty_files_and_falls_back_on_dirty_donor_file() -> TestResult {
    let large = vec![b'A'; 8192];
    let small = b"hello refs\n".to_vec();
    let dirty = b"committed version\n".to_vec();
    let (root_dir, repo, commit_id) = init_repo_with_files(&[
        ("large.bin", &large),
        ("sub/small.txt", &small),
        ("empty.txt", b""),
        ("dirty.txt", &dirty),
    ])?;
    // Mutate dirty.txt in the donor worktree with the SAME length to exercise
    // racy-clean byte verification as well as dirty fallback.
    fs::write(root_dir.path().join("dirty.txt"), b"MUTATED!! version\n")?;

    let wt_parent = TestDir::new("wt-one")?;
    let wt_path = wt_parent.path().join("sq-one");
    let linked = register_empty_worktree(&repo, "sq-one", &wt_path)?;

    let backend = FakeRefsBackend::new_refs(&[
        (root_dir.path(), 0x1111, true),
        (wt_parent.path(), 0x1111, true),
    ]);

    let report = materialize_worktree_with_backend(
        &repo,
        &linked,
        &wt_path,
        commit_id,
        None,
        raw_blob_reader(&wt_path),
        &backend,
    )?;

    assert!(report.active);
    assert_eq!(report.reason, COW_REASON_REFS_BLOCK_CLONE);
    assert_eq!(report.cloned_files, 1);
    assert_eq!(report.resident_files, 1);
    assert_eq!(report.empty_files, 1);
    assert_eq!(report.fallback_files, 1);
    assert!(report.donor_path.is_some());

    assert_eq!(fs::read(wt_path.join("large.bin"))?, large);
    assert_eq!(fs::read(wt_path.join("sub/small.txt"))?, small);
    assert_eq!(fs::read(wt_path.join("empty.txt"))?, b"");
    assert_eq!(
        fs::read(wt_path.join("dirty.txt"))?,
        dirty,
        "dirty donor file must fall back to committed Git blob"
    );
    assert!(linked.statuses(None)?.is_empty());
    Ok(())
}

#[test]
fn reports_cross_volume_when_donor_is_refs_and_destination_is_ntfs() -> TestResult {
    let (root_dir, repo, commit_id) = init_repo_with_files(&[("a.txt", b"alpha\n")])?;
    let wt_parent = TestDir::new("wt-xvol")?;
    let wt_path = wt_parent.path().join("sq-xvol");
    let linked = register_empty_worktree(&repo, "sq-xvol", &wt_path)?;

    let backend = FakeRefsBackend::new_refs(&[
        (root_dir.path(), 0xAAAA, true),
        (wt_parent.path(), 0xBBBB, false),
    ]);

    let report = materialize_worktree_with_backend(
        &repo,
        &linked,
        &wt_path,
        commit_id,
        None,
        raw_blob_reader(&wt_path),
        &backend,
    )?;

    assert!(!report.active);
    assert_eq!(report.reason, COW_REASON_CROSS_VOLUME);
    assert_eq!(report.fallback_files, 1);
    assert_eq!(fs::read(wt_path.join("a.txt"))?, b"alpha\n");
    Ok(())
}

#[test]
fn reports_unsupported_filesystem_when_neither_volume_supports_refs() -> TestResult {
    let (root_dir, repo, commit_id) = init_repo_with_files(&[("a.txt", b"alpha\n")])?;
    let wt_parent = TestDir::new("wt-ntfs")?;
    let wt_path = wt_parent.path().join("sq-ntfs");
    let linked = register_empty_worktree(&repo, "sq-ntfs", &wt_path)?;

    let backend = FakeRefsBackend::new_refs(&[
        (root_dir.path(), 0x1111, false),
        (wt_parent.path(), 0x1111, false),
    ]);

    let report = materialize_worktree_with_backend(
        &repo,
        &linked,
        &wt_path,
        commit_id,
        None,
        raw_blob_reader(&wt_path),
        &backend,
    )?;

    assert!(!report.active);
    assert_eq!(report.reason, COW_REASON_UNSUPPORTED_FILESYSTEM);
    assert_eq!(report.fallback_files, 1);
    Ok(())
}

#[test]
fn skips_donor_with_worktree_local_config_or_dirty_gitattributes() -> TestResult {
    let (root_dir, repo, commit_id) = init_repo_with_files(&[("a.txt", b"alpha\n")])?;
    fs::write(root_dir.path().join(".gitattributes"), "* text=auto\n")?;

    let wt_parent = TestDir::new("wt-attr")?;
    let wt_path = wt_parent.path().join("sq-attr");
    let linked = register_empty_worktree(&repo, "sq-attr", &wt_path)?;

    let backend = FakeRefsBackend::new_refs(&[
        (root_dir.path(), 0x1111, true),
        (wt_parent.path(), 0x1111, true),
    ]);

    let report = materialize_worktree_with_backend(
        &repo,
        &linked,
        &wt_path,
        commit_id,
        None,
        raw_blob_reader(&wt_path),
        &backend,
    )?;

    assert!(!report.active);
    assert_eq!(report.reason, COW_REASON_NO_MATCHING_DONOR);
    assert_eq!(report.fallback_files, 1);
    Ok(())
}

#[test]
fn falls_back_only_for_failed_clone_and_preserves_other_cloned_files() -> TestResult {
    let large_a = vec![b'A'; 8192];
    let large_b = vec![b'B'; 8192];
    let (root_dir, repo, commit_id) =
        init_repo_with_files(&[("keep.bin", &large_a), ("fail.bin", &large_b)])?;
    let wt_parent = TestDir::new("wt-partial")?;
    let wt_path = wt_parent.path().join("sq-partial");
    let linked = register_empty_worktree(&repo, "sq-partial", &wt_path)?;

    let mut backend = FakeRefsBackend::new_refs(&[
        (root_dir.path(), 0x1111, true),
        (wt_parent.path(), 0x1111, true),
    ]);
    backend.fail_clone_paths.insert(PathBuf::from("fail.bin"));

    let report = materialize_worktree_with_backend(
        &repo,
        &linked,
        &wt_path,
        commit_id,
        None,
        raw_blob_reader(&wt_path),
        &backend,
    )?;

    assert!(report.active);
    assert_eq!(report.cloned_files, 1);
    assert_eq!(report.fallback_files, 1);
    assert_eq!(fs::read(wt_path.join("keep.bin"))?, large_a);
    assert_eq!(fs::read(wt_path.join("fail.bin"))?, large_b);
    assert!(linked.statuses(None)?.is_empty());
    Ok(())
}

#[test]
fn materializes_only_selected_cone_entries_for_sparse_sidequests() -> TestResult {
    let large = vec![b'X'; 8192];
    let (root_dir, repo, commit_id) = init_repo_with_files(&[
        ("root.txt", b"root\n"),
        ("pkg-a/big.bin", &large),
        ("pkg-b/ignored.bin", &large),
    ])?;
    let wt_parent = TestDir::new("wt-sparse")?;
    let wt_path = wt_parent.path().join("sq-sparse");
    let linked = register_empty_worktree(&repo, "sq-sparse", &wt_path)?;

    let backend = FakeRefsBackend::new_refs(&[
        (root_dir.path(), 0x1111, true),
        (wt_parent.path(), 0x1111, true),
    ]);

    let report = materialize_worktree_with_backend(
        &repo,
        &linked,
        &wt_path,
        commit_id,
        Some(&["pkg-a"]),
        raw_blob_reader(&wt_path),
        &backend,
    )?;

    assert!(report.active);
    assert_eq!(report.cloned_files, 1);
    assert_eq!(report.resident_files, 1);
    assert_eq!(report.fallback_files, 0);
    assert_eq!(
        collect_worktree_files(&wt_path)?,
        vec!["pkg-a/big.bin".to_owned(), "root.txt".to_owned()]
    );
    let index = linked.index()?;
    let root_entry = index
        .get_path(Path::new("root.txt"), 0)
        .ok_or("root entry missing from index")?;
    assert_eq!(
        root_entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits(),
        0
    );
    let selected_entry = index
        .get_path(Path::new("pkg-a/big.bin"), 0)
        .ok_or("selected entry missing from index")?;
    assert_eq!(
        selected_entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits(),
        0
    );
    let skipped = index
        .get_path(Path::new("pkg-b/ignored.bin"), 0)
        .ok_or("sparse entry missing from index")?;
    assert_ne!(
        skipped.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits(),
        0,
        "unselected sparse entry must carry SKIP_WORKTREE in index"
    );
    let sparse_patterns = fs::read_to_string(linked.path().join("info").join("sparse-checkout"))?;
    assert!(sparse_patterns.contains("/pkg-a/\n"));
    // libgit2's raw statuses() does not filter SKIP_WORKTREE entries; verify every
    // non-skipped entry is clean while skipped entries remain omitted from disk.
    let non_skipped_dirty: Vec<(String, Status)> = linked
        .statuses(None)?
        .iter()
        .filter_map(|entry| {
            let path = entry.path().ok()?.to_owned();
            let is_skipped = index
                .get_path(Path::new(&path), 0)
                .is_some_and(|idx_entry| {
                    idx_entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits() != 0
                });
            (!is_skipped).then_some((path, entry.status()))
        })
        .collect();
    assert_eq!(
        non_skipped_dirty,
        Vec::new(),
        "materialized sparse entries must be clean"
    );
    Ok(())
}

#[test]
fn skips_cow_clone_when_gitattributes_requires_eol_conversion() -> TestResult {
    let root_dir = TestDir::new("eol-disqualify")?;
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("main");
    let repo = Repository::init_opts(root_dir.path(), &options)?;
    let mut config = repo.config()?;
    config.set_str("user.name", "Soda CoW Test")?;
    config.set_str("user.email", "soda-cow@example.invalid")?;
    config.set_bool("core.autocrlf", false)?;

    let file_path = root_dir.path().join("file.txt");
    fs::write(&file_path, b"base\0\n")?;
    fs::write(root_dir.path().join(".gitattributes"), b"* text eol=crlf\n")?;
    let older = std::time::SystemTime::now() - std::time::Duration::from_secs(10);
    fs::OpenOptions::new()
        .write(true)
        .open(&file_path)?
        .set_modified(older)?;

    let mut index = repo.index()?;
    index.add_all(["*"], git2::IndexAddOption::DEFAULT, None)?;
    index.write()?;
    let tree_id = index.write_tree()?;
    let tree = repo.find_tree(tree_id)?;
    let sig = git2::Signature::now("Soda CoW Test", "soda-cow@example.invalid")?;
    let head_oid = repo.commit(Some("HEAD"), &sig, &sig, "base", &tree, &[])?;

    let wt_dir = TestDir::new("eol-disqualify-wt")?;
    let wt_path = wt_dir.path().join("child");
    let linked = register_empty_worktree(&repo, "eol-disqualify-wt", &wt_path)?;
    let backend = FakeRefsBackend::new_refs(&[(root_dir.path(), 7, true), (&wt_path, 7, true)]);

    let _report = materialize_worktree_with_backend(
        &repo,
        &linked,
        &wt_path,
        head_oid,
        None,
        checkout_form_reader(&wt_path),
        &backend,
    )?;

    assert_eq!(
        fs::read(wt_path.join("file.txt"))?,
        b"base\0\r\n",
        "worktree_cow must not bypass .gitattributes text/eol conversion by cloning unconverted donor bytes"
    );
    Ok(())
}

#[test]
fn clones_clean_donor_files_under_text_auto_eol_lf_and_rejects_stale_crlf_donor() -> TestResult {
    let dir = TestDir::new("text-auto-eol-lf")?;
    let repo = Repository::init(dir.path())?;
    repo.config()?.set_bool("core.autocrlf", false)?;

    let large_lf: Vec<u8> = b"line of lf text\n".repeat(600);
    let small_lf = b"small lf text\n".to_vec();
    fs::write(dir.path().join(".gitattributes"), b"* text=auto eol=lf\n")?;
    fs::write(dir.path().join("large.txt"), &large_lf)?;
    fs::write(dir.path().join("small.txt"), &small_lf)?;
    fs::write(dir.path().join("stale.txt"), b"hello\r\n")?;

    let older = std::time::SystemTime::now() - std::time::Duration::from_secs(10);
    for name in [".gitattributes", "large.txt", "small.txt", "stale.txt"] {
        fs::OpenOptions::new()
            .write(true)
            .open(dir.path().join(name))?
            .set_modified(older)?;
    }

    let mut index = repo.index()?;
    index.add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)?;
    index.write()?;
    let tree_id = index.write_tree()?;
    let tree = repo.find_tree(tree_id)?;
    let sig = git2::Signature::now("Marcus Markiewicz", "supermem613@example.com")?;
    let head_oid = repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])?;
    drop(tree);
    drop(index);

    let wt_parent = TestDir::new("text-auto-eol-lf-wt")?;
    let wt_path = wt_parent.path().join("sq-lf");
    let linked = register_empty_worktree(&repo, "sq-lf", &wt_path)?;
    let backend =
        FakeRefsBackend::new_refs(&[(dir.path(), 0x2222, true), (wt_parent.path(), 0x2222, true)]);

    let report = materialize_worktree_with_backend(
        &repo,
        &linked,
        &wt_path,
        head_oid,
        None,
        checkout_form_reader(&wt_path),
        &backend,
    )?;

    assert!(report.active, "expected CoW active, got {report:?}");
    assert_eq!(report.reason, COW_REASON_REFS_BLOCK_CLONE);
    assert_eq!(report.cloned_files, 1);
    assert_eq!(report.resident_files, 2);
    assert_eq!(report.fallback_files, 1);
    assert_eq!(fs::read(wt_path.join("large.txt"))?, large_lf);
    assert_eq!(fs::read(wt_path.join("small.txt"))?, small_lf);
    assert_eq!(
        fs::read(wt_path.join("stale.txt"))?,
        b"hello\n",
        "stale CRLF donor file must fall back to LF checkout form"
    );
    assert!(linked.statuses(None)?.is_empty());
    Ok(())
}

#[test]
fn clones_clean_crlf_donor_files_under_text_eol_crlf() -> TestResult {
    let dir = TestDir::new("text-eol-crlf")?;
    let repo = Repository::init(dir.path())?;
    repo.config()?.set_bool("core.autocrlf", false)?;

    let large_crlf: Vec<u8> = b"line of crlf text\r\n".repeat(500);
    fs::write(dir.path().join(".gitattributes"), b"* text eol=crlf\r\n")?;
    fs::write(dir.path().join("large.txt"), &large_crlf)?;
    fs::write(dir.path().join("unconverted.txt"), b"base\0\n")?;

    let older = std::time::SystemTime::now() - std::time::Duration::from_secs(10);
    for name in [".gitattributes", "large.txt", "unconverted.txt"] {
        fs::OpenOptions::new()
            .write(true)
            .open(dir.path().join(name))?
            .set_modified(older)?;
    }

    let mut index = repo.index()?;
    index.add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)?;
    index.write()?;
    let tree_id = index.write_tree()?;
    let tree = repo.find_tree(tree_id)?;
    let sig = git2::Signature::now("Marcus Markiewicz", "supermem613@example.com")?;
    let head_oid = repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])?;
    drop(tree);
    drop(index);

    let wt_parent = TestDir::new("text-eol-crlf-wt")?;
    let wt_path = wt_parent.path().join("sq-crlf");
    let linked = register_empty_worktree(&repo, "sq-crlf", &wt_path)?;
    let backend =
        FakeRefsBackend::new_refs(&[(dir.path(), 0x3333, true), (wt_parent.path(), 0x3333, true)]);

    let report = materialize_worktree_with_backend(
        &repo,
        &linked,
        &wt_path,
        head_oid,
        None,
        checkout_form_reader(&wt_path),
        &backend,
    )?;

    assert!(report.active, "expected CoW active, got {report:?}");
    assert_eq!(report.reason, COW_REASON_REFS_BLOCK_CLONE);
    assert_eq!(report.cloned_files, 1);
    assert_eq!(report.resident_files, 1);
    assert_eq!(report.fallback_files, 1);
    assert_eq!(fs::read(wt_path.join("large.txt"))?, large_crlf);
    assert_eq!(fs::read(wt_path.join("unconverted.txt"))?, b"base\0\r\n");
    assert!(linked.statuses(None)?.is_empty());
    Ok(())
}

#[test]
fn rejects_unconverted_donor_under_core_autocrlf_true_and_clones_clean_crlf_donor() -> TestResult {
    let dir = TestDir::new("autocrlf-true")?;
    let repo = Repository::init(dir.path())?;
    repo.config()?.set_bool("core.autocrlf", true)?;

    let clean_crlf: Vec<u8> = b"clean crlf line\r\n".repeat(550);
    fs::write(dir.path().join("clean.txt"), &clean_crlf)?;
    fs::write(dir.path().join("stale.txt"), b"line1\nline2\n")?;

    let older = std::time::SystemTime::now() - std::time::Duration::from_secs(10);
    for name in ["clean.txt", "stale.txt"] {
        fs::OpenOptions::new()
            .write(true)
            .open(dir.path().join(name))?
            .set_modified(older)?;
    }

    let mut index = repo.index()?;
    index.add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)?;
    index.write()?;
    let tree_id = index.write_tree()?;
    let tree = repo.find_tree(tree_id)?;
    let sig = git2::Signature::now("Marcus Markiewicz", "supermem613@example.com")?;
    let head_oid = repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])?;
    drop(tree);
    drop(index);

    let wt_parent = TestDir::new("autocrlf-true-wt")?;
    let wt_path = wt_parent.path().join("sq-autocrlf");
    let linked = register_empty_worktree(&repo, "sq-autocrlf", &wt_path)?;
    let backend =
        FakeRefsBackend::new_refs(&[(dir.path(), 0x4444, true), (wt_parent.path(), 0x4444, true)]);

    let report = materialize_worktree_with_backend(
        &repo,
        &linked,
        &wt_path,
        head_oid,
        None,
        checkout_form_reader(&wt_path),
        &backend,
    )?;

    assert!(report.active, "expected CoW active, got {report:?}");
    assert_eq!(report.cloned_files, 1);
    assert_eq!(report.fallback_files, 1);
    assert_eq!(fs::read(wt_path.join("clean.txt"))?, clean_crlf);
    assert_eq!(
        fs::read(wt_path.join("stale.txt"))?,
        b"line1\r\nline2\r\n",
        "unconverted LF donor under core.autocrlf=true must fall back to CRLF checkout"
    );
    assert!(linked.statuses(None)?.is_empty());
    Ok(())
}

#[test]
fn disqualifies_legacy_crlf_attribute_from_cow_cloning() -> TestResult {
    let dir = TestDir::new("legacy-crlf")?;
    let repo = Repository::init(dir.path())?;
    repo.config()?.set_bool("core.autocrlf", false)?;
    repo.config()?.set_str("core.eol", "crlf")?;

    let large_lf: Vec<u8> = b"legacy crlf attr line\n".repeat(500);
    fs::write(dir.path().join(".gitattributes"), b"legacy.txt crlf\n")?;
    fs::write(dir.path().join("legacy.txt"), &large_lf)?;
    let older = std::time::SystemTime::now() - std::time::Duration::from_secs(10);
    for name in [".gitattributes", "legacy.txt"] {
        fs::OpenOptions::new()
            .write(true)
            .open(dir.path().join(name))?
            .set_modified(older)?;
    }

    let mut index = repo.index()?;
    index.add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)?;
    index.write()?;
    let tree_id = index.write_tree()?;
    let tree = repo.find_tree(tree_id)?;
    let sig = git2::Signature::now("Marcus Markiewicz", "supermem613@example.com")?;
    let head_oid = repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])?;
    drop(tree);
    drop(index);

    let wt_parent = TestDir::new("legacy-crlf-wt")?;
    let wt_path = wt_parent.path().join("sq-legacy-crlf");
    let linked = register_empty_worktree(&repo, "sq-legacy-crlf", &wt_path)?;
    let backend =
        FakeRefsBackend::new_refs(&[(dir.path(), 0x5555, true), (wt_parent.path(), 0x5555, true)]);

    let report = materialize_worktree_with_backend(
        &repo,
        &linked,
        &wt_path,
        head_oid,
        None,
        checkout_form_reader(&wt_path),
        &backend,
    )?;

    assert!(report.active, "expected .gitattributes to clone cleanly");
    assert_eq!(report.cloned_files, 0);
    assert_eq!(report.resident_files, 1);
    assert_eq!(report.fallback_files, 1);
    let expected_crlf: Vec<u8> = b"legacy crlf attr line\r\n".repeat(500);
    assert_eq!(fs::read(wt_path.join("legacy.txt"))?, expected_crlf);
    assert!(linked.statuses(None)?.is_empty());
    Ok(())
}

#[test]
fn clones_clean_donor_files_when_index_stat_cache_is_unpopulated() -> TestResult {
    let dir = TestDir::new("unpopulated-stat-cache")?;
    let repo = Repository::init(dir.path())?;
    repo.config()?.set_bool("core.autocrlf", false)?;

    let large_bytes: Vec<u8> = b"unpopulated stat line\n".repeat(500);
    fs::write(dir.path().join("clean.txt"), &large_bytes)?;
    fs::write(dir.path().join("dirty.txt"), b"original\n")?;

    let mut index = repo.index()?;
    index.add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)?;
    index.write()?;
    let tree_id = index.write_tree()?;
    let tree = repo.find_tree(tree_id)?;
    let sig = git2::Signature::now("Marcus Markiewicz", "supermem613@example.com")?;
    let head_oid = repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])?;
    // WHY: Mirror sd submit / git read-tree, which writes zeroed stat entries to .git/index.
    index.clear()?;
    index.read_tree(&tree)?;
    index.write()?;
    let clean_entry = index
        .get_path(Path::new("clean.txt"), 0)
        .ok_or("missing clean.txt index entry")?;
    assert_eq!(clean_entry.file_size, 0);
    assert_eq!(clean_entry.mtime.seconds(), 0);
    drop(tree);
    drop(index);

    fs::write(dir.path().join("dirty.txt"), b"modified\n")?;

    let wt_parent = TestDir::new("unpopulated-stat-cache-wt")?;
    let wt_path = wt_parent.path().join("sq-unpopulated");
    let linked = register_empty_worktree(&repo, "sq-unpopulated", &wt_path)?;
    let backend =
        FakeRefsBackend::new_refs(&[(dir.path(), 0x6666, true), (wt_parent.path(), 0x6666, true)]);

    let report = materialize_worktree_with_backend(
        &repo,
        &linked,
        &wt_path,
        head_oid,
        None,
        checkout_form_reader(&wt_path),
        &backend,
    )?;

    assert!(report.active, "expected CoW active, got {report:?}");
    assert_eq!(report.reason, COW_REASON_REFS_BLOCK_CLONE);
    assert_eq!(report.cloned_files, 1);
    assert_eq!(report.fallback_files, 1);
    assert_eq!(fs::read(wt_path.join("clean.txt"))?, large_bytes);
    assert_eq!(fs::read(wt_path.join("dirty.txt"))?, b"original\n");
    assert!(linked.statuses(None)?.is_empty());
    Ok(())
}

#[test]
fn clones_clean_donor_under_ident_attribute_and_rejects_unexpanded_donor() -> TestResult {
    let dir = TestDir::new("ident-attr")?;
    let repo = Repository::init(dir.path())?;
    repo.config()?.set_bool("core.autocrlf", false)?;

    let clean_raw = format!("header $Id$\n{}", "ident payload line\n".repeat(500));
    let stale_raw = "stale $Id$\n".to_owned();
    fs::write(dir.path().join(".gitattributes"), b"*.txt ident\n")?;
    fs::write(dir.path().join("clean.txt"), clean_raw.as_bytes())?;
    fs::write(dir.path().join("stale.txt"), stale_raw.as_bytes())?;

    let mut index = repo.index()?;
    index.add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)?;
    index.write()?;
    let tree_id = index.write_tree()?;
    let tree = repo.find_tree(tree_id)?;
    let clean_oid = tree
        .get_name("clean.txt")
        .ok_or("missing clean.txt blob")?
        .id();
    let stale_oid = tree
        .get_name("stale.txt")
        .ok_or("missing stale.txt blob")?
        .id();
    let sig = git2::Signature::now("Marcus Markiewicz", "supermem613@example.com")?;
    let head_oid = repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])?;
    drop(tree);
    drop(index);

    // WHY: Let libgit2 checkout expand clean.txt as an independent oracle while stale.txt stays unexpanded.
    fs::remove_file(dir.path().join("clean.txt"))?;
    let mut checkout = CheckoutBuilder::new();
    checkout.force();
    repo.checkout_head(Some(&mut checkout))?;
    let expected_clean = fs::read(dir.path().join("clean.txt"))?;
    let expected_id_token = format!("$Id: {clean_oid} $");
    assert!(
        String::from_utf8_lossy(&expected_clean).contains(&expected_id_token),
        "libgit2 checkout must expand $Id$ in donor clean.txt"
    );

    fs::write(dir.path().join("stale.txt"), stale_raw.as_bytes())?;
    let older = std::time::SystemTime::now() - std::time::Duration::from_secs(10);
    for name in [".gitattributes", "clean.txt", "stale.txt"] {
        fs::OpenOptions::new()
            .write(true)
            .open(dir.path().join(name))?
            .set_modified(older)?;
    }
    let mut index = repo.index()?;
    for name in [".gitattributes", "clean.txt", "stale.txt"] {
        index.add_path(Path::new(name))?;
    }
    index.write()?;
    drop(index);

    let wt_parent = TestDir::new("ident-attr-wt")?;
    let wt_path = wt_parent.path().join("sq-ident");
    let linked = register_empty_worktree(&repo, "sq-ident", &wt_path)?;
    let backend =
        FakeRefsBackend::new_refs(&[(dir.path(), 0x7701, true), (wt_parent.path(), 0x7701, true)]);

    let report = materialize_worktree_with_backend(
        &repo,
        &linked,
        &wt_path,
        head_oid,
        None,
        checkout_form_reader(&wt_path),
        &backend,
    )?;

    assert_eq!(
        report.cloned_files, 1,
        "expected clean.txt to CoW-clone: {report:?}"
    );
    assert_eq!(report.resident_files, 1);
    assert_eq!(report.fallback_files, 1);
    assert_eq!(fs::read(wt_path.join("clean.txt"))?, expected_clean);
    assert_eq!(
        fs::read(wt_path.join("stale.txt"))?,
        format!("stale $Id: {stale_oid} $\n").into_bytes()
    );
    assert!(linked.statuses(None)?.is_empty());
    Ok(())
}

#[test]
fn clones_clean_donor_under_working_tree_encoding_and_rejects_unconverted_donor() -> TestResult {
    let dir = TestDir::new("wte-attr")?;
    let repo = Repository::init(dir.path())?;
    repo.config()?.set_bool("core.autocrlf", false)?;

    let utf8_body = "hello utf16 encoding line\n".repeat(300);
    let mut expected_utf16le = Vec::new();
    for unit in utf8_body.encode_utf16() {
        expected_utf16le.extend_from_slice(&unit.to_le_bytes());
    }

    fs::write(
        dir.path().join(".gitattributes"),
        b"*.txt text eol=lf working-tree-encoding=UTF-16LE\n",
    )?;
    fs::write(dir.path().join("clean.txt"), utf8_body.as_bytes())?;
    fs::write(dir.path().join("stale.txt"), b"unconverted utf8\n")?;

    let mut index = repo.index()?;
    index.add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)?;
    index.write()?;
    let tree_id = index.write_tree()?;
    let tree = repo.find_tree(tree_id)?;
    let sig = git2::Signature::now("Marcus Markiewicz", "supermem613@example.com")?;
    let head_oid = repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])?;
    index.clear()?;
    index.read_tree(&tree)?;
    index.write()?;
    drop(tree);
    drop(index);

    // WHY: Write expected UTF-16LE bytes for clean.txt while stale.txt stays raw UTF-8 to verify fallback.
    fs::write(dir.path().join("clean.txt"), &expected_utf16le)?;

    let wt_parent = TestDir::new("wte-attr-wt")?;
    let wt_path = wt_parent.path().join("sq-wte");
    let linked = register_empty_worktree(&repo, "sq-wte", &wt_path)?;
    let backend =
        FakeRefsBackend::new_refs(&[(dir.path(), 0x7702, true), (wt_parent.path(), 0x7702, true)]);

    let report = materialize_worktree_with_backend(
        &repo,
        &linked,
        &wt_path,
        head_oid,
        None,
        checkout_form_reader(&wt_path),
        &backend,
    )?;

    assert_eq!(
        report.cloned_files, 1,
        "expected UTF-16LE clean.txt to CoW-clone: {report:?}"
    );
    assert_eq!(report.resident_files, 1);
    assert_eq!(report.fallback_files, 1);
    assert_eq!(fs::read(wt_path.join("clean.txt"))?, expected_utf16le);
    Ok(())
}

#[test]
fn reports_cluster_aligned_shared_bytes_and_resident_bytes() -> TestResult {
    let partial_tail = vec![b'P'; 70_001];
    let exact_two_clusters = vec![b'E'; 131_072];
    let resident = vec![b'R'; 1_024];
    let (root_dir, repo, commit_id) = init_repo_with_files(&[
        ("partial.bin", &partial_tail),
        ("exact.bin", &exact_two_clusters),
        ("resident.txt", &resident),
        ("empty.txt", b""),
    ])?;

    let wt_parent = TestDir::new("wt-bytes")?;
    let wt_path = wt_parent.path().join("sq-bytes");
    let linked = register_empty_worktree(&repo, "sq-bytes", &wt_path)?;

    let mut backend = FakeRefsBackend::new_refs(&[
        (root_dir.path(), 0x8801, true),
        (wt_parent.path(), 0x8801, true),
    ]);
    backend.cluster_size = 65_536;

    let report = materialize_worktree_with_backend(
        &repo,
        &linked,
        &wt_path,
        commit_id,
        None,
        raw_blob_reader(&wt_path),
        &backend,
    )?;

    assert!(report.active);
    assert_eq!(report.cloned_files, 2);
    assert_eq!(report.resident_files, 1);
    assert_eq!(report.empty_files, 1);
    assert_eq!(report.cluster_size_bytes, Some(65_536));
    assert_eq!(report.cloned_bytes, 70_001 + 131_072);
    assert_eq!(report.shared_bytes, 65_536 + 131_072);
    assert_eq!(report.resident_bytes, 1_024);

    let serialized = serde_json::to_value(&report)?;
    assert_eq!(serialized["clusterSizeBytes"], 65_536);
    assert_eq!(serialized["clonedBytes"], 201_073);
    assert_eq!(serialized["sharedBytes"], 196_608);
    assert_eq!(serialized["residentBytes"], 1_024);

    let legacy_json = r#"{"active":true,"reason":"refs-block-clone","clonedFiles":1,"residentFiles":0,"emptyFiles":0,"fallbackFiles":0}"#;
    let legacy: WorktreeCowReport = serde_json::from_str(legacy_json)?;
    assert_eq!(legacy.cluster_size_bytes, None);
    assert_eq!(legacy.cloned_bytes, 0);
    assert_eq!(legacy.shared_bytes, 0);
    assert_eq!(legacy.resident_bytes, 0);
    Ok(())
}

#[cfg(windows)]
#[test]
fn shared_bytes_for_file_matches_windows_cow_helper() {
    for &(bytes, cluster_size) in &[
        (0u64, 0u32),
        (1024, 0),
        (0, 65_536),
        (4_095, 4_096),
        (4_096, 4_096),
        (70_001, 65_536),
        (131_072, 65_536),
        (u64::MAX / 2, 65_536),
    ] {
        assert_eq!(
            shared_bytes_for_file(bytes, cluster_size),
            soda_windows::cow::shared_bytes_for_file(bytes, cluster_size)
        );
    }
}

#[test]
fn verifies_and_clones_large_worktree_in_parallel_deterministically() -> TestResult {
    use std::sync::atomic::AtomicUsize;
    use std::sync::Condvar;
    use std::time::{Duration, Instant};

    struct ConcurrencyProbeBackend {
        inner: FakeRefsBackend,
        in_flight: AtomicUsize,
        max_in_flight: AtomicUsize,
        expect_concurrent: bool,
        rendezvous: (Mutex<usize>, Condvar),
    }

    impl CowBackend for ConcurrencyProbeBackend {
        type DirHandle = PathBuf;
        type FileHandle = PathBuf;

        fn is_supported_platform(&self) -> bool {
            self.inner.is_supported_platform()
        }

        fn probe_volume(&self, path: &Path) -> io::Result<CowVolumeInfo> {
            self.inner.probe_volume(path)
        }

        fn open_directory_locked(&self, path: &Path) -> io::Result<Self::DirHandle> {
            self.inner.open_directory_locked(path)
        }

        fn open_relative_regular_file_locked(
            &self,
            root: &Self::DirHandle,
            relative_path: &Path,
        ) -> io::Result<Self::FileHandle> {
            self.inner
                .open_relative_regular_file_locked(root, relative_path)
        }

        fn stat_open_file(&self, file: &Self::FileHandle) -> io::Result<CowFileStat> {
            self.inner.stat_open_file(file)
        }

        fn open_file_matches_bytes(
            &self,
            file: &Self::FileHandle,
            expected: &[u8],
        ) -> io::Result<bool> {
            self.inner.open_file_matches_bytes(file, expected)
        }

        fn clone_open_file(
            &self,
            source: &Self::FileHandle,
            destination: &Path,
        ) -> io::Result<(CowCloneOutcome, CowFileStat)> {
            let active = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_in_flight.fetch_max(active, Ordering::SeqCst);
            if self.expect_concurrent {
                let (lock, cvar) = &self.rendezvous;
                if let Ok(mut arrived) = lock.lock() {
                    if *arrived < 2 {
                        *arrived += 1;
                        if *arrived >= 2 {
                            cvar.notify_all();
                        } else {
                            let deadline = Instant::now() + Duration::from_secs(2);
                            while *arrived < 2 {
                                let remaining = deadline.saturating_duration_since(Instant::now());
                                if remaining.is_zero() {
                                    break;
                                }
                                let Ok((guard, _)) = cvar.wait_timeout(arrived, remaining) else {
                                    break;
                                };
                                arrived = guard;
                            }
                        }
                    }
                }
            }
            let result = self.inner.clone_open_file(source, destination);
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            result
        }
    }

    let mut owned_files: Vec<(String, Vec<u8>)> = Vec::new();
    owned_files.push((
        ".gitattributes".to_owned(),
        b"* text=auto eol=lf\n".to_vec(),
    ));
    for idx in 0..80usize {
        let dir = idx / 16;
        let path = format!("dir{dir}/file_{idx:03}.txt");
        let content = if idx % 10 == 0 {
            vec![b'L'; 5_000]
        } else if idx % 15 == 0 {
            Vec::new()
        } else {
            format!("line {idx}\nsecond {idx}\n").into_bytes()
        };
        owned_files.push((path, content));
    }
    let file_refs: Vec<(&str, &[u8])> = owned_files
        .iter()
        .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
        .collect();
    let (root_dir, repo, commit_id) = init_repo_with_files(&file_refs)?;
    fs::write(root_dir.path().join("dir0/file_001.txt"), b"dirty donor\n")?;
    fs::write(root_dir.path().join("dir3/file_050.txt"), vec![b'X'; 5_000])?;

    let wt_parent = TestDir::new("wt-parallel")?;
    let wt_path = wt_parent.path().join("sq-parallel");
    let linked = register_empty_worktree(&repo, "sq-parallel", &wt_path)?;

    let expect_concurrent = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        >= 2;
    let backend = ConcurrencyProbeBackend {
        inner: FakeRefsBackend::new_refs(&[
            (root_dir.path(), 0x9901, true),
            (wt_parent.path(), 0x9901, true),
        ]),
        in_flight: AtomicUsize::new(0),
        max_in_flight: AtomicUsize::new(0),
        expect_concurrent,
        rendezvous: (Mutex::new(0), Condvar::new()),
    };

    let report = materialize_worktree_with_backend(
        &repo,
        &linked,
        &wt_path,
        commit_id,
        None,
        checkout_form_reader(&wt_path),
        &backend,
    )?;

    if expect_concurrent {
        assert!(
            backend.max_in_flight.load(Ordering::SeqCst) >= 2,
            "expected concurrent clone workers on multi-core host, got max_in_flight={}",
            backend.max_in_flight.load(Ordering::SeqCst)
        );
    }

    assert!(report.active);
    assert_eq!(report.fallback_files, 2);
    assert_eq!(
        report.cloned_files + report.resident_files + report.empty_files + report.fallback_files,
        owned_files.len()
    );
    for (rel, expected) in &owned_files {
        assert_eq!(&fs::read(wt_path.join(rel))?, expected, "mismatch at {rel}");
    }
    assert!(linked.statuses(None)?.is_empty());
    Ok(())
}

fn collect_worktree_files(root: &Path) -> TestResult<Vec<String>> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.file_name().and_then(|name| name.to_str()) == Some(".git") {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
            } else {
                let rel = path
                    .strip_prefix(root)?
                    .to_string_lossy()
                    .replace('\\', "/");
                files.push(rel);
            }
        }
    }
    files.sort();
    Ok(files)
}

use std::collections::HashMap;

use super::rename_status::TreeDelta;
use super::*;

pub(crate) struct WorktreeCleanSession<'a> {
    repo: &'a GitRepository,
    filter_pool: crate::checkout_filter::FilterSessionPool,
    clean_drivers: HashMap<String, crate::checkout_filter::Driver>,
    local_eol_config: Option<(AutoCrlfPolicy, Option<CoreEolPolicy>)>,
    effective_clean_config: Option<(AutoCrlfPolicy, bool)>,
    attr_cache: Option<CheckoutAttrCache>,
    index: Option<git2::Index>,
    scratch_repo: Option<git2::Repository>,
    ephemeral_blob_writer: bool,
    /// Whether global attribute files and the attribute file of each folder change line endings only.
    global_only_line_endings: Option<bool>,
    folder_only_line_endings: HashMap<PathBuf, bool>,
}

impl<'a> WorktreeCleanSession<'a> {
    pub(crate) fn new(repo: &'a GitRepository) -> Self {
        Self {
            repo,
            filter_pool: crate::checkout_filter::FilterSessionPool::new(),
            clean_drivers: HashMap::new(),
            local_eol_config: None,
            effective_clean_config: None,
            attr_cache: None,
            index: None,
            scratch_repo: None,
            ephemeral_blob_writer: false,
            global_only_line_endings: None,
            folder_only_line_endings: HashMap::new(),
        }
    }

    pub(crate) fn new_read_only(repo: &'a GitRepository) -> Self {
        Self {
            ephemeral_blob_writer: true,
            ..Self::new(repo)
        }
    }

    /// Reports that Git can change only the line endings of `path`. The clean form of a file is
    /// then the file itself, or the file with LF in place of CRLF.
    ///
    /// WHY: libgit2 reads all attribute files of a path again for each question, which costs about
    /// 0.4 ms for each file. A `false` result only means that libgit2 must decide.
    pub(super) fn only_line_endings(&mut self, path: &Path) -> Result<bool, GitRepositoryError> {
        let global = match self.global_only_line_endings {
            Some(global) => global,
            None => {
                let (_, safecrlf_fatal) = self.cached_effective_clean_config()?;
                let global =
                    !safecrlf_fatal && global_attributes_change_only_line_endings(self.repo);
                self.global_only_line_endings = Some(global);
                global
            }
        };
        if !global {
            return Ok(false);
        }
        for folder in path.ancestors().skip(1) {
            let known = self.folder_only_line_endings.get(folder).copied();
            let only = match known {
                Some(only) => only,
                None => {
                    let only = self.folder_changes_only_line_endings(folder)?;
                    self.folder_only_line_endings
                        .insert(folder.to_path_buf(), only);
                    only
                }
            };
            if !only {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// libgit2 uses the worktree file and also the staged file, so both must be safe.
    fn folder_changes_only_line_endings(
        &mut self,
        folder: &Path,
    ) -> Result<bool, GitRepositoryError> {
        let path = folder.join(".gitattributes");
        let Some(root) = self.repo.info.worktree.as_deref() else {
            return Ok(false);
        };
        if !attribute_file_changes_only_line_endings(&root.join(&path)) {
            return Ok(false);
        }
        let Some(entry) = self.index()?.get_path(&path, 0) else {
            return Ok(true);
        };
        Ok(self
            .repo
            ._repository
            .find_blob(entry.id)
            .is_ok_and(|blob| attributes_change_only_line_endings(blob.content())))
    }

    fn index_blob_has_cr(&mut self, path: &Path) -> Result<bool, GitRepositoryError> {
        let Some(entry) = self.index()?.get_path(path, 0) else {
            return Ok(false);
        };
        let blob = match self.repo._repository.find_blob(entry.id) {
            Ok(blob) => blob,
            Err(_) => return Ok(true),
        };
        Ok(blob.content().contains(&b'\r'))
    }

    fn index(&mut self) -> Result<&git2::Index, GitRepositoryError> {
        if let Some(ref index) = self.index {
            return Ok(index);
        }
        let index = self
            .repo
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        Ok(self.index.insert(index))
    }

    fn cached_scratch_repo(&mut self) -> Result<&git2::Repository, GitRepositoryError> {
        if self.scratch_repo.is_none() {
            let scratch = open_native_repository(&self.repo.info.git_dir)
                .map_err(|error| GitRepositoryError::Discover(error_details(error)))?;
            {
                let odb = scratch
                    .odb()
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                let _memory = odb
                    .add_new_mempack_backend(3)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            }
            self.scratch_repo = Some(scratch);
        }
        self.scratch_repo.as_ref().ok_or_else(|| {
            GitRepositoryError::Reference(GitErrorDetails {
                code: "MissingScratchRepo".to_owned(),
                message: "scratch repository could not be initialized".to_owned(),
            })
        })
    }

    fn cached_local_eol_config(
        &mut self,
    ) -> Result<(AutoCrlfPolicy, Option<CoreEolPolicy>), GitRepositoryError> {
        if let Some(config) = self.local_eol_config {
            return Ok(config);
        }
        let (autocrlf_raw, core_eol_raw) = self.repo.checkout_eol_config_values(true)?;
        let autocrlf = AutoCrlfPolicy::parse_config(autocrlf_raw.as_deref())
            .map_err(GitRepositoryError::CheckoutForm)?;
        let core_eol = CoreEolPolicy::parse_config(core_eol_raw.as_deref())
            .map_err(GitRepositoryError::CheckoutForm)?;
        let parsed = (autocrlf, core_eol);
        self.local_eol_config = Some(parsed);
        Ok(parsed)
    }

    fn cached_effective_clean_config(
        &mut self,
    ) -> Result<(AutoCrlfPolicy, bool), GitRepositoryError> {
        if let Some(config) = self.effective_clean_config {
            return Ok(config);
        }
        let config = self
            .repo
            ._repository
            .config()
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        let autocrlf_raw = match config.get_entry("core.autocrlf") {
            Ok(entry) if entry.has_value() => Some(
                entry
                    .value()
                    .map_err(|error| GitRepositoryError::Config(error_details(error)))?
                    .to_owned(),
            ),
            Ok(_) => None,
            Err(error) if error.code() == ErrorCode::NotFound => None,
            Err(error) => return Err(GitRepositoryError::Config(error_details(error))),
        };
        let autocrlf = AutoCrlfPolicy::parse_config(autocrlf_raw.as_deref())
            .unwrap_or(AutoCrlfPolicy::Enabled);
        let safecrlf_fatal = match config.get_entry("core.safecrlf") {
            Ok(entry) if entry.has_value() => {
                let value = entry
                    .value()
                    .map_err(|error| GitRepositoryError::Config(error_details(error)))?
                    .trim()
                    .to_ascii_lowercase();
                !matches!(value.as_str(), "" | "false" | "0" | "no" | "off" | "warn")
            }
            Ok(_) => false,
            Err(error) if error.code() == ErrorCode::NotFound => false,
            Err(error) => return Err(GitRepositoryError::Config(error_details(error))),
        };
        let parsed = (autocrlf, safecrlf_fatal);
        self.effective_clean_config = Some(parsed);
        Ok(parsed)
    }

    fn clean_driver(
        &mut self,
        name: &str,
    ) -> Result<crate::checkout_filter::Driver, GitRepositoryError> {
        if let Some(driver) = self.clean_drivers.get(name) {
            return Ok(driver.clone());
        }
        let process = self
            .repo
            .config_value(&format!("filter.{name}.process"))?
            .filter(|command| !command.is_empty());
        let command = match &process {
            Some(command) => Some(command.clone()),
            None => self
                .repo
                .config_value(&format!("filter.{name}.clean"))?
                .filter(|command| !command.is_empty()),
        };
        let config = self
            .repo
            ._repository
            .config()
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        let required = match config.get_bool(&format!("filter.{name}.required")) {
            Ok(value) => value,
            Err(error) if error.code() == ErrorCode::NotFound => false,
            Err(error) => return Err(GitRepositoryError::Config(error_details(error))),
        };
        let driver = crate::checkout_filter::Driver {
            name: name.to_owned(),
            command,
            process: process.is_some(),
            required,
        };
        self.clean_drivers.insert(name.to_owned(), driver.clone());
        Ok(driver)
    }

    pub(crate) fn has_custom_filter_or_encoding(
        &mut self,
        path: &Path,
    ) -> Result<bool, GitRepositoryError> {
        validate_checkout_form_path(path)?;
        let attr_cache = self
            .attr_cache
            .get_or_insert_with(|| CheckoutAttrCache::new(self.repo, AttrCheckFlags::default()));
        let attrs = attr_cache.resolve(&self.repo._repository, path)?;
        Ok(attrs.filter_name.is_some() || attrs.encoding.is_some())
    }

    pub(crate) fn clean_worktree_form(
        &mut self,
        path: &Path,
        bytes: &[u8],
    ) -> Result<Vec<u8>, GitRepositoryError> {
        validate_checkout_form_path(path)?;
        let attr_cache = self
            .attr_cache
            .get_or_insert_with(|| CheckoutAttrCache::new(self.repo, AttrCheckFlags::default()));
        let attrs = attr_cache.resolve(&self.repo._repository, path)?;
        let encoding = attrs.encoding;
        let filter_name = attrs.filter_name;
        let eol = attrs.eol;
        let text = attrs.text;
        let ident_set = attrs.ident;

        let (autocrlf, core_eol) = self.cached_local_eol_config()?;
        let policy = CheckoutEolInputs {
            text,
            eol,
            autocrlf,
            core_eol,
        }
        .resolve_checkout_form_policy(encoding);

        let bytes = match filter_name {
            Some(name) => {
                let driver = self.clean_driver(&name)?;
                let root = self
                    .repo
                    .info
                    .worktree
                    .as_deref()
                    .unwrap_or(&self.repo.info.git_dir);
                self.filter_pool
                    .apply(
                        &driver,
                        root,
                        path,
                        bytes,
                        gix_filter::driver::Operation::Clean,
                    )
                    .map_err(GitRepositoryError::CheckoutForm)?
            }
            None => bytes.to_vec(),
        };
        let bytes = if policy.has_encoding() {
            policy
                .clean(&bytes)
                .map_err(GitRepositoryError::CheckoutForm)?
        } else {
            bytes
        };

        /* WHY: When `ident` is unset, libgit2's blob_writer only runs CRLF-to-LF cleaning and
        safecrlf checks. Handle no-op and plain-text CRLF-to-LF in memory to avoid loose object
        writes, readbacks, and scratch repository opens on every Windows CRLF file. */
        if !ident_set {
            if text == CheckoutTextAttr::Unset {
                return Ok(bytes);
            }
            let (effective_autocrlf, safecrlf_fatal) = self.cached_effective_clean_config()?;
            if !safecrlf_fatal {
                if !bytes.contains(&b'\r')
                    || (effective_autocrlf == AutoCrlfPolicy::Disabled
                        && text == CheckoutTextAttr::Unspecified
                        && eol == CheckoutEolAttr::Unspecified)
                {
                    return Ok(bytes);
                }
                let converts_crlf = effective_autocrlf != AutoCrlfPolicy::Disabled
                    || matches!(text, CheckoutTextAttr::Set | CheckoutTextAttr::Auto)
                    || matches!(eol, CheckoutEolAttr::Lf | CheckoutEolAttr::Crlf);
                if converts_crlf
                    && is_definitely_text_with_crlf_only(&bytes)
                    && !self.index_blob_has_cr(path)?
                {
                    return Ok(strip_crlf(&bytes));
                }
            }
        }

        if self.ephemeral_blob_writer {
            // INVARIANT: Read-only callers must not write loose blobs into `.git/objects/`.
            let scratch = self.cached_scratch_repo()?;
            blob_writer_clean(scratch, path, &bytes)
        } else {
            blob_writer_clean(&self.repo._repository, path, &bytes)
        }
    }

    pub(crate) fn path_is_identity_clean(
        &mut self,
        path: &Path,
    ) -> Result<bool, GitRepositoryError> {
        validate_checkout_form_path(path)?;
        let attr_cache = self
            .attr_cache
            .get_or_insert_with(|| CheckoutAttrCache::new(self.repo, AttrCheckFlags::default()));
        let attrs = attr_cache.resolve(&self.repo._repository, path)?;
        if attrs.filter_name.is_some() || attrs.ident {
            return Ok(false);
        }
        let (autocrlf, core_eol) = self.cached_local_eol_config()?;
        let policy = CheckoutEolInputs {
            text: attrs.text,
            eol: attrs.eol,
            autocrlf,
            core_eol,
        }
        .resolve_checkout_form_policy(attrs.encoding);
        if policy.has_encoding() {
            return Ok(false);
        }
        if attrs.text == CheckoutTextAttr::Unset {
            return Ok(true);
        }
        let (effective_autocrlf, safecrlf_fatal) = self.cached_effective_clean_config()?;
        Ok(!safecrlf_fatal
            && effective_autocrlf == AutoCrlfPolicy::Disabled
            && attrs.text == CheckoutTextAttr::Unspecified
            && attrs.eol == CheckoutEolAttr::Unspecified)
    }

    pub(crate) fn finish(self) -> Result<(), GitRepositoryError> {
        self.filter_pool
            .finish()
            .map_err(GitRepositoryError::CheckoutForm)
    }
}

fn global_attributes_change_only_line_endings(repo: &GitRepository) -> bool {
    let Ok(config) = repo._repository.config() else {
        return false;
    };
    let mut files = match config.get_path("core.attributesfile") {
        Ok(path) => vec![path],
        Err(error) if error.code() == ErrorCode::NotFound => Vec::new(),
        Err(_) => return false,
    };
    for (level, name) in [
        (git2::ConfigLevel::System, "gitattributes"),
        (git2::ConfigLevel::ProgramData, "gitattributes"),
        (git2::ConfigLevel::XDG, "attributes"),
    ] {
        let Ok(folders) = git2::opts::search_paths(level) else {
            return false;
        };
        files.extend(folders.into_iter().map(|folder| folder.join(name)));
    }
    for git_dir in [&repo.info.common_git_dir, &repo.info.git_dir] {
        files.push(git_dir.join("info").join("attributes"));
    }
    files
        .iter()
        .all(|file| attribute_file_changes_only_line_endings(file))
}

fn attribute_file_changes_only_line_endings(path: &Path) -> bool {
    match std::fs::read(path) {
        Ok(bytes) => attributes_change_only_line_endings(&bytes),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// A macro can hide a filter, so a file with a macro is not safe. `eol` without a value is an error
/// that the exact check must report.
fn attributes_change_only_line_endings(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    !["filter", "working-tree-encoding", "ident", "[attr]"]
        .iter()
        .any(|name| text.contains(name))
        && text
            .split_ascii_whitespace()
            .all(|word| !word.contains("eol") || matches!(word, "eol=lf" | "eol=crlf"))
        && text
            .split_ascii_whitespace()
            .all(|word| !word.starts_with("text=") || word == "text=auto")
}

fn is_definitely_text_with_crlf_only(bytes: &[u8]) -> bool {
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'\r' {
            if bytes.get(index + 1) != Some(&b'\n') {
                return false;
            }
        } else if byte == 0x7f || (byte < 0x20 && !matches!(byte, b'\t' | b'\n' | 0x0c | 0x1b)) {
            return false;
        }
        index += 1;
    }
    true
}

pub(super) fn strip_crlf(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
            index += 1;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    out
}

fn checkout_eol_form_with_inputs(
    bytes: &[u8],
    policy: CheckoutFormPolicy,
    inputs: CheckoutEolInputs,
) -> Result<Vec<u8>, GitRepositoryError> {
    if matches!(policy, CheckoutFormPolicy::UnsupportedFilter { .. }) {
        return Ok(bytes.to_vec());
    }
    match inputs.resolve_worktree_eol_mode() {
        WorktreeEolMode::Preserve => return Ok(bytes.to_vec()),
        WorktreeEolMode::CrlfAuto if automatic_checkout_preserves(bytes) => {
            return Ok(bytes.to_vec());
        }
        WorktreeEolMode::CrlfAuto | WorktreeEolMode::CrlfExact => {}
    }
    let mut bytes = bytes.to_vec();
    convert_checkout_eol(
        &mut bytes,
        gix_filter::eol::AttributesDigest::TextCrlf,
        gix_filter::eol::Configuration::default(),
    )?;
    Ok(bytes)
}

fn blob_writer_clean(
    repository: &Repository,
    path: &Path,
    bytes: &[u8],
) -> Result<Vec<u8>, GitRepositoryError> {
    // The supplied bytes can be a partial submit, not the file currently on disk.
    // The path hint preserves Git's attribute and automatic binary-detection rules.
    let mut writer = repository
        .blob_writer(Some(path))
        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
    writer.write_all(bytes).map_err(|error| {
        GitRepositoryError::Reference(GitErrorDetails {
            code: format!("Io({:?})", error.kind()),
            message: format!("could not clean {}: {error}", path.display()),
        })
    })?;
    let oid = writer
        .commit()
        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
    let blob = repository
        .find_blob(oid)
        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
    Ok(blob.content().to_vec())
}

pub(super) struct ExactTreeDelta {
    pub(super) status: git2::Delta,
    pub(super) path_bytes: Vec<u8>,
    pub(super) old_oid: Option<Oid>,
    pub(super) new_oid: Option<Oid>,
    pub(super) old_mode: u32,
    pub(super) new_mode: u32,
}

fn git_tree_entry_cmp(
    left_name: &[u8],
    left_is_tree: bool,
    right_name: &[u8],
    right_is_tree: bool,
) -> std::cmp::Ordering {
    let min_len = left_name.len().min(right_name.len());
    match left_name[..min_len].cmp(&right_name[..min_len]) {
        std::cmp::Ordering::Equal => {
            let left_next = if left_name.len() > min_len {
                Some(left_name[min_len])
            } else if left_is_tree {
                Some(b'/')
            } else {
                None
            };
            let right_next = if right_name.len() > min_len {
                Some(right_name[min_len])
            } else if right_is_tree {
                Some(b'/')
            } else {
                None
            };
            left_next.cmp(&right_next)
        }
        ordering => ordering,
    }
}

fn join_tree_path_bytes(prefix: &[u8], name: &[u8]) -> Vec<u8> {
    if prefix.is_empty() {
        name.to_vec()
    } else {
        let mut joined = Vec::with_capacity(prefix.len() + 1 + name.len());
        joined.extend_from_slice(prefix);
        joined.push(b'/');
        joined.extend_from_slice(name);
        joined
    }
}

fn is_regular_blob_mode(mode: u32) -> bool {
    matches!(mode, 0o100644 | 0o100664 | 0o100755)
}

fn push_tree_delta(
    deltas: &mut Vec<ExactTreeDelta>,
    delta: ExactTreeDelta,
    max_deltas: Option<usize>,
) -> bool {
    if max_deltas.is_some_and(|limit| deltas.len() >= limit) {
        return false;
    }
    deltas.push(delta);
    true
}

fn collect_all_tree_leaves(
    repository: &git2::Repository,
    tree: &git2::Tree<'_>,
    prefix: &[u8],
    added: bool,
    max_deltas: Option<usize>,
    deltas: &mut Vec<ExactTreeDelta>,
) -> Result<bool, GitRepositoryError> {
    for entry in tree.iter() {
        let path_bytes = join_tree_path_bytes(prefix, entry.name_bytes());
        let mode = u32::try_from(entry.filemode()).unwrap_or(0);
        if entry.kind() == Some(git2::ObjectType::Tree) {
            let child = repository
                .find_tree(entry.id())
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            if !collect_all_tree_leaves(repository, &child, &path_bytes, added, max_deltas, deltas)?
            {
                return Ok(false);
            }
        } else {
            let delta = if added {
                ExactTreeDelta {
                    status: git2::Delta::Added,
                    path_bytes,
                    old_oid: None,
                    new_oid: Some(entry.id()),
                    old_mode: 0,
                    new_mode: mode,
                }
            } else {
                ExactTreeDelta {
                    status: git2::Delta::Deleted,
                    path_bytes,
                    old_oid: Some(entry.id()),
                    new_oid: None,
                    old_mode: mode,
                    new_mode: 0,
                }
            };
            if !push_tree_delta(deltas, delta, max_deltas) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn diff_trees_recursive(
    repository: &git2::Repository,
    old_tree: &git2::Tree<'_>,
    new_tree: &git2::Tree<'_>,
    prefix: &[u8],
    include_typechange: bool,
    max_deltas: Option<usize>,
    deltas: &mut Vec<ExactTreeDelta>,
) -> Result<bool, GitRepositoryError> {
    if old_tree.id() == new_tree.id() {
        return Ok(true);
    }
    let mut old_iter = old_tree.iter().peekable();
    let mut new_iter = new_tree.iter().peekable();
    loop {
        match (old_iter.peek(), new_iter.peek()) {
            (Some(old_entry), Some(new_entry)) => {
                let old_is_tree = old_entry.kind() == Some(git2::ObjectType::Tree);
                let new_is_tree = new_entry.kind() == Some(git2::ObjectType::Tree);
                match git_tree_entry_cmp(
                    old_entry.name_bytes(),
                    old_is_tree,
                    new_entry.name_bytes(),
                    new_is_tree,
                ) {
                    std::cmp::Ordering::Equal => {
                        let Some(old_entry) = old_iter.next() else {
                            break;
                        };
                        let Some(new_entry) = new_iter.next() else {
                            break;
                        };
                        if old_entry.id() == new_entry.id()
                            && old_entry.filemode() == new_entry.filemode()
                        {
                            continue;
                        }
                        let path_bytes = join_tree_path_bytes(prefix, old_entry.name_bytes());
                        if old_is_tree && new_is_tree {
                            let old_child =
                                repository.find_tree(old_entry.id()).map_err(|error| {
                                    GitRepositoryError::Reference(error_details(error))
                                })?;
                            let new_child =
                                repository.find_tree(new_entry.id()).map_err(|error| {
                                    GitRepositoryError::Reference(error_details(error))
                                })?;
                            if !diff_trees_recursive(
                                repository,
                                &old_child,
                                &new_child,
                                &path_bytes,
                                include_typechange,
                                max_deltas,
                                deltas,
                            )? {
                                return Ok(false);
                            }
                        } else {
                            let old_mode = u32::try_from(old_entry.filemode()).unwrap_or(0);
                            let new_mode = u32::try_from(new_entry.filemode()).unwrap_or(0);
                            let mode_kind_changed = old_mode != new_mode
                                && !(is_regular_blob_mode(old_mode)
                                    && is_regular_blob_mode(new_mode));
                            if mode_kind_changed && !include_typechange {
                                if !push_tree_delta(
                                    deltas,
                                    ExactTreeDelta {
                                        status: git2::Delta::Deleted,
                                        path_bytes: path_bytes.clone(),
                                        old_oid: Some(old_entry.id()),
                                        new_oid: None,
                                        old_mode,
                                        new_mode: 0,
                                    },
                                    max_deltas,
                                ) || !push_tree_delta(
                                    deltas,
                                    ExactTreeDelta {
                                        status: git2::Delta::Added,
                                        path_bytes,
                                        old_oid: None,
                                        new_oid: Some(new_entry.id()),
                                        old_mode: 0,
                                        new_mode,
                                    },
                                    max_deltas,
                                ) {
                                    return Ok(false);
                                }
                            } else {
                                let status = if mode_kind_changed {
                                    git2::Delta::Typechange
                                } else {
                                    git2::Delta::Modified
                                };
                                if !push_tree_delta(
                                    deltas,
                                    ExactTreeDelta {
                                        status,
                                        path_bytes,
                                        old_oid: Some(old_entry.id()),
                                        new_oid: Some(new_entry.id()),
                                        old_mode,
                                        new_mode,
                                    },
                                    max_deltas,
                                ) {
                                    return Ok(false);
                                }
                            }
                        }
                    }
                    std::cmp::Ordering::Less => {
                        let Some(old_entry) = old_iter.next() else {
                            break;
                        };
                        let path_bytes = join_tree_path_bytes(prefix, old_entry.name_bytes());
                        if old_is_tree {
                            let old_child =
                                repository.find_tree(old_entry.id()).map_err(|error| {
                                    GitRepositoryError::Reference(error_details(error))
                                })?;
                            if !collect_all_tree_leaves(
                                repository,
                                &old_child,
                                &path_bytes,
                                false,
                                max_deltas,
                                deltas,
                            )? {
                                return Ok(false);
                            }
                        } else if !push_tree_delta(
                            deltas,
                            ExactTreeDelta {
                                status: git2::Delta::Deleted,
                                path_bytes,
                                old_oid: Some(old_entry.id()),
                                new_oid: None,
                                old_mode: u32::try_from(old_entry.filemode()).unwrap_or(0),
                                new_mode: 0,
                            },
                            max_deltas,
                        ) {
                            return Ok(false);
                        }
                    }
                    std::cmp::Ordering::Greater => {
                        let Some(new_entry) = new_iter.next() else {
                            break;
                        };
                        let path_bytes = join_tree_path_bytes(prefix, new_entry.name_bytes());
                        if new_is_tree {
                            let new_child =
                                repository.find_tree(new_entry.id()).map_err(|error| {
                                    GitRepositoryError::Reference(error_details(error))
                                })?;
                            if !collect_all_tree_leaves(
                                repository,
                                &new_child,
                                &path_bytes,
                                true,
                                max_deltas,
                                deltas,
                            )? {
                                return Ok(false);
                            }
                        } else if !push_tree_delta(
                            deltas,
                            ExactTreeDelta {
                                status: git2::Delta::Added,
                                path_bytes,
                                old_oid: None,
                                new_oid: Some(new_entry.id()),
                                old_mode: 0,
                                new_mode: u32::try_from(new_entry.filemode()).unwrap_or(0),
                            },
                            max_deltas,
                        ) {
                            return Ok(false);
                        }
                    }
                }
            }
            (Some(_), None) => {
                let Some(old_entry) = old_iter.next() else {
                    break;
                };
                let old_is_tree = old_entry.kind() == Some(git2::ObjectType::Tree);
                let path_bytes = join_tree_path_bytes(prefix, old_entry.name_bytes());
                if old_is_tree {
                    let old_child = repository
                        .find_tree(old_entry.id())
                        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                    if !collect_all_tree_leaves(
                        repository,
                        &old_child,
                        &path_bytes,
                        false,
                        max_deltas,
                        deltas,
                    )? {
                        return Ok(false);
                    }
                } else if !push_tree_delta(
                    deltas,
                    ExactTreeDelta {
                        status: git2::Delta::Deleted,
                        path_bytes,
                        old_oid: Some(old_entry.id()),
                        new_oid: None,
                        old_mode: u32::try_from(old_entry.filemode()).unwrap_or(0),
                        new_mode: 0,
                    },
                    max_deltas,
                ) {
                    return Ok(false);
                }
            }
            (None, Some(_)) => {
                let Some(new_entry) = new_iter.next() else {
                    break;
                };
                let new_is_tree = new_entry.kind() == Some(git2::ObjectType::Tree);
                let path_bytes = join_tree_path_bytes(prefix, new_entry.name_bytes());
                if new_is_tree {
                    let new_child = repository
                        .find_tree(new_entry.id())
                        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                    if !collect_all_tree_leaves(
                        repository,
                        &new_child,
                        &path_bytes,
                        true,
                        max_deltas,
                        deltas,
                    )? {
                        return Ok(false);
                    }
                } else if !push_tree_delta(
                    deltas,
                    ExactTreeDelta {
                        status: git2::Delta::Added,
                        path_bytes,
                        old_oid: None,
                        new_oid: Some(new_entry.id()),
                        old_mode: 0,
                        new_mode: u32::try_from(new_entry.filemode()).unwrap_or(0),
                    },
                    max_deltas,
                ) {
                    return Ok(false);
                }
            }
            (None, None) => break,
        }
    }
    Ok(true)
}

/// Computes exact case-sensitive deltas between two Git trees while skipping
/// identical subtree OIDs in O(changed subtrees). Returns `Ok(None)` when
/// `max_deltas` is exceeded.
///
/// WHY: On Windows (`core.ignorecase=true`), libgit2's `diff_tree_to_tree`
/// disables subtree OID short-circuiting and scans every entry in unchanged
/// subtrees.
pub(super) fn diff_trees_exact(
    repository: &git2::Repository,
    old_tree: &git2::Tree<'_>,
    new_tree: &git2::Tree<'_>,
    include_typechange: bool,
    max_deltas: Option<usize>,
) -> Result<Option<Vec<ExactTreeDelta>>, GitRepositoryError> {
    let mut deltas = Vec::new();
    let within_limit = diff_trees_recursive(
        repository,
        old_tree,
        new_tree,
        &[],
        include_typechange,
        max_deltas,
        &mut deltas,
    )?;
    if within_limit {
        Ok(Some(deltas))
    } else {
        Ok(None)
    }
}

impl GitRepository {
    /// Returns each path whose content or mode differs between a commit and a tree.
    pub(crate) fn paths_changed_in_tree(
        &self,
        commit: Oid,
        tree: Oid,
    ) -> Result<Vec<String>, GitRepositoryError> {
        let old = self.tree_for_commit(commit)?;
        let new = self
            ._repository
            .find_tree(tree)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        diff_trees_exact(&self._repository, &old, &new, true, None)?
            .unwrap_or_default()
            .into_iter()
            .map(|delta| {
                String::from_utf8(delta.path_bytes).map_err(|_| GitRepositoryError::NonUtf8Path)
            })
            .collect()
    }

    pub fn list_tree(&self, commit: Oid) -> Result<Vec<GitTreeEntry>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:list-tree");
        let object = self
            ._repository
            .find_object(commit, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_commit_start_error(commit)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        if object.kind() != Some(git2::ObjectType::Commit) {
            return Err(non_commit_start_error(commit));
        }

        let commit = self
            ._repository
            .find_commit(commit)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut entries = Vec::new();
        let mut path_error = None;
        let walk_result = tree.walk(git2::TreeWalkMode::PreOrder, |root, entry| {
            let name = match entry.name() {
                Ok(name) => name,
                Err(_) => {
                    path_error = Some(GitRepositoryError::NonUtf8Path);
                    return git2::TreeWalkResult::Abort;
                }
            };
            entries.push(GitTreeEntry {
                path: format!("{root}{name}"),
                oid: entry.id(),
                mode: entry.filemode(),
                kind: entry.kind(),
            });
            git2::TreeWalkResult::Ok
        });
        if let Some(error) = path_error {
            return Err(error);
        }
        walk_result.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        entries.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(entries)
    }

    pub fn untracked_paths(
        &self,
        include_ignored: bool,
    ) -> Result<Vec<String>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:status");
        let mut options = StatusOptions::new();
        options
            .include_untracked(true)
            .include_ignored(include_ignored)
            .recurse_untracked_dirs(true);
        let statuses = self
            ._repository
            .statuses(Some(&mut options))
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        let mut paths = BTreeSet::new();
        for status_entry in statuses.iter() {
            let status = status_entry.status();
            let is_untracked = status.contains(LibgitStatus::WT_NEW)
                || (include_ignored && status.contains(LibgitStatus::IGNORED));
            if !is_untracked {
                continue;
            }
            let path = std::str::from_utf8(status_entry.path_bytes())
                .map_err(|_| GitRepositoryError::NonUtf8Path)?;
            paths.insert(path.to_owned());
        }
        Ok(paths.into_iter().collect())
    }

    pub fn is_path_ignored(&self, path: &str) -> Result<bool, GitRepositoryError> {
        self._repository
            .is_path_ignored(Path::new(path))
            .map_err(|error| GitRepositoryError::Status(error_details(error)))
    }

    pub fn tree_path<P: AsRef<Path>>(
        &self,
        commit: Oid,
        path: P,
    ) -> Result<Option<GitTreeEntry>, GitRepositoryError> {
        let object = self
            ._repository
            .find_object(commit, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_commit_start_error(commit)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        if object.kind() != Some(git2::ObjectType::Commit) {
            return Err(non_commit_start_error(commit));
        }

        let commit = self
            ._repository
            .find_commit(commit)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let path = path.as_ref();
        let path_string = path
            .to_str()
            .ok_or(GitRepositoryError::NonUtf8Path)?
            .to_owned();
        let entry = match tree.get_path(path) {
            Ok(entry) => entry,
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
            Err(error) => {
                return Err(GitRepositoryError::Reference(error_details(error)));
            }
        };
        entry.name().map_err(|_| GitRepositoryError::NonUtf8Path)?;
        Ok(Some(GitTreeEntry {
            path: path_string,
            oid: entry.id(),
            mode: entry.filemode(),
            kind: entry.kind(),
        }))
    }

    pub fn lookup_tree_entries_at_batch(
        &self,
        commit: Oid,
        paths: &[PathBuf],
    ) -> Result<BTreeMap<PathBuf, Option<GitTreeEntry>>, GitRepositoryError> {
        let mut unique_paths = paths.to_vec();
        unique_paths.sort();
        unique_paths.dedup();

        unique_paths
            .into_iter()
            .map(|path| {
                let entry = self.tree_path(commit, &path)?;
                Ok((path, entry))
            })
            .collect()
    }

    pub fn lookup_blob_at<P: AsRef<Path>>(
        &self,
        commit: Oid,
        path: P,
    ) -> Result<Option<Oid>, GitRepositoryError> {
        Ok(self
            .tree_path(commit, path)?
            .and_then(|entry| (entry.kind == Some(git2::ObjectType::Blob)).then_some(entry.oid)))
    }

    pub fn lookup_blobs_at_batch(
        &self,
        commit: Oid,
        paths: &[PathBuf],
    ) -> Result<BTreeMap<PathBuf, Option<Oid>>, GitRepositoryError> {
        let mut unique_paths = paths.to_vec();
        unique_paths.sort();
        unique_paths.dedup();

        unique_paths
            .into_iter()
            .map(|path| {
                let oid = self.lookup_blob_at(commit, &path)?;
                Ok((path, oid))
            })
            .collect()
    }

    pub fn read_blobs_at_batch(
        &self,
        commit: Oid,
        paths: &[PathBuf],
    ) -> Result<BTreeMap<PathBuf, Option<Vec<u8>>>, GitRepositoryError> {
        let mut unique_paths = paths.to_vec();
        unique_paths.sort();
        unique_paths.dedup();

        unique_paths
            .into_iter()
            .map(|path| {
                let contents = self
                    .lookup_blob_at(commit, &path)?
                    .map(|oid| self.read_blob(oid))
                    .transpose()?;
                Ok((path, contents))
            })
            .collect()
    }

    pub fn diff_commits(
        &self,
        old: Oid,
        new: Oid,
    ) -> Result<Vec<GitDiffEntry>, GitRepositoryError> {
        let old_commit = self.commit_start(old)?;
        let new_commit = self.commit_start(new)?;
        let old_tree = old_commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let new_tree = new_commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let deltas = diff_trees_exact(&self._repository, &old_tree, &new_tree, false, None)?
            .unwrap_or_default();
        let mut entries = deltas
            .into_iter()
            .map(|delta| {
                let path = std::str::from_utf8(&delta.path_bytes)
                    .map(str::to_owned)
                    .map_err(|_| GitRepositoryError::NonUtf8Path)?;
                let (old_path, new_path) = match delta.status {
                    git2::Delta::Added => (None, Some(path)),
                    git2::Delta::Deleted => (Some(path), None),
                    _ => (Some(path.clone()), Some(path)),
                };
                Ok(GitDiffEntry {
                    status: delta.status,
                    old_path,
                    new_path,
                    old_oid: delta.old_oid,
                    new_oid: delta.new_oid,
                })
            })
            .collect::<Result<Vec<_>, GitRepositoryError>>()?;
        entries.sort_by(|left, right| {
            left.new_path
                .as_deref()
                .or(left.old_path.as_deref())
                .cmp(&right.new_path.as_deref().or(right.old_path.as_deref()))
                .then_with(|| left.old_path.cmp(&right.old_path))
                .then_with(|| left.new_path.cmp(&right.new_path))
        });
        Ok(entries)
    }

    pub(crate) fn diff_commit_from_first_parent(
        &self,
        commit: Oid,
    ) -> Result<Vec<GitDiffEntry>, GitRepositoryError> {
        if let Some(parent) = self.commit_parents(commit)?.into_iter().next() {
            return self.diff_commits(parent, commit);
        }
        Ok(self
            .list_tree(commit)?
            .into_iter()
            .filter(|entry| entry.kind == Some(git2::ObjectType::Blob))
            .map(|entry| GitDiffEntry {
                status: git2::Delta::Added,
                old_path: None,
                new_path: Some(entry.path),
                old_oid: None,
                new_oid: Some(entry.oid),
            })
            .collect())
    }

    pub fn commit_name_status(&self, oid: Oid) -> Result<Vec<u8>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:diff-trees");
        let commit = self.commit_start(oid)?;
        let new_tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let parent = if commit.parent_count() == 0 {
            None
        } else {
            Some(
                commit
                    .parent(0)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?,
            )
        };
        let old_tree = parent
            .as_ref()
            .map(|parent| parent.tree())
            .transpose()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let compare = crate::perf::sample("git:compare-trees");
        let diff = self
            ._repository
            .diff_tree_to_tree(old_tree.as_ref(), Some(&new_tree), None)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        drop(compare);
        Ok(name_status(&self.tree_deltas_with_moves(diff)?))
    }

    pub fn diff_commit_to_worktree(
        &self,
        start: Oid,
    ) -> Result<Vec<GitDiffEntry>, GitRepositoryError> {
        self.diff_commit_to_worktree_scoped(Some(start), &[], false)
    }

    /// A `start` of `None` compares with an empty tree, for a repository without commits.
    pub(crate) fn diff_commit_to_worktree_scoped(
        &self,
        start: Option<Oid>,
        pathspecs: &[String],
        disable_pathspec_match: bool,
    ) -> Result<Vec<GitDiffEntry>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:diff-worktree");
        let tree = start
            .map(|start| {
                self.commit_start(start)?
                    .tree()
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))
            })
            .transpose()?;
        let mut options = DiffOptions::new();
        options.include_untracked(true).recurse_untracked_dirs(true);
        if !pathspecs.is_empty() {
            options.disable_pathspec_match(disable_pathspec_match);
            for pathspec in pathspecs {
                options.pathspec(pathspec);
            }
        }
        let scan = crate::perf::sample("git:scan-worktree");
        let diff = self
            ._repository
            .diff_tree_to_workdir_with_index(tree.as_ref(), Some(&mut options))
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        drop(scan);
        crate::perf::add("git:changed-files", diff.deltas().len());
        let _check = crate::perf::sample("git:check-changed-files");
        let odb = self
            ._repository
            .odb()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut entries = Vec::new();
        let mut clean_session = WorktreeCleanSession::new_read_only(self);
        for delta in diff.deltas() {
            let old_path = diff_path(delta.old_file().path())?;
            let new_path = diff_path(delta.new_file().path())?;
            if delta.status() == git2::Delta::Modified
                && delta.old_file().mode() == delta.new_file().mode()
                && matches!(
                    delta.new_file().mode(),
                    git2::FileMode::Blob | git2::FileMode::BlobExecutable
                )
            {
                if let Some(path) = new_path.as_deref() {
                    if self.is_phantom_unchanged_modified_delta(
                        &odb,
                        &mut clean_session,
                        Path::new(path),
                        delta.old_file().id(),
                        delta.new_file().size(),
                    )? {
                        continue;
                    }
                }
            }
            let (old_path, new_path) = match delta.status() {
                git2::Delta::Added | git2::Delta::Untracked => (None, new_path),
                git2::Delta::Deleted => (old_path, None),
                _ => (old_path, new_path),
            };
            entries.push(GitDiffEntry {
                status: delta.status(),
                old_path,
                new_path,
                old_oid: diff_oid(delta.old_file().id()),
                new_oid: diff_oid(delta.new_file().id()),
            });
        }
        clean_session.finish()?;
        entries.sort_by(|left, right| {
            left.new_path
                .as_deref()
                .or(left.old_path.as_deref())
                .cmp(&right.new_path.as_deref().or(right.old_path.as_deref()))
                .then_with(|| left.old_path.cmp(&right.old_path))
                .then_with(|| left.new_path.cmp(&right.new_path))
        });
        Ok(entries)
    }

    /// Returns true when a `Delta::Modified` worktree blob is byte-identical to `old_oid`
    /// after applying checkout/clean filters, allowing phantom-dirty index entries to be dropped.
    fn is_phantom_unchanged_modified_delta(
        &self,
        odb: &git2::Odb<'_>,
        clean_session: &mut WorktreeCleanSession<'_>,
        path: &Path,
        old_oid: Oid,
        delta_new_size: u64,
    ) -> Result<bool, GitRepositoryError> {
        if old_oid.is_zero() {
            return Ok(false);
        }
        if clean_session.path_is_identity_clean(path)? {
            // WHY: Skip reading and hashing truly modified files whose disk length already differs
            // from the base blob header when no filter or EOL conversion can alter byte length.
            let worktree_len = if delta_new_size > 0 {
                Some(delta_new_size)
            } else {
                self.info
                    .worktree
                    .as_deref()
                    .and_then(|root| std::fs::symlink_metadata(root.join(path)).ok())
                    .map(|metadata| metadata.len())
            };
            if let (Some(disk_len), Ok((blob_len, git2::ObjectType::Blob))) =
                (worktree_len, odb.read_header(old_oid))
            {
                if disk_len != blob_len as u64 {
                    return Ok(false);
                }
            }
            let Ok(Some(bytes)) = self.read_worktree_bytes(path) else {
                return Ok(false);
            };
            let oid = Oid::hash_object(git2::ObjectType::Blob, &bytes)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            return Ok(oid == old_oid);
        }

        let Ok(Some(bytes)) = self.read_worktree_bytes(path) else {
            return Ok(false);
        };
        let Ok(clean) = clean_session.clean_worktree_form(path, &bytes) else {
            return Ok(false);
        };
        let oid = Oid::hash_object(git2::ObjectType::Blob, &clean)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(oid == old_oid)
    }

    pub fn object_kind(&self, oid: Oid) -> Result<git2::ObjectType, GitRepositoryError> {
        let object = self._repository.find_object(oid, None).map_err(|error| {
            if error.code() == ErrorCode::NotFound {
                missing_object_error(oid)
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })?;
        object.kind().ok_or_else(|| unknown_object_kind_error(oid))
    }

    pub fn object_sizes(&self, oids: &[Oid]) -> Result<BTreeMap<Oid, usize>, GitRepositoryError> {
        let mut unique_oids = oids.to_vec();
        unique_oids.sort_unstable();
        unique_oids.dedup();

        let odb = self
            ._repository
            .odb()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut sizes = BTreeMap::new();
        for oid in unique_oids {
            let object = match odb.read(oid) {
                Ok(object) => object,
                Err(error) if error.code() == ErrorCode::NotFound => continue,
                Err(error) => {
                    return Err(GitRepositoryError::Reference(error_details(error)));
                }
            };
            sizes.insert(oid, object.data().len());
        }
        Ok(sizes)
    }

    pub fn list_objects(
        &self,
        base: Oid,
        head: Oid,
    ) -> Result<Vec<GitObjectEntry>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:walk-history");
        self.commit_start(base)?;
        self.commit_start(head)?;

        let mut excluded_objects = BTreeMap::new();
        let no_exclusions = BTreeSet::new();
        let mut base_walk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        base_walk
            .set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        base_walk
            .push(base)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        for result in base_walk {
            let oid =
                result.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let commit = self
                ._repository
                .find_commit(oid)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            excluded_objects.entry(oid).or_insert(None);
            let tree = commit
                .tree()
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            self.collect_tree_objects(&tree, &no_exclusions, &mut excluded_objects)?;
        }
        let excluded_oids = excluded_objects.into_keys().collect::<BTreeSet<_>>();

        let mut objects = BTreeMap::new();
        let mut head_walk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        head_walk
            .set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        head_walk
            .push(head)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        head_walk
            .hide(base)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        for result in head_walk {
            let oid =
                result.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let commit = self
                ._repository
                .find_commit(oid)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            objects.entry(oid).or_insert(None);
            let tree = commit
                .tree()
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            self.collect_tree_objects(&tree, &excluded_oids, &mut objects)?;
        }

        Ok(objects
            .into_iter()
            .map(|(oid, path)| GitObjectEntry { oid, path })
            .collect())
    }

    pub fn read_blob(&self, oid: Oid) -> Result<Vec<u8>, GitRepositoryError> {
        let object = self._repository.find_object(oid, None).map_err(|error| {
            if error.code() == ErrorCode::NotFound {
                missing_object_error(oid)
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })?;
        if object.kind() != Some(git2::ObjectType::Blob) {
            return Err(non_blob_object_error(oid));
        }
        let blob = self
            ._repository
            .find_blob(oid)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(blob.content().to_vec())
    }

    /// Returns the paths that the commit holds. No commit holds no paths.
    pub(crate) fn paths_in_commit(
        &self,
        commit: Option<&str>,
        paths: &[String],
    ) -> Result<Vec<String>, GitRepositoryError> {
        let Some(commit) = commit else {
            return Ok(Vec::new());
        };
        let tree = Oid::from_str(commit)
            .and_then(|id| self._repository.find_commit(id))
            .and_then(|commit| commit.tree())
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(paths
            .iter()
            .filter(|path| tree.get_path(Path::new(path)).is_ok())
            .cloned()
            .collect())
    }

    pub fn read_blob_at_head<P: AsRef<Path>>(
        &self,
        path: P,
    ) -> Result<Option<Vec<u8>>, GitRepositoryError> {
        let Some(head) = self.optional_head_commit()? else {
            return Ok(None);
        };
        self.lookup_blob_at(head, path)?
            .map(|oid| self.read_blob(oid))
            .transpose()
    }

    pub(super) fn filter_checkout_bytes_with_name(
        &self,
        path: &Path,
        bytes: &[u8],
        filter_name: Option<&str>,
        operation: gix_filter::driver::Operation,
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let Some(name) = filter_name else {
            return Ok(bytes.to_vec());
        };
        let driver = self.checkout_filter_driver_for_name(name, operation)?;
        driver
            .apply(
                self.info.worktree.as_deref().unwrap_or(&self.info.git_dir),
                path,
                bytes,
                operation,
            )
            .map_err(GitRepositoryError::CheckoutForm)
    }

    fn checkout_filter_driver_for_name(
        &self,
        name: &str,
        operation: gix_filter::driver::Operation,
    ) -> Result<crate::checkout_filter::Driver, GitRepositoryError> {
        let process = self
            .config_value(&format!("filter.{name}.process"))?
            .filter(|command| !command.is_empty());
        let command = match &process {
            Some(command) => Some(command.clone()),
            None => self
                .config_value(&format!("filter.{name}.{}", operation.as_str()))?
                .filter(|command| !command.is_empty()),
        };
        let config = self
            ._repository
            .config()
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        let required = match config.get_bool(&format!("filter.{name}.required")) {
            Ok(value) => value,
            Err(error) if error.code() == ErrorCode::NotFound => false,
            Err(error) => return Err(GitRepositoryError::Config(error_details(error))),
        };
        Ok(crate::checkout_filter::Driver {
            name: name.to_owned(),
            command,
            process: process.is_some(),
            required,
        })
    }

    pub(crate) fn worktree_clean_session(&self) -> WorktreeCleanSession<'_> {
        WorktreeCleanSession::new(self)
    }

    pub(crate) fn read_only_clean_session(&self) -> WorktreeCleanSession<'_> {
        WorktreeCleanSession::new_read_only(self)
    }

    pub fn clean_worktree_form<P: AsRef<Path>>(
        &self,
        path: P,
        bytes: &[u8],
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let mut session = WorktreeCleanSession::new(self);
        let cleaned = session.clean_worktree_form(path.as_ref(), bytes)?;
        session.finish()?;
        Ok(cleaned)
    }

    pub(crate) fn tree_for_commit(
        &self,
        commit: Oid,
    ) -> Result<git2::Tree<'_>, GitRepositoryError> {
        let commit = self
            ._repository
            .find_commit(commit)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))
    }

    pub(crate) fn read_blob_from_tree(
        &self,
        tree: &git2::Tree<'_>,
        path: &Path,
    ) -> Result<Option<(Oid, Vec<u8>)>, GitRepositoryError> {
        validate_repository_relative_path(path)?;
        let entry = match tree.get_path(path) {
            Ok(entry) => entry,
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
            Err(error) => return Err(GitRepositoryError::Reference(error_details(error))),
        };
        if entry.kind() != Some(git2::ObjectType::Blob) {
            return Ok(None);
        }
        let oid = entry.id();
        let blob = self
            ._repository
            .find_blob(oid)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(Some((oid, blob.content().to_vec())))
    }

    pub(crate) fn read_file_mode_from_tree(
        tree: &git2::Tree<'_>,
        path: &Path,
    ) -> Result<GitFileMode, GitRepositoryError> {
        validate_repository_relative_path(path)?;
        let entry = match tree.get_path(path) {
            Ok(entry) => entry,
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(GitFileMode::Missing),
            Err(error) => return Err(GitRepositoryError::Reference(error_details(error))),
        };
        git_tree_file_mode(entry.filemode())
    }

    pub fn read_blob_worktree_form<P: AsRef<Path>>(
        &self,
        oid: Oid,
        path: P,
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let bytes = self.read_blob(oid)?;
        self.worktree_form_from_bytes(path, &bytes)
    }

    pub(crate) fn worktree_form_from_bytes<P: AsRef<Path>>(
        &self,
        path: P,
        bytes: &[u8],
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let (autocrlf, core_eol) = self.local_checkout_eol_policies()?;
        self.worktree_form_from_bytes_with_policies(path, bytes, autocrlf, core_eol)
    }
}

pub(crate) struct CheckoutWorktreeFormSession<'a> {
    repo: &'a GitRepository,
    autocrlf: AutoCrlfPolicy,
    core_eol: Option<CoreEolPolicy>,
    attr_cache: CheckoutAttrCache,
}

impl<'a> CheckoutWorktreeFormSession<'a> {
    pub(crate) fn worktree_form_from_bytes<P: AsRef<Path>>(
        &mut self,
        path: P,
        bytes: &[u8],
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let path = path.as_ref();
        validate_checkout_form_path(path)?;
        let attrs = self.attr_cache.resolve(&self.repo._repository, path)?;
        let inputs = CheckoutEolInputs {
            text: attrs.text,
            eol: attrs.eol,
            autocrlf: self.autocrlf,
            core_eol: self.core_eol,
        };
        let policy = inputs.resolve_checkout_form_policy(attrs.encoding);
        let bytes = self
            .repo
            .checkout_builtin_form_with_inputs(bytes, policy, inputs)?;
        self.repo.filter_checkout_bytes_with_name(
            path,
            &bytes,
            attrs.filter_name.as_deref(),
            gix_filter::driver::Operation::Smudge,
        )
    }

    pub(crate) fn read_blob_worktree_form<P: AsRef<Path>>(
        &mut self,
        oid: Oid,
        path: P,
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let bytes = self.repo.read_blob(oid)?;
        self.worktree_form_from_bytes(path, &bytes)
    }
}

pub(crate) struct CheckoutIndexFormReader {
    repo: GitRepository,
    attr_cache: CheckoutAttrCache,
}

impl CheckoutIndexFormReader {
    pub(crate) fn read_blob(&self, oid: Oid) -> Result<Vec<u8>, GitRepositoryError> {
        self.repo.read_blob(oid)
    }

    pub(crate) fn read_blob_index_worktree_form_with_policies(
        &mut self,
        oid: Oid,
        path: &Path,
        autocrlf: AutoCrlfPolicy,
        core_eol: Option<CoreEolPolicy>,
    ) -> Result<Vec<u8>, GitRepositoryError> {
        validate_checkout_form_path(path)?;
        let attrs = self.attr_cache.resolve(&self.repo._repository, path)?;
        let inputs = CheckoutEolInputs {
            text: attrs.text,
            eol: attrs.eol,
            autocrlf,
            core_eol,
        };
        let policy = inputs.resolve_checkout_form_policy(attrs.encoding);
        let blob = self
            .repo
            ._repository
            .find_blob(oid)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        self.repo
            .checkout_builtin_form_with_inputs(blob.content(), policy, inputs)
    }
}

impl GitRepository {
    pub(crate) fn checkout_worktree_form_session(
        &self,
    ) -> Result<CheckoutWorktreeFormSession<'_>, GitRepositoryError> {
        let (autocrlf, core_eol) = self.local_checkout_eol_policies()?;
        Ok(CheckoutWorktreeFormSession {
            repo: self,
            autocrlf,
            core_eol,
            attr_cache: CheckoutAttrCache::new(self, AttrCheckFlags::default()),
        })
    }

    pub(crate) fn checkout_index_form_reader_at_paths<I, S>(
        &self,
        commit: Oid,
        paths: I,
    ) -> Result<CheckoutIndexFormReader, GitRepositoryError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let repo = self.checkout_form_reader_at_paths(commit, paths)?;
        let attr_cache = CheckoutAttrCache::new(&repo, AttrCheckFlags::INDEX_ONLY);
        Ok(CheckoutIndexFormReader { repo, attr_cache })
    }
}

impl GitRepository {
    pub(crate) fn worktree_form_from_bytes_with_policies<P: AsRef<Path>>(
        &self,
        path: P,
        bytes: &[u8],
        autocrlf: AutoCrlfPolicy,
        core_eol: Option<CoreEolPolicy>,
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let path = path.as_ref();
        validate_checkout_form_path(path)?;
        let attrs =
            read_checkout_form_attributes(&self._repository, path, AttrCheckFlags::default())?;
        let inputs = CheckoutEolInputs {
            text: attrs.text,
            eol: attrs.eol,
            autocrlf,
            core_eol,
        };
        let policy = inputs.resolve_checkout_form_policy(attrs.encoding);
        let bytes = self.checkout_builtin_form_with_inputs(bytes, policy, inputs)?;
        self.filter_checkout_bytes_with_name(
            path,
            &bytes,
            attrs.filter_name.as_deref(),
            gix_filter::driver::Operation::Smudge,
        )
    }

    pub(crate) fn checkout_form_reader_at(&self, commit: Oid) -> Result<Self, GitRepositoryError> {
        let reader = Self::open(&self.info.git_dir)?;
        let tree = reader
            ._repository
            .find_commit(commit)
            .and_then(|commit| commit.tree())
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut index = git2::Index::new()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        index
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        drop(tree);
        // Base attributes must not come from pending edits. This index is memory-only
        // and belongs to a separate repository handle, not the source handle.
        reader
            ._repository
            .set_index(&mut index)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(reader)
    }

    pub(crate) fn checkout_form_reader_at_paths<I, S>(
        &self,
        commit: Oid,
        paths: I,
    ) -> Result<Self, GitRepositoryError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let reader = Self::open(&self.info.git_dir)?;
        let tree = reader
            ._repository
            .find_commit(commit)
            .and_then(|commit| commit.tree())
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut index = git2::Index::new()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut checked_dirs = BTreeSet::new();
        checked_dirs.insert(String::new());
        for path in paths {
            let mut prefix = path.as_ref();
            while let Some((dir, _)) = prefix.rsplit_once('/') {
                if !checked_dirs.insert(dir.to_owned()) {
                    break;
                }
                prefix = dir;
            }
        }
        // WHY: INDEX_ONLY attribute lookup reads only `.gitattributes` entries along target ancestors.
        for dir in checked_dirs {
            let attr_path = if dir.is_empty() {
                ".gitattributes".to_owned()
            } else {
                format!("{dir}/.gitattributes")
            };
            let entry = match tree.get_path(Path::new(&attr_path)) {
                Ok(entry) => entry,
                Err(error) if error.code() == ErrorCode::NotFound => continue,
                Err(error) => return Err(GitRepositoryError::Reference(error_details(error))),
            };
            if entry.kind() != Some(git2::ObjectType::Blob) {
                continue;
            }
            let blob = reader
                ._repository
                .find_blob(entry.id())
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let index_entry = git2::IndexEntry {
                ctime: git2::IndexTime::new(0, 0),
                mtime: git2::IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: u32::try_from(entry.filemode()).unwrap_or(0o100644),
                uid: 0,
                gid: 0,
                file_size: u32::try_from(blob.size()).unwrap_or(u32::MAX),
                id: entry.id(),
                flags: 0,
                flags_extended: 0,
                path: attr_path.into_bytes(),
            };
            index
                .add(&index_entry)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        }
        drop(tree);
        reader
            ._repository
            .set_index(&mut index)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(reader)
    }

    pub(crate) fn read_blob_index_worktree_form(
        &self,
        oid: Oid,
        path: &Path,
    ) -> Result<Vec<u8>, GitRepositoryError> {
        self.read_blob_worktree_form_with_scope(oid, path, true, false)
    }

    pub(crate) fn local_checkout_eol_policies(
        &self,
    ) -> Result<(AutoCrlfPolicy, Option<CoreEolPolicy>), GitRepositoryError> {
        let (autocrlf_raw, core_eol_raw) = self.checkout_eol_config_values(true)?;
        let autocrlf = AutoCrlfPolicy::parse_config(autocrlf_raw.as_deref())
            .map_err(GitRepositoryError::CheckoutForm)?;
        let core_eol = CoreEolPolicy::parse_config(core_eol_raw.as_deref())
            .map_err(GitRepositoryError::CheckoutForm)?;
        Ok((autocrlf, core_eol))
    }

    pub(crate) fn read_blob_checkout_worktree_form(
        &self,
        oid: Oid,
        path: &Path,
    ) -> Result<Vec<u8>, GitRepositoryError> {
        // WHY: libgit2 checkout_index reads effective Git config (including global core.autocrlf
        // and core.eol) and expands +ident before EOL/encoding conversion.
        self.read_blob_worktree_form_with_scope(oid, path, false, true)
    }

    fn read_blob_worktree_form_with_scope(
        &self,
        oid: Oid,
        path: &Path,
        local_only: bool,
        expand_ident: bool,
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let (policy, inputs, _) =
            self.resolve_checkout_form_details(path, AttrCheckFlags::INDEX_ONLY, local_only)?;
        let blob = self
            ._repository
            .find_blob(oid)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let ident_expanded;
        let input_bytes: &[u8] = if expand_ident {
            match checkout_form_attribute(
                &self._repository,
                path,
                "ident",
                AttrCheckFlags::INDEX_ONLY,
            )? {
                AttrValue::Unspecified | AttrValue::False => blob.content(),
                AttrValue::True => {
                    ident_expanded = crate::checkout_form::expand_checkout_ident(
                        blob.content(),
                        &oid.to_string(),
                    );
                    &ident_expanded
                }
                AttrValue::String(value) => {
                    return Err(malformed_checkout_attribute("ident", value));
                }
                AttrValue::Bytes(value) => {
                    return Err(malformed_checkout_attribute_bytes("ident", value));
                }
            }
        } else {
            blob.content()
        };
        self.checkout_builtin_form_with_inputs(input_bytes, policy, inputs)
    }

    fn checkout_builtin_form_with_inputs(
        &self,
        bytes: &[u8],
        policy: CheckoutFormPolicy,
        inputs: CheckoutEolInputs,
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let (encoding, policy) = match policy {
            CheckoutFormPolicy::Encoded { encoding, eol } => (
                Some(encoding),
                match eol {
                    CheckoutFormEol::Preserve => CheckoutFormPolicy::Preserve,
                    CheckoutFormEol::Lf => CheckoutFormPolicy::Lf,
                    CheckoutFormEol::Crlf => CheckoutFormPolicy::Crlf,
                },
            ),
            policy => (None, policy),
        };
        let bytes = checkout_eol_form_with_inputs(bytes, policy, inputs)?;
        // Reads fail before smudge on malformed encoding. SDK mutation's diagnostic
        // and continue behavior must not be used for reads or public DPK apply.
        convert_checkout_form(
            &bytes,
            &CheckoutFormPolicy::with_encoding(encoding, CheckoutFormPolicy::Preserve),
        )
        .map_err(GitRepositoryError::CheckoutForm)
    }

    pub fn read_head_worktree_form<P: AsRef<Path>>(
        &self,
        path: P,
    ) -> Result<Option<Vec<u8>>, GitRepositoryError> {
        let path = path.as_ref();
        let Some(bytes) = self.read_blob_at_head(path)? else {
            return Ok(None);
        };
        self.worktree_form_from_bytes(path, &bytes).map(Some)
    }

    pub fn visit_blob_chunks<F>(
        &self,
        oid: Oid,
        chunk_size: usize,
        mut visitor: F,
    ) -> Result<(), GitRepositoryError>
    where
        F: FnMut(&[u8]),
    {
        if chunk_size == 0 {
            return Err(invalid_blob_chunk_size_error());
        }
        let object = self._repository.find_object(oid, None).map_err(|error| {
            if error.code() == ErrorCode::NotFound {
                missing_object_error(oid)
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })?;
        if object.kind() != Some(git2::ObjectType::Blob) {
            return Err(non_blob_object_error(oid));
        }
        let blob = self
            ._repository
            .find_blob(oid)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        for chunk in blob.content().chunks(chunk_size) {
            visitor(chunk);
        }
        Ok(())
    }

    pub fn read_blobs(
        &self,
        oids: &[Oid],
    ) -> Result<BTreeMap<Oid, Option<Vec<u8>>>, GitRepositoryError> {
        let mut unique_oids = oids.to_vec();
        unique_oids.sort_unstable();
        unique_oids.dedup();

        let mut blobs = BTreeMap::new();
        for oid in unique_oids {
            let contents = match self._repository.find_object(oid, None) {
                Ok(object) if object.kind() == Some(git2::ObjectType::Blob) => Some(
                    self._repository
                        .find_blob(oid)
                        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                        .content()
                        .to_vec(),
                ),
                Ok(_) => None,
                Err(error) if error.code() == ErrorCode::NotFound => None,
                Err(error) => {
                    return Err(GitRepositoryError::Reference(error_details(error)));
                }
            };
            blobs.insert(oid, contents);
        }
        Ok(blobs)
    }
}

/// Writes the name-status format of libgit2.
fn name_status(deltas: &[TreeDelta]) -> Vec<u8> {
    let suffix = |mode: u32| if mode & 0o100 == 0 { b' ' } else { b'*' };
    let mut output = Vec::new();
    for delta in deltas {
        output.push(match delta.status {
            git2::Delta::Added => b'A',
            git2::Delta::Deleted => b'D',
            git2::Delta::Modified => b'M',
            git2::Delta::Renamed => b'R',
            git2::Delta::Copied => b'C',
            git2::Delta::Typechange => b'T',
            _ => continue,
        });
        output.push(b'\t');
        output.extend_from_slice(&delta.old_path);
        let has_two_modes = delta.old_mode != 0 && delta.new_mode != 0;
        if delta.old_path != delta.new_path || (has_two_modes && delta.old_mode != delta.new_mode) {
            output.extend_from_slice(&[suffix(delta.old_mode), b' ']);
            output.extend_from_slice(&delta.new_path);
            output.push(suffix(delta.new_mode));
        } else if suffix(delta.old_mode) == b'*' {
            output.push(b'*');
        }
        output.push(b'\n');
    }
    output
}

pub(super) fn index_matches_tree_exact(
    repository: &Repository,
    head_tree: &git2::Tree<'_>,
    index: &git2::Index,
) -> Result<bool, GitRepositoryError> {
    if index.has_conflicts() {
        return Ok(false);
    }
    let intent_to_add = git2::IndexEntryExtendedFlag::INTENT_TO_ADD.bits();
    let mut index_entries: HashMap<Vec<u8>, (Oid, u32)> = HashMap::with_capacity(index.len());
    for entry in index.iter() {
        if entry.flags & 0x3000 != 0 || entry.flags_extended & intent_to_add != 0 {
            return Ok(false);
        }
        if index_entries
            .insert(entry.path, (entry.id, entry.mode))
            .is_some()
        {
            return Ok(false);
        }
    }
    let mut matched = 0usize;
    let mut stack: Vec<(git2::Tree<'_>, Vec<u8>)> = vec![(head_tree.clone(), Vec::new())];
    let mut path_buf: Vec<u8> = Vec::new();
    while let Some((tree, prefix)) = stack.pop() {
        crate::perf::add("git:folders-read", 1);
        for tree_entry in tree.iter() {
            path_buf.clear();
            path_buf.extend_from_slice(&prefix);
            if !path_buf.is_empty() {
                path_buf.push(b'/');
            }
            path_buf.extend_from_slice(tree_entry.name_bytes());
            match tree_entry.kind() {
                Some(git2::ObjectType::Tree) => {
                    let subtree = repository
                        .find_tree(tree_entry.id())
                        .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
                    stack.push((subtree, path_buf.clone()));
                }
                Some(git2::ObjectType::Blob | git2::ObjectType::Commit) => {
                    let expected_mode = tree_entry.filemode() as u32;
                    match index_entries.get(path_buf.as_slice()) {
                        Some(&(oid, mode)) if oid == tree_entry.id() && mode == expected_mode => {
                            matched += 1;
                        }
                        _ => return Ok(false),
                    }
                }
                _ => return Ok(false),
            }
        }
    }
    Ok(matched == index_entries.len())
}

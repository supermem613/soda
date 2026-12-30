use super::*;
use sha2::{Digest, Sha256};

const ALL_HEADS: &str = "refs/heads/*:refs/heads/*";

#[derive(Default)]
struct FetchedRefs {
    tip: Option<Oid>,
    heads: Vec<(String, Oid)>,
}

pub(crate) struct PublicationEndpoint {
    pub(crate) url: String,
    pub(crate) split: bool,
    pub(crate) id: Option<String>,
    guarded: bool,
    pub(crate) no_redirects: bool,
    pub(crate) local_lease: Option<Oid>,
}

impl PublicationEndpoint {
    pub(crate) fn resolve(remote: GitRemote) -> Result<Self, GitRepositoryError> {
        let split = remote
            .push_url
            .as_ref()
            .is_some_and(|url| url != &remote.fetch_url);
        let url = remote.push_url.unwrap_or(remote.fetch_url);
        let id = if is_ssh_remote_url(&url) {
            // SSH host aliases and SCP-style paths are resolved by the transport.
            endpoint_id(&ssh_transport::SshTransport::resolve(&url)?.url)
        } else {
            endpoint_id(&url)
        };
        Ok(Self {
            url,
            split,
            id,
            guarded: false,
            no_redirects: false,
            local_lease: None,
        })
    }

    pub(crate) fn require_id(mut self, expected: &str) -> Option<Self> {
        if self.id.as_deref() != Some(expected) {
            return None;
        }
        self.guarded = true;
        Some(self)
    }

    fn check_transport(&self, address: &str) -> Result<(), GitRepositoryError> {
        if self.id.is_some() && self.id != self.transport_id(address) {
            return Err(endpoint_changed());
        }
        Ok(())
    }
}

pub(super) fn endpoint_id(address: &str) -> Option<String> {
    let mut digest = Sha256::new();
    if let Some((scheme, rest)) = address.split_once("://") {
        // A query can select a different repository or carry credentials. Never
        // collapse redacted URLs to the same lease or hash their secrets.
        if rest.contains(['?', '#', '\\']) {
            return None;
        }
        let parsed = url::Url::parse(address).ok()?;
        // libgit2 sends /~ paths relative to an SSH account. Removing the
        // account would make different home repositories share an ID.
        if parsed.scheme() == "ssh" && parsed.path().starts_with("/~") {
            return None;
        }
        if parsed.scheme() == "file" {
            let path = local_receive::file_endpoint_path(address)?;
            return Some(local_receive::path_id(&path, true));
        } else {
            parsed.host_str()?;
            let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
            let host = authority
                .rsplit_once('@')
                .map_or(authority, |(_, host)| host);
            if host.is_empty() {
                return None;
            }
            digest.update(scheme);
            digest.update(b"://");
            digest.update(host);
            digest.update(path);
        }
    } else {
        // Bind relative paths and links to the repository actually inspected.
        let path = Path::new(address).canonicalize().ok()?;
        return Some(local_receive::path_id(&path, false));
    }
    Some(digest_to_hex(&digest.finalize()))
}

impl GitRepository {
    pub fn list_remotes(&self) -> Result<Vec<GitRemote>, GitRepositoryError> {
        let remote_names = self
            ._repository
            .remotes()
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        let mut result = Vec::new();
        for remote_name in remote_names.iter() {
            let remote_name = remote_name
                .map_err(|error| GitRepositoryError::Remote(error_details(error)))?
                .ok_or_else(|| {
                    non_utf8_remote_metadata_error("name", "remote name is not valid UTF-8")
                })?;
            let remote = self
                ._repository
                .find_remote(remote_name)
                .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
            let fetch_url = remote_metadata_text(remote.url_bytes(), "fetch URL", remote_name)?;
            let push_url = remote
                .pushurl_bytes()
                .map(|push_url| remote_metadata_text(push_url, "push URL", remote_name))
                .transpose()?;
            result.push(GitRemote {
                name: remote_name.to_owned(),
                fetch_url,
                push_url,
            });
        }
        result.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(result)
    }

    pub fn has_remote(&self, remote_name: &str) -> Result<bool, GitRepositoryError> {
        if remote_name.is_empty() {
            return Ok(false);
        }
        match self._repository.find_remote(remote_name) {
            Ok(_) => Ok(true),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
            Err(error) => Err(GitRepositoryError::Remote(error_details(error))),
        }
    }

    pub(crate) fn publication_remote(&self, name: &str) -> Result<GitRemote, GitRepositoryError> {
        let remote = self
            ._repository
            .find_remote(name)
            .map_err(map_remote_error)?;
        self.check_push_destination(name)?;
        Ok(GitRemote {
            name: name.to_owned(),
            fetch_url: remote.url().map_err(map_remote_error)?.to_owned(),
            push_url: remote
                .pushurl()
                .map_err(map_remote_error)?
                .map(str::to_owned),
        })
    }

    fn check_push_destination(&self, name: &str) -> Result<(), GitRepositoryError> {
        // libgit2 returns one rewritten URL. Check multiplicity without using raw
        // config values as transport addresses.
        let config = self._repository.config().map_err(map_remote_error)?;
        for key in ["pushurl", "url"] {
            let mut entries = match config.multivar(&format!("remote.{name}.{key}"), None) {
                Ok(entries) => entries,
                Err(error) if error.code() == ErrorCode::NotFound => continue,
                Err(error) => return Err(map_remote_error(error)),
            };
            let mut first = None;
            while let Some(entry) = entries.next() {
                let value = entry.map_err(map_remote_error)?.value_bytes();
                if first.get_or_insert_with(|| value.to_vec()).as_slice() != value {
                    return Err(GitRepositoryError::Remote(GitErrorDetails {
                        code: "AmbiguousPushEndpoint".to_owned(),
                        message: "publish inspection must use exactly one effective push endpoint"
                            .to_owned(),
                    }));
                }
            }
            if first.is_some_and(|value| !value.is_empty()) {
                break;
            }
        }
        Ok(())
    }

    fn pinned_remote(&self, endpoint: &str) -> Result<git2::Remote<'_>, GitRepositoryError> {
        let remote = self
            ._repository
            .remote_anonymous(endpoint)
            .map_err(map_remote_error)?;
        // Anonymous handles can apply URL rewrites a second time.
        if remote.url().map_err(map_remote_error)? != endpoint
            || remote_effective_url(&remote, Direction::Push)? != Some(endpoint)
        {
            return Err(endpoint_changed());
        }
        Ok(remote)
    }

    pub(crate) fn publication_tip(
        &self,
        name: &str,
        endpoint: &PublicationEndpoint,
        branch: &str,
    ) -> Result<Option<Oid>, GitRepositoryError> {
        let reference = format!("refs/heads/{branch}");
        self.fetch_remote_internal(name, &[&reference], None, true, Some(endpoint))
            .map(|refs| refs.tip)
    }

    pub(crate) fn publication_heads(
        &self,
        name: &str,
        endpoint: &PublicationEndpoint,
    ) -> Result<Vec<(String, Oid)>, GitRepositoryError> {
        self.fetch_remote_internal(name, &[ALL_HEADS], None, true, Some(endpoint))
            .map(|refs| refs.heads)
    }

    pub fn fetch_remote(
        &self,
        remote_name: &str,
        refspecs: &[&str],
    ) -> Result<Option<Oid>, GitRepositoryError> {
        self.fetch_remote_internal(remote_name, refspecs, None, true, None)
            .map(|refs| refs.tip)
    }

    pub fn fetch_remote_authenticated(
        &self,
        remote_name: &str,
        refspecs: &[&str],
        provider: Option<GitCredentialProvider>,
    ) -> Result<Option<Oid>, GitRepositoryError> {
        self.fetch_remote_internal(remote_name, refspecs, provider, false, None)
            .map(|refs| refs.tip)
    }

    fn fetch_remote_internal(
        &self,
        remote_name: &str,
        refspecs: &[&str],
        mut provider: Option<GitCredentialProvider>,
        resolve_configured_provider: bool,
        inspection: Option<&PublicationEndpoint>,
    ) -> Result<FetchedRefs, GitRepositoryError> {
        if remote_name.is_empty() {
            return Err(empty_remote_name_error());
        }

        let mut direct_remote = match inspection {
            Some(endpoint) => self.pinned_remote(&endpoint.url)?,
            None => self
                ._repository
                .find_remote(remote_name)
                .map_err(map_remote_error)?,
        };
        let remote_url = remote_effective_url(&direct_remote, Direction::Fetch)?;
        let trace =
            crate::transport_trace::TransportTrace::resolve(self.info().worktree.as_deref());
        let downloaded = if let Some(url) = remote_url.filter(|url| is_ssh_remote_url(url)) {
            let ssh = match provider
                .as_mut()
                .and_then(|provider| provider.ssh_transport.take())
            {
                Some(ssh) => ssh,
                None => {
                    let ssh = ssh_transport::SshTransport::resolve(url)?;
                    if resolve_configured_provider {
                        let callback = ssh.credential_callback()?;
                        provider = Some(GitCredentialProvider {
                            callback,
                            ssh_transport: None,
                        });
                    }
                    ssh
                }
            };
            if let Some(endpoint) = inspection {
                endpoint.check_transport(&ssh.url)?;
            }
            let scoped = ssh.repository(&self._repository, remote_name, false)?;
            let mut remote = scoped
                .find_remote(remote_name)
                .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
            if inspection.is_some() && remote.url().map_err(map_remote_error)? != ssh.url {
                return Err(endpoint_changed());
            }
            fetch_remote_with_provider(
                &mut remote,
                remote_name,
                refspecs,
                provider,
                Some(ssh.trust),
                trace,
                inspection,
            )?
        } else {
            if resolve_configured_provider && remote_url.is_some_and(is_https_remote_url) {
                let config = self
                    ._repository
                    .config()
                    .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
                provider = Some(git_config_credential_provider(config));
            }
            if let Some(endpoint) = inspection {
                endpoint.check_transport(&endpoint.url)?;
            }
            fetch_remote_with_provider(
                &mut direct_remote,
                remote_name,
                refspecs,
                provider,
                None,
                trace,
                inspection,
            )?
        };
        if inspection.is_some() {
            return Ok(downloaded);
        }

        let mut fetched_target = None;
        match self._repository.fetchhead_foreach(|_, _, oid, _| {
            fetched_target = Some(*oid);
            false
        }) {
            Ok(()) => Ok(FetchedRefs {
                tip: fetched_target,
                ..Default::default()
            }),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(FetchedRefs::default()),
            Err(error) => Err(GitRepositoryError::Remote(error_details(error))),
        }
    }

    pub fn push_remote(
        &self,
        remote_name: &str,
        refspecs: &[&str],
    ) -> Result<(), GitRepositoryError> {
        self.push_remote_internal(remote_name, refspecs, None, true, PushGuards::default())
    }

    pub fn push_remote_authenticated(
        &self,
        remote_name: &str,
        refspecs: &[&str],
        provider: Option<GitCredentialProvider>,
    ) -> Result<(), GitRepositoryError> {
        self.push_remote_authenticated_with_expectations(
            remote_name,
            refspecs,
            provider,
            None,
            None,
        )
    }

    pub fn push_remote_with_lease(
        &self,
        remote_name: &str,
        refspecs: &[&str],
        target_ref: &str,
        expected: Oid,
    ) -> Result<(), GitRepositoryError> {
        self.push_remote_internal(
            remote_name,
            refspecs,
            None,
            true,
            PushGuards {
                lease: Some((target_ref.to_owned(), expected)),
                ..PushGuards::default()
            },
        )
    }

    pub fn push_remote_pinned(
        &self,
        remote_name: &str,
        refspecs: &[&str],
        target_ref: &str,
        expected_dst: Oid,
        lease: Option<Oid>,
    ) -> Result<(), GitRepositoryError> {
        self.push_remote_at(remote_name, refspecs, target_ref, expected_dst, lease, None)
    }

    pub(crate) fn push_remote_at(
        &self,
        remote_name: &str,
        refspecs: &[&str],
        target_ref: &str,
        expected_dst: Oid,
        lease: Option<Oid>,
        endpoint: Option<&PublicationEndpoint>,
    ) -> Result<(), GitRepositoryError> {
        self.push_remote_internal(
            remote_name,
            refspecs,
            None,
            true,
            PushGuards {
                lease: lease.map(|expected| (target_ref.to_owned(), expected)),
                pinned_dst: Some((target_ref.to_owned(), expected_dst)),
                endpoint,
            },
        )
    }

    pub(super) fn push_remote_authenticated_with_expectations(
        &self,
        remote_name: &str,
        refspecs: &[&str],
        provider: Option<GitCredentialProvider>,
        lease: Option<(String, Oid)>,
        pinned_dst: Option<(String, Oid)>,
    ) -> Result<(), GitRepositoryError> {
        self.push_remote_internal(
            remote_name,
            refspecs,
            provider,
            false,
            PushGuards {
                lease,
                pinned_dst,
                endpoint: None,
            },
        )
    }

    fn push_remote_internal(
        &self,
        remote_name: &str,
        refspecs: &[&str],
        mut provider: Option<GitCredentialProvider>,
        resolve_configured_provider: bool,
        guards: PushGuards<'_>,
    ) -> Result<(), GitRepositoryError> {
        if remote_name.is_empty() {
            return Err(empty_remote_name_error());
        }

        let endpoint = guards.endpoint;
        let mut direct_remote = self
            ._repository
            .find_remote(remote_name)
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        if let Some(endpoint) = endpoint {
            let expected = endpoint.url.as_str();
            self.check_push_destination(remote_name)?;
            if remote_effective_url(&direct_remote, Direction::Push)? != Some(expected) {
                return Err(endpoint_changed());
            }
            if let Some(lease) = endpoint.local_lease {
                if let Some(path) = local_receive::destination(endpoint)? {
                    let pinned = guards.pinned_dst.as_ref().ok_or_else(endpoint_changed)?;
                    return self.send_local(&path, refspecs, pinned, lease);
                }
            }
            // The local transport can open the fetch URL for the write even
            // when it negotiated with pushurl. Give it only one address.
            if direct_remote.url().map_err(map_remote_error)? != expected {
                direct_remote = self.pinned_remote(expected)?;
            }
        }
        let remote_url = remote_effective_url(&direct_remote, Direction::Push)?;
        let trace =
            crate::transport_trace::TransportTrace::resolve(self.info().worktree.as_deref());
        if let Some(url) = remote_url.filter(|url| is_ssh_remote_url(url)) {
            let ssh = match provider
                .as_mut()
                .and_then(|provider| provider.ssh_transport.take())
            {
                Some(ssh) => ssh,
                None => {
                    let ssh = ssh_transport::SshTransport::resolve(url)?;
                    if resolve_configured_provider {
                        let callback = ssh.credential_callback()?;
                        provider = Some(GitCredentialProvider {
                            callback,
                            ssh_transport: None,
                        });
                    }
                    ssh
                }
            };
            if let Some(endpoint) = endpoint {
                endpoint.check_transport(&ssh.url)?;
            }
            let scoped = ssh.repository(&self._repository, remote_name, true)?;
            let mut remote = scoped
                .find_remote(remote_name)
                .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
            if endpoint.is_some()
                && remote_effective_url(&remote, Direction::Push)? != Some(&ssh.url)
            {
                return Err(endpoint_changed());
            }
            push_remote_with_provider(
                &mut remote,
                remote_name,
                refspecs,
                provider,
                guards,
                Some(ssh.trust),
                trace,
            )
        } else {
            if resolve_configured_provider && remote_url.is_some_and(is_https_remote_url) {
                let config = self
                    ._repository
                    .config()
                    .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
                provider = Some(git_config_credential_provider(config));
            }
            if let Some(endpoint) = endpoint {
                endpoint.check_transport(&endpoint.url)?;
            }
            push_remote_with_provider(
                &mut direct_remote,
                remote_name,
                refspecs,
                provider,
                guards,
                None,
                trace,
            )
        }
    }

    pub(super) fn ssh_remote_repository(
        &self,
        remote_name: &str,
        direction: Direction,
        provider: &mut Option<GitCredentialProvider>,
    ) -> Result<(Option<Repository>, Option<ssh_transport::SshTransport>), GitRepositoryError> {
        let remote = self
            ._repository
            .find_remote(remote_name)
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        let url = match direction {
            Direction::Fetch => remote.url().map(Some),
            Direction::Push => remote.pushurl().and_then(|url| match url {
                Some(url) => Ok(Some(url)),
                None => remote.url().map(Some),
            }),
        }
        .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        let Some(url) = url.filter(|url| is_ssh_remote_url(url)) else {
            return Ok((None, None));
        };
        let ssh = match provider
            .as_mut()
            .and_then(|provider| provider.ssh_transport.take())
        {
            Some(ssh) => ssh,
            None => ssh_transport::SshTransport::resolve(url)?,
        };
        let scoped =
            ssh.repository(&self._repository, remote_name, direction == Direction::Push)?;
        Ok((Some(scoped), Some(ssh)))
    }

    pub(super) fn configured_credential_provider_for_remote(
        &self,
        remote_name: &str,
        direction: Direction,
    ) -> Result<Option<GitCredentialProvider>, GitRepositoryError> {
        if remote_name.is_empty() {
            return Err(empty_remote_name_error());
        }

        let remote = self
            ._repository
            .find_remote(remote_name)
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        let remote_url = match direction {
            Direction::Fetch => remote.url().map(Some),
            Direction::Push => remote.pushurl().and_then(|push_url| match push_url {
                Some(url) => Ok(Some(url)),
                None => remote.url().map(Some),
            }),
        }
        .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        if let Some(url) = remote_url.filter(|url| is_ssh_remote_url(url)) {
            let ssh = ssh_transport::SshTransport::resolve(url)?;
            let callback = ssh.credential_callback()?;
            return Ok(Some(GitCredentialProvider {
                callback,
                ssh_transport: Some(ssh),
            }));
        }
        if !remote_url.map(is_https_remote_url).unwrap_or(false) {
            return Ok(None);
        }

        let config = self
            ._repository
            .config()
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        Ok(Some(git_config_credential_provider(config)))
    }

    pub fn prune_remote(&self, remote_name: &str) -> Result<(), GitRepositoryError> {
        let _sample = crate::perf::sample("git:connect");
        if remote_name.is_empty() {
            return Err(empty_remote_name_error());
        }

        let mut provider =
            self.configured_credential_provider_for_remote(remote_name, Direction::Fetch)?;
        let (scoped, ssh) =
            self.ssh_remote_repository(remote_name, Direction::Fetch, &mut provider)?;
        let repository = scoped.as_ref().unwrap_or(&self._repository);
        let mut remote = repository
            .find_remote(remote_name)
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        let trace =
            crate::transport_trace::TransportTrace::resolve(self.info().worktree.as_deref());
        let remote_url = remote.url().ok().map(str::to_owned);
        if let Some(trace) = &trace {
            trace.operation_start(
                "prune",
                remote_url.as_deref(),
                Some(remote_name),
                None,
                &[],
                None,
            );
        }
        let failure = Rc::new(RefCell::new(None));
        let callbacks = authentication_callbacks(
            provider.map(|provider| Rc::new(RefCell::new(provider))),
            Rc::clone(&failure),
            ssh.map(|ssh| ssh.trust),
            trace.clone(),
        );
        let result = (|| -> Result<(), GitRepositoryError> {
            let mut connection = match remote.connect_auth(Direction::Fetch, Some(callbacks), None)
            {
                Ok(connection) => {
                    if let Some(trace) = &trace {
                        trace.connect("fetch", "ok");
                    }
                    connection
                }
                Err(error) => {
                    if let Some(trace) = &trace {
                        trace.connect("fetch", "error");
                    }
                    return map_authentication_result(Err(error), failure, map_remote_error);
                }
            };
            map_authentication_result(connection.remote().prune(None), failure, map_remote_error)?;
            drop(connection);
            remote
                .disconnect()
                .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
            Ok(())
        })();
        if let Some(trace) = &trace {
            match &result {
                Ok(()) => trace.operation_end("prune", None),
                Err(error) => trace.operation_end("prune", Some(&error.to_string())),
            }
        }
        result
    }
}

pub(super) fn endpoint_changed() -> GitRepositoryError {
    GitRepositoryError::Remote(GitErrorDetails {
        code: "PushEndpointChanged".to_owned(),
        message: "push endpoint changed after resolution".to_owned(),
    })
}

fn remote_effective_url<'a>(
    remote: &'a git2::Remote<'_>,
    direction: Direction,
) -> Result<Option<&'a str>, GitRepositoryError> {
    match direction {
        Direction::Fetch => remote.url().map(Some),
        Direction::Push => remote.pushurl().and_then(|push_url| match push_url {
            Some(url) => Ok(Some(url)),
            None => remote.url().map(Some),
        }),
    }
    .map_err(|error| GitRepositoryError::Remote(error_details(error)))
}

// Align transport/checkout detail cadence with the 80 ms terminal spinner interval
// so large packs (e.g. 11.19M objects on odsp-web) do not flood the progress channel.
pub(super) const PROGRESS_DETAIL_INTERVAL: Duration = Duration::from_millis(100);

pub(super) fn format_byte_size(bytes: usize) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let value = bytes as f64;
    if value >= GIB {
        format!("{:.2} GB", value / GIB)
    } else if value >= MIB {
        format!("{:.1} MB", value / MIB)
    } else if value >= KIB {
        format!("{:.0} KB", value / KIB)
    } else {
        format!("{bytes} B")
    }
}

pub(super) fn format_progress_percent(completed: usize, total: usize) -> Option<u8> {
    if total == 0 {
        return None;
    }
    // Floor so progress never reports 100% until completed reaches total.
    let clamped = completed.min(total) as u128;
    Some(((clamped * 100) / (total as u128)) as u8)
}

pub(super) fn format_progress_count(
    label: &str,
    completed: usize,
    total: usize,
    detail: Option<String>,
) -> String {
    match (format_progress_percent(completed, total), detail) {
        (Some(percent), Some(extra)) => {
            format!("{label} {completed}/{total} ({percent}%, {extra})")
        }
        (Some(percent), None) => format!("{label} {completed}/{total} ({percent}%)"),
        (None, Some(extra)) => format!("{label} {completed}/{total} ({extra})"),
        (None, None) => format!("{label} {completed}/{total}"),
    }
}

pub(super) fn attach_transport_progress_callbacks(
    callbacks: &mut RemoteCallbacks<'static>,
    trace: Option<std::sync::Arc<crate::transport_trace::TransportTrace>>,
) {
    let sideband_trace = trace.clone();
    callbacks.sideband_progress(move |data| {
        let text = String::from_utf8_lossy(data);
        for segment in text.split(['\r', '\n']) {
            let trimmed = segment.trim();
            if !trimmed.is_empty() {
                crate::progress::detail(format!("remote: {trimmed}"));
                if let Some(trace) = &sideband_trace {
                    trace.sideband(data.len(), trimmed);
                }
            }
        }
        true
    });

    let transfer_trace = trace.clone();
    let mut last_emitted: Option<Instant> = None;
    let mut last_traced: Option<Instant> = None;
    let mut last_stage: u8 = 0;
    let mut last_traced_stage: u8 = 0;
    callbacks.transfer_progress(move |stats| {
        let total_objects = stats.total_objects();
        let received_objects = stats.received_objects();
        let indexed_objects = stats.indexed_objects();
        let total_deltas = stats.total_deltas();
        let indexed_deltas = stats.indexed_deltas();
        let stage: u8 = if total_deltas > 0 && received_objects == total_objects {
            2
        } else if total_deltas == 0
            && total_objects > 0
            && received_objects == total_objects
            && indexed_objects > 0
        {
            3
        } else {
            1
        };
        let done = (stage == 1 && total_objects > 0 && received_objects == total_objects)
            || (stage == 2 && total_deltas > 0 && indexed_deltas == total_deltas)
            || (stage == 3 && total_objects > 0 && indexed_objects == total_objects);
        let now = Instant::now();
        let should_emit = done
            || stage != last_stage
            || last_emitted
                .map(|previous| now.duration_since(previous) >= PROGRESS_DETAIL_INTERVAL)
                .unwrap_or(true);
        if should_emit {
            last_emitted = Some(now);
            last_stage = stage;
            let message = if stage == 2 {
                format_progress_count("Resolving deltas", indexed_deltas, total_deltas, None)
            } else if stage == 3 {
                format_progress_count("Indexing objects", indexed_objects, total_objects, None)
            } else {
                format_progress_count(
                    "Receiving objects",
                    received_objects,
                    total_objects,
                    Some(format_byte_size(stats.received_bytes())),
                )
            };
            crate::progress::detail(message);
        }
        if let Some(trace) = &transfer_trace {
            let should_trace = done
                || stage != last_traced_stage
                || last_traced
                    .map(|previous| {
                        now.duration_since(previous)
                            >= crate::transport_trace::TRACE_PROGRESS_INTERVAL
                    })
                    .unwrap_or(true);
            if should_trace {
                last_traced = Some(now);
                last_traced_stage = stage;
                trace.transfer_progress(&stats);
            }
        }
        true
    });

    if let Some(push_trace) = trace {
        let mut last_push_traced: Option<Instant> = None;
        callbacks.push_transfer_progress(move |current, total, bytes| {
            let now = Instant::now();
            let done = total > 0 && current == total;
            let should_trace = done
                || last_push_traced
                    .map(|previous| {
                        now.duration_since(previous)
                            >= crate::transport_trace::TRACE_PROGRESS_INTERVAL
                    })
                    .unwrap_or(true);
            if should_trace {
                last_push_traced = Some(now);
                push_trace.push_transfer_progress(current, total, bytes);
            }
        });
    }
}

pub(super) fn removable_directory_path(path: &Path) -> PathBuf {
    // On Windows with LongPathsEnabled=0, canonicalize produces a \\?\ verbatim path so
    // recursive removal succeeds even when checked-out files exceed MAX_PATH.
    #[cfg(windows)]
    {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

pub(super) fn create_clone_staging_dir(destination: &Path) -> Result<PathBuf, GitRepositoryError> {
    let absolute_destination = std::path::absolute(destination).map_err(|error| {
        GitRepositoryError::Remote(GitErrorDetails {
            code: "CloneStagingFailed".to_owned(),
            message: format!(
                "could not resolve clone destination '{}': {error}",
                destination.display()
            ),
        })
    })?;
    let parent = absolute_destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        std::fs::create_dir_all(parent).map_err(|error| {
            GitRepositoryError::Remote(GitErrorDetails {
                code: "CloneStagingFailed".to_owned(),
                message: format!(
                    "could not create parent directory '{}': {error}",
                    parent.display()
                ),
            })
        })?;
    }
    loop {
        let candidate = parent.join(format!(".sd-clone-staging-{}", uuid::Uuid::new_v4()));
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(GitRepositoryError::Remote(GitErrorDetails {
                    code: "CloneStagingFailed".to_owned(),
                    message: format!(
                        "could not create clone staging directory '{}': {error}",
                        candidate.display()
                    ),
                }));
            }
        }
    }
}

pub(super) fn cleanup_staging_dir(staging: &Path) {
    let target = removable_directory_path(staging);
    if target.exists() {
        let _ = std::fs::remove_dir_all(&target);
    }
}

pub(super) fn publish_staged_clone(
    staging: &Path,
    destination: &Path,
) -> Result<(), GitRepositoryError> {
    if !destination.exists() {
        return std::fs::rename(staging, destination).map_err(|error| {
            GitRepositoryError::Remote(GitErrorDetails {
                code: "ClonePublishFailed".to_owned(),
                message: format!(
                    "could not publish cloned repository to '{}': {error}",
                    destination.display()
                ),
            })
        });
    }

    if !destination.is_dir() {
        return Err(GitRepositoryError::Remote(GitErrorDetails {
            code: "InvalidCloneDestination".to_owned(),
            message: format!(
                "clone destination '{}' exists and is not a directory",
                destination.display()
            ),
        }));
    }

    let mut entries = std::fs::read_dir(destination).map_err(|error| {
        GitRepositoryError::Remote(GitErrorDetails {
            code: "CloneDestinationRead".to_owned(),
            message: format!(
                "could not inspect clone destination '{}': {error}",
                destination.display()
            ),
        })
    })?;
    if entries.next().is_some() {
        return Err(GitRepositoryError::Remote(GitErrorDetails {
            code: "NonEmptyCloneDestination".to_owned(),
            message: format!(
                "clone destination '{}' exists and is not an empty directory",
                destination.display()
            ),
        }));
    }
    drop(entries);

    // Removing the empty target first lets the OS reject a concurrent file creation atomically.
    match std::fs::remove_dir(destination) {
        Ok(()) => std::fs::rename(staging, destination).map_err(|error| {
            GitRepositoryError::Remote(GitErrorDetails {
                code: "ClonePublishFailed".to_owned(),
                message: format!(
                    "could not publish cloned repository to '{}': {error}",
                    destination.display()
                ),
            })
        }),
        Err(remove_error) => {
            let mut recheck = std::fs::read_dir(destination).map_err(|error| {
                GitRepositoryError::Remote(GitErrorDetails {
                    code: "CloneDestinationRead".to_owned(),
                    message: format!(
                        "could not inspect clone destination '{}': {error}",
                        destination.display()
                    ),
                })
            })?;
            if recheck.next().is_some() {
                return Err(GitRepositoryError::Remote(GitErrorDetails {
                    code: "NonEmptyCloneDestination".to_owned(),
                    message: format!(
                        "clone destination '{}' exists and is not an empty directory",
                        destination.display()
                    ),
                }));
            }
            drop(recheck);

            // Fallback for empty directories that cannot be removed directly (e.g. CWD or mount point):
            // move only staged entries and roll back strictly those moved entries on failure.
            let staged_entries = std::fs::read_dir(staging).map_err(|error| {
                GitRepositoryError::Remote(GitErrorDetails {
                    code: "ClonePublishFailed".to_owned(),
                    message: format!(
                        "could not read clone staging directory '{}': {error} (after {remove_error})",
                        staging.display()
                    ),
                })
            })?;
            let mut moved = Vec::new();
            for entry in staged_entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => {
                        rollback_moved_entries(&moved);
                        return Err(GitRepositoryError::Remote(GitErrorDetails {
                            code: "ClonePublishFailed".to_owned(),
                            message: format!(
                                "could not read clone staging entry in '{}': {error}",
                                staging.display()
                            ),
                        }));
                    }
                };
                let target = destination.join(entry.file_name());
                if target.exists() {
                    rollback_moved_entries(&moved);
                    return Err(GitRepositoryError::Remote(GitErrorDetails {
                        code: "NonEmptyCloneDestination".to_owned(),
                        message: format!(
                            "clone destination '{}' exists and is not an empty directory",
                            destination.display()
                        ),
                    }));
                }
                if let Err(error) = std::fs::rename(entry.path(), &target) {
                    rollback_moved_entries(&moved);
                    return Err(GitRepositoryError::Remote(GitErrorDetails {
                        code: "ClonePublishFailed".to_owned(),
                        message: format!(
                            "could not publish clone entry '{}' into '{}': {error}",
                            entry.file_name().to_string_lossy(),
                            destination.display()
                        ),
                    }));
                }
                moved.push(target);
            }
            cleanup_staging_dir(staging);
            Ok(())
        }
    }
}

pub(super) fn rollback_moved_entries(moved: &[PathBuf]) {
    for path in moved {
        let target = removable_directory_path(path);
        if target.is_dir() {
            let _ = std::fs::remove_dir_all(&target);
        } else if target.exists() {
            let _ = std::fs::remove_file(&target);
        }
    }
}

#[cfg(windows)]
pub(super) fn configure_windows_longpaths_for_new_repository(
    repository: &Repository,
) -> Result<(), GitRepositoryError> {
    // libgit2 already prefixes Win32 paths with \\?\, but rejects paths over MAX_PATH unless
    // core.longpaths is true. Persist it in the new repo config unless the user opted out.
    let config = repository
        .config()
        .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
    match config.get_bool("core.longpaths") {
        Ok(false) => return Ok(()),
        Ok(true) => {}
        Err(error) if error.code() == ErrorCode::NotFound => {}
        Err(error) => return Err(GitRepositoryError::Config(error_details(error))),
    }
    let mut local = config
        .open_level(git2::ConfigLevel::Local)
        .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
    local
        .set_bool("core.longpaths", true)
        .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
    Ok(())
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum DefaultCloneFetchPlan {
    Empty,
    Refspec(String),
    DetachedHeadAnonymous,
}

pub(super) fn select_default_clone_refspec(
    default_branch: Option<&str>,
    heads: &[(&str, Oid)],
) -> DefaultCloneFetchPlan {
    if heads.is_empty() {
        return DefaultCloneFetchPlan::Empty;
    }
    if let Some(short_branch) = default_branch.and_then(|full| full.strip_prefix("refs/heads/")) {
        return DefaultCloneFetchPlan::Refspec(format!(
            "+refs/heads/{short_branch}:refs/remotes/origin/{short_branch}"
        ));
    }
    let Some((_, head_oid)) = heads.iter().find(|(name, _)| *name == "HEAD") else {
        return DefaultCloneFetchPlan::Empty;
    };
    let has_head_dwim_collision = heads
        .iter()
        .any(|(name, _)| matches!(*name, "refs/HEAD" | "refs/tags/HEAD" | "refs/heads/HEAD"));
    if !has_head_dwim_collision {
        return DefaultCloneFetchPlan::Refspec("HEAD".to_owned());
    }
    if let Some((matching_ref, _)) = heads.iter().find(|(name, oid)| {
        name.starts_with("refs/") && !name.ends_with("^{}") && *oid == *head_oid
    }) {
        return DefaultCloneFetchPlan::Refspec((*matching_ref).to_owned());
    }
    if let Some(unpeeled_ref) = heads.iter().find_map(|(name, oid)| {
        if *oid != *head_oid {
            return None;
        }
        let unpeeled = name.strip_suffix("^{}")?;
        (unpeeled.starts_with("refs/") && heads.iter().any(|(candidate, _)| *candidate == unpeeled))
            .then_some(unpeeled)
    }) {
        return DefaultCloneFetchPlan::Refspec(unpeeled_ref.to_owned());
    }
    DefaultCloneFetchPlan::DetachedHeadAnonymous
}

pub(super) fn clone_single_branch_into(
    url: &str,
    destination: &Path,
    provider: Option<GitCredentialProvider>,
    branch: Option<&str>,
    depth: Option<i32>,
    trace: Option<std::sync::Arc<crate::transport_trace::TransportTrace>>,
) -> Result<(), GitRepositoryError> {
    let _sample = crate::perf::sample("git:clone");
    let repository = Repository::init(destination)
        .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
    #[cfg(windows)]
    configure_windows_longpaths_for_new_repository(&repository)?;
    crate::pack_indexer::install_parallel_pack_indexer(&repository)
        .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
    let mut remote = repository
        .remote("origin", url)
        .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;

    // WHY: Fetch only one branch with autotags off so large remotes do not stall upload-pack.
    let explicit_refspec =
        branch.map(|name| format!("+refs/heads/{name}:refs/remotes/origin/{name}"));
    let trace_refspecs: [&str; 1] = match &explicit_refspec {
        Some(spec) => [spec.as_str()],
        None => ["HEAD"],
    };
    if let Some(trace) = &trace {
        trace.operation_start(
            "clone",
            Some(url),
            Some("origin"),
            branch,
            &trace_refspecs,
            Some("none"),
        );
    }
    let reflog_message = format!("clone: from {url}");
    let failure = Rc::new(RefCell::new(None));
    let provider = provider.map(|provider| Rc::new(RefCell::new(provider)));
    let build_options = |custom_header: Option<&str>| {
        let mut options = FetchOptions::new();
        options
            .download_tags(git2::AutotagOption::None)
            .remote_callbacks(authentication_callbacks(
                provider.clone(),
                Rc::clone(&failure),
                None,
                trace.clone(),
            ));
        if let Some(depth) = depth {
            options.depth(depth);
        }
        if let Some(header) = custom_header {
            options
                .custom_headers(&[header])
                .follow_redirects(git2::RemoteRedirect::None);
        }
        options
    };

    let mut anonymous_detached_heads: Option<Vec<(String, Oid)>> = None;
    run_remote_operation_with_winhttp_retry(
        &mut remote,
        Some(url),
        provider.as_ref(),
        Rc::clone(&failure),
        trace.as_ref(),
        |remote, custom_header| {
            anonymous_detached_heads = None;
            if let Some(spec) = &explicit_refspec {
                let mut options = build_options(custom_header);
                return remote.fetch(&[spec.as_str()], Some(&mut options), Some(&reflog_message));
            }
            // WHY: Connect first to read default_branch() and fetch a qualified refs/heads/* refspec over the same connection instead of letting libgit2 DWIM-expand bare HEAD.
            let connect_callbacks = authentication_callbacks(
                provider.clone(),
                Rc::clone(&failure),
                None,
                trace.clone(),
            );
            let (follow_redirects, headers) = match custom_header {
                Some(header) => (git2::RemoteRedirect::None, vec![header]),
                None => (git2::RemoteRedirect::Initial, Vec::new()),
            };
            let mut connection = remote.connect_auth_ext(
                git2::Direction::Fetch,
                Some(connect_callbacks),
                None,
                follow_redirects,
                &headers,
            )?;
            let advertised_heads: Vec<(String, Oid)> = connection
                .list()?
                .iter()
                .map(|head| (head.name().to_owned(), head.oid()))
                .collect();
            let head_pairs: Vec<(&str, Oid)> = advertised_heads
                .iter()
                .map(|(name, oid)| (name.as_str(), *oid))
                .collect();
            let advertised_default = connection
                .default_branch()
                .ok()
                .and_then(|name| name.as_str().ok().map(str::to_owned));
            let fetch_spec =
                match select_default_clone_refspec(advertised_default.as_deref(), &head_pairs) {
                    DefaultCloneFetchPlan::Empty => return Ok(()),
                    DefaultCloneFetchPlan::Refspec(refspec) => refspec,
                    DefaultCloneFetchPlan::DetachedHeadAnonymous => {
                        drop(connection);
                        let mut anonymous = repository.remote_anonymous(url)?;
                        let mut options = build_options(custom_header);
                        anonymous.fetch(
                            &[] as &[&str],
                            Some(&mut options),
                            Some(&reflog_message),
                        )?;
                        anonymous_detached_heads = Some(
                            anonymous
                                .list()?
                                .iter()
                                .map(|head| (head.name().to_owned(), head.oid()))
                                .collect(),
                        );
                        return Ok(());
                    }
                };
            let mut options = build_options(custom_header);
            connection.remote().fetch(
                &[fetch_spec.as_str()],
                Some(&mut options),
                Some(&reflog_message),
            )
        },
        map_fetch_error,
    )?;

    let (heads, default_branch): (Vec<(String, Oid)>, Option<String>) =
        if let Some(anon_heads) = anonymous_detached_heads {
            (anon_heads, None)
        } else {
            let remote_heads = remote
                .list()
                .map_err(|error| GitRepositoryError::Remote(error_details(error)))?
                .iter()
                .map(|head| (head.name().to_owned(), head.oid()))
                .collect();
            let remote_default = remote
                .default_branch()
                .ok()
                .and_then(|name| name.as_str().ok().map(str::to_owned));
            (remote_heads, remote_default)
        };
    if let Some(trace) = &trace {
        let head_refs = heads
            .iter()
            .filter(|(name, _)| name.starts_with("refs/heads/"))
            .count();
        let tag_refs = heads
            .iter()
            .filter(|(name, _)| name.starts_with("refs/tags/"))
            .count();
        trace.refs_advertised(heads.len(), head_refs, tag_refs, default_branch.as_deref());
    }
    if heads.is_empty() {
        if let Some(requested) = branch {
            repository
                .set_head(&format!("refs/heads/{requested}"))
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        }
        return Ok(());
    }

    if let Some(requested) = branch {
        let tracking_ref = format!("refs/remotes/origin/{requested}");
        let target_oid = repository
            .find_reference(&tracking_ref)
            .map_err(|_| {
                GitRepositoryError::Remote(GitErrorDetails {
                    code: "RemoteBranchNotFound".to_owned(),
                    message: format!("remote branch '{requested}' not found"),
                })
            })?
            .target()
            .ok_or_else(|| {
                GitRepositoryError::Reference(GitErrorDetails {
                    code: "UnresolvedRemoteBranch".to_owned(),
                    message: format!("remote branch '{requested}' has no target commit"),
                })
            })?;
        configure_cloned_branch(&repository, requested, target_oid, &reflog_message)?;
    } else {
        let head_oid = heads
            .iter()
            .find(|(name, _)| name == "HEAD")
            .map(|(_, oid)| *oid);
        if let Some(short_branch) = default_branch
            .as_deref()
            .and_then(|full| full.strip_prefix("refs/heads/"))
        {
            let tracking_ref = format!("refs/remotes/origin/{short_branch}");
            let target_oid = repository
                .find_reference(&tracking_ref)
                .map_err(|_| {
                    GitRepositoryError::Remote(GitErrorDetails {
                        code: "MissingRemoteHead".to_owned(),
                        message: format!("remote default branch '{short_branch}' has no target"),
                    })
                })?
                .target()
                .ok_or_else(|| {
                    GitRepositoryError::Reference(GitErrorDetails {
                        code: "MissingRemoteHead".to_owned(),
                        message: format!("remote default branch '{short_branch}' has no target"),
                    })
                })?;
            repository
                .reference_symbolic(
                    "refs/remotes/origin/HEAD",
                    &tracking_ref,
                    true,
                    &reflog_message,
                )
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            configure_cloned_branch(&repository, short_branch, target_oid, &reflog_message)?;
        } else if let Some(target_oid) = head_oid {
            repository
                .set_head_detached(target_oid)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        } else {
            return Ok(());
        }
    }

    crate::parallel_checkout::checkout_fresh_clone_head(&repository, trace).map_err(|error| {
        match error {
            crate::parallel_checkout::ParallelCheckoutError::Checkout(details) => {
                GitRepositoryError::Checkout(GitErrorDetails {
                    code: details.code,
                    message: details.message,
                })
            }
            crate::parallel_checkout::ParallelCheckoutError::Config(details) => {
                GitRepositoryError::Config(GitErrorDetails {
                    code: details.code,
                    message: details.message,
                })
            }
            crate::parallel_checkout::ParallelCheckoutError::Attributes(details) => {
                GitRepositoryError::Attributes(GitErrorDetails {
                    code: details.code,
                    message: details.message,
                })
            }
        }
    })?;
    Ok(())
}

pub(super) fn configure_cloned_branch(
    repository: &Repository,
    branch: &str,
    target_oid: Oid,
    reflog_message: &str,
) -> Result<(), GitRepositoryError> {
    let local_ref = format!("refs/heads/{branch}");
    repository
        .reference(&local_ref, target_oid, true, reflog_message)
        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
    let mut config = repository
        .config()
        .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
    config
        .set_str(&format!("branch.{branch}.remote"), "origin")
        .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
    config
        .set_str(&format!("branch.{branch}.merge"), &local_ref)
        .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
    repository
        .set_head(&local_ref)
        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
    Ok(())
}

pub(super) fn authentication_callbacks(
    provider: Option<Rc<RefCell<GitCredentialProvider>>>,
    failure: Rc<RefCell<Option<GitErrorDetails>>>,
    trust: Option<ssh_transport::SshTrust>,
    trace: Option<std::sync::Arc<crate::transport_trace::TransportTrace>>,
) -> RemoteCallbacks<'static> {
    let mut callbacks = RemoteCallbacks::new();
    attach_transport_progress_callbacks(&mut callbacks, trace.clone());
    if let Some(provider) = provider {
        let failure = Rc::clone(&failure);
        let cred_trace = trace.clone();
        callbacks.credentials(move |url, username, allowed_types| {
            let credential = provider
                .borrow_mut()
                .provide_details(url, username, allowed_types)
                .and_then(|credential| credential.to_libgit_credential_details());
            match credential {
                Ok(credential) => {
                    if let Some(trace) = &cred_trace {
                        trace.credentials_callback(
                            url,
                            username.is_some(),
                            allowed_types.bits(),
                            "provided",
                            None,
                        );
                    }
                    Ok(credential)
                }
                Err(details) => {
                    if let Some(trace) = &cred_trace {
                        trace.credentials_callback(
                            url,
                            username.is_some(),
                            allowed_types.bits(),
                            "error",
                            Some(&details.code),
                        );
                    }
                    *failure.borrow_mut() = Some(details);
                    Err(git2::Error::from_str("remote authentication failed"))
                }
            }
        });
    }
    let mut certificate_handler_registered = false;
    if let Some(trust) = trust {
        let cert_trace = trace.clone();
        callbacks.certificate_check(move |certificate, host| {
            match trust.check(certificate, host) {
                Ok(status) => {
                    if let Some(trace) = &cert_trace {
                        trace.certificate_check(host, "ok");
                    }
                    Ok(status)
                }
                Err(details) => {
                    if let Some(trace) = &cert_trace {
                        trace.certificate_check(host, "error");
                    }
                    *failure.borrow_mut() = Some(details);
                    Err(git2::Error::from_str("SSH host verification failed"))
                }
            }
        });
        certificate_handler_registered = true;
    }
    #[cfg(test)]
    if !certificate_handler_registered && test_https_certificate_pin_is_active() {
        let pin_trace = trace.clone();
        callbacks.certificate_check(move |certificate, host| {
            let matches_pin = TEST_HTTPS_CERTIFICATE_PIN.with(|pin| {
                pin.borrow().as_ref().is_some_and(|pin| {
                    pin.host == host
                        && certificate.as_x509().is_some_and(|certificate| {
                            certificate.data() == pin.certificate_der.as_slice()
                        })
                })
            });
            if matches_pin {
                if let Some(trace) = &pin_trace {
                    trace.certificate_check(host, "ok");
                }
                Ok(git2::CertificateCheckStatus::CertificateOk)
            } else {
                if let Some(trace) = &pin_trace {
                    trace.certificate_check(host, "error");
                }
                Err(git2::Error::from_str("test HTTPS certificate pin mismatch"))
            }
        });
        certificate_handler_registered = true;
    }
    if !certificate_handler_registered {
        if let Some(cert_trace) = trace {
            // Return CertificatePassthrough so libgit2 preserves native OS/TLS
            // certificate verification while still recording the handshake host.
            callbacks.certificate_check(move |_, host| {
                cert_trace.certificate_check(host, "passthrough");
                Ok(git2::CertificateCheckStatus::CertificatePassthrough)
            });
        }
    }
    callbacks
}

pub(super) fn is_https_remote_url(url: &str) -> bool {
    match url.split_once("://") {
        Some((scheme, _)) => scheme.eq_ignore_ascii_case("https"),
        None => false,
    }
}

pub(super) fn is_ssh_remote_url(url: &str) -> bool {
    if let Some((scheme, _)) = url.split_once("://") {
        return matches!(
            scheme.to_ascii_lowercase().as_str(),
            "ssh" | "git+ssh" | "ssh+git"
        );
    }
    match url.split_once(':') {
        Some((host, _)) => {
            !host.is_empty()
                && !host.contains('/')
                && !(cfg!(windows) && host.len() == 1 && host.as_bytes()[0].is_ascii_alphabetic())
        }
        None => false,
    }
}

pub(super) fn git_config_credential_provider(config: git2::Config) -> GitCredentialProvider {
    GitCredentialProvider::new(move |url, username, allowed_types| {
        if !is_https_remote_url(url) {
            return Err(GitAuthenticationError::Provider);
        }

        if allowed_types.contains(git2::CredentialType::USER_PASS_PLAINTEXT) {
            let mut helper = git2::CredentialHelper::new(url);
            helper.config(&config).username(username);
            if let Some((username, password)) = helper.execute() {
                return Ok(GitCredential::UsernamePassword { username, password });
            }
        }

        if allowed_types.contains(git2::CredentialType::DEFAULT) {
            return Ok(GitCredential::Default);
        }

        if allowed_types.contains(git2::CredentialType::USERNAME) {
            if let Some(username) = username {
                return Ok(GitCredential::Username {
                    username: username.to_owned(),
                });
            }
        }

        Err(GitAuthenticationError::Provider)
    })
}

pub(super) fn map_authentication_result(
    result: Result<(), git2::Error>,
    failure: Rc<RefCell<Option<GitErrorDetails>>>,
    map_remote: fn(git2::Error) -> GitRepositoryError,
) -> Result<(), GitRepositoryError> {
    match result {
        Ok(()) => Ok(()),
        Err(error) => match failure.borrow_mut().take() {
            Some(details) => Err(GitRepositoryError::Authentication(details)),
            None => Err(map_remote(error)),
        },
    }
}

pub(super) fn map_remote_error(error: git2::Error) -> GitRepositoryError {
    GitRepositoryError::Remote(error_details(error))
}

pub(super) fn map_fetch_error(error: git2::Error) -> GitRepositoryError {
    // Classify libgit2 missing-remote-ref errors once at the transport boundary so callers
    // branch on typed `RemoteBranchNotFound` instead of English error strings.
    let lower = error.message().to_ascii_lowercase();
    let missing_remote_ref = error.code() == ErrorCode::NotFound
        || lower.contains("could not find remote ref")
        || (lower.contains("remote branch") && lower.contains("not found"));
    if missing_remote_ref {
        GitRepositoryError::Remote(GitErrorDetails {
            code: "RemoteBranchNotFound".to_owned(),
            message: error.message().to_owned(),
        })
    } else {
        GitRepositoryError::Remote(error_details(error))
    }
}

pub(super) struct WinHttpCompatibilityHeader {
    pub(super) header: String,
    pub(super) username: String,
}

pub(super) fn is_winhttp_auth_scheme_error(error: &git2::Error) -> bool {
    error.class() == git2::ErrorClass::Os
        && error
            .message()
            .starts_with("failed to parse supported auth schemes:")
}

pub(super) fn format_winhttp_rejection_message(username: &str, remote_url: Option<&str>) -> String {
    let sanitized_user = username.trim();
    let sanitized_url = remote_url.and_then(|raw| {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        match url::Url::parse(trimmed) {
            Ok(mut parsed) if !parsed.username().is_empty() || parsed.password().is_some() => {
                let _ = parsed.set_username("");
                let _ = parsed.set_password(None);
                Some(parsed.to_string())
            }
            _ => Some(trimmed.to_owned()),
        }
    });
    match (sanitized_user.is_empty(), sanitized_url.as_deref()) {
        (false, Some(url)) => format!(
            "remote rejected HTTPS Basic credentials for user '{sanitized_user}' at '{url}'; check the configured Git credential helper"
        ),
        (false, None) => format!(
            "remote rejected HTTPS Basic credentials for user '{sanitized_user}'; check the configured Git credential helper"
        ),
        (true, Some(url)) => format!(
            "remote rejected HTTPS Basic credentials at '{url}'; check the configured Git credential helper"
        ),
        (true, None) => {
            "HTTPS authentication compatibility request was not accepted".to_owned()
        }
    }
}

pub(super) fn map_winhttp_compatibility_result(
    result: Result<(), git2::Error>,
    failure: Rc<RefCell<Option<GitErrorDetails>>>,
    username: &str,
    remote_url: Option<&str>,
    map_remote: fn(git2::Error) -> GitRepositoryError,
) -> Result<(), GitRepositoryError> {
    match result {
        Ok(()) => Ok(()),
        Err(error) if failure.borrow().is_none() && is_winhttp_auth_scheme_error(&error) => {
            Err(GitRepositoryError::Authentication(GitErrorDetails {
                code: "WinHttpAuthentication".to_owned(),
                message: format_winhttp_rejection_message(username, remote_url),
            }))
        }
        other => map_authentication_result(other, failure, map_remote),
    }
}

pub(super) fn winhttp_compatibility_header(
    result: &Result<(), git2::Error>,
    remote_url: Option<&str>,
    provider: &Rc<RefCell<GitCredentialProvider>>,
    failure: &Rc<RefCell<Option<GitErrorDetails>>>,
) -> Result<Option<WinHttpCompatibilityHeader>, GitRepositoryError> {
    let Err(error) = result else {
        return Ok(None);
    };
    if !is_winhttp_auth_scheme_error(error) || failure.borrow().is_some() {
        return Ok(None);
    }
    let Some(remote_url) = remote_url.filter(|url| is_https_remote_url(url)) else {
        return Ok(None);
    };
    let authentication_error = |message: &str| {
        GitRepositoryError::Authentication(GitErrorDetails {
            code: "WinHttpAuthentication".to_owned(),
            message: message.to_owned(),
        })
    };
    let url = url::Url::parse(remote_url)
        .map_err(|_| authentication_error("HTTPS authentication requires a valid remote URL"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(authentication_error(
            "HTTPS authentication compatibility requires credentials from a credential provider, not the remote URL",
        ));
    }
    let credential = provider
        .borrow_mut()
        .provide_details(remote_url, None, CredentialType::USER_PASS_PLAINTEXT)
        .map_err(GitRepositoryError::Authentication)?;
    let GitCredential::UsernamePassword { username, password } = credential else {
        return Err(authentication_error(
            "HTTPS authentication compatibility requires username/password credentials",
        ));
    };
    if username.contains(':') {
        return Err(authentication_error(
            "Basic authentication requires a username without a colon",
        ));
    }
    // WHY: WinHTTP rejects some enterprise Basic challenges before calling the provider.
    // INVARIANT: This header must remain operation-scoped and must never follow a redirect.
    let encoded = crate::sidecar::encode_base64(format!("{username}:{password}").as_bytes());
    Ok(Some(WinHttpCompatibilityHeader {
        header: format!("Authorization: Basic {encoded}"),
        username,
    }))
}

pub(super) fn run_remote_operation_with_winhttp_retry<F>(
    remote: &mut git2::Remote<'_>,
    remote_url: Option<&str>,
    provider: Option<&Rc<RefCell<GitCredentialProvider>>>,
    failure: Rc<RefCell<Option<GitErrorDetails>>>,
    trace: Option<&std::sync::Arc<crate::transport_trace::TransportTrace>>,
    mut attempt: F,
    map_remote: fn(git2::Error) -> GitRepositoryError,
) -> Result<(), GitRepositoryError>
where
    F: FnMut(&mut git2::Remote<'_>, Option<&str>) -> Result<(), git2::Error>,
{
    let result = attempt(remote, None);
    if cfg!(windows) {
        if let Some(provider) = provider {
            if let Some(compatibility) =
                winhttp_compatibility_header(&result, remote_url, provider, &failure)?
            {
                if let Some(trace) = trace {
                    trace.winhttp_retry(remote_url);
                }
                remote
                    .disconnect()
                    .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
                return map_winhttp_compatibility_result(
                    attempt(remote, Some(compatibility.header.as_str())),
                    failure,
                    &compatibility.username,
                    remote_url,
                    map_remote,
                );
            }
        }
    }
    map_authentication_result(result, failure, map_remote)
}

fn fetch_remote_with_provider(
    remote: &mut git2::Remote<'_>,
    remote_name: &str,
    refspecs: &[&str],
    provider: Option<GitCredentialProvider>,
    trust: Option<ssh_transport::SshTrust>,
    trace: Option<std::sync::Arc<crate::transport_trace::TransportTrace>>,
    inspection: Option<&PublicationEndpoint>,
) -> Result<FetchedRefs, GitRepositoryError> {
    let _sample = crate::perf::sample("git:fetch");
    let remote_url = remote.url().ok().map(str::to_owned);
    if let Some(trace) = &trace {
        trace.operation_start(
            "fetch",
            remote_url.as_deref(),
            Some(remote_name),
            None,
            refspecs,
            None,
        );
    }
    let failure = Rc::new(RefCell::new(None));
    let provider = provider.map(|provider| Rc::new(RefCell::new(provider)));
    let mut callbacks =
        authentication_callbacks(provider.clone(), Rc::clone(&failure), trust, trace.clone());
    strict_http::configure(inspection, &mut callbacks);
    let mut options = FetchOptions::new();
    options.remote_callbacks(callbacks);
    // libgit2's None blocks off-host redirects, not changes on the same host.
    if inspection.is_some_and(|endpoint| endpoint.guarded) {
        options.follow_redirects(git2::RemoteRedirect::None);
    }
    let effective_url = remote
        .url()
        .map(str::to_owned)
        .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
    let final_result = run_remote_operation_with_winhttp_retry(
        remote,
        Some(effective_url.as_str()),
        provider.as_ref(),
        failure,
        trace.as_ref(),
        |remote, custom_header| {
            if let Some(header) = custom_header {
                options
                    .custom_headers(&[header])
                    .follow_redirects(git2::RemoteRedirect::None);
            }
            if inspection.is_some() {
                options.download_tags(git2::AutotagOption::None);
                remote.download(refspecs, Some(&mut options))
            } else {
                remote.fetch(refspecs, Some(&mut options), None)
            }
        },
        map_fetch_error,
    );
    if let Some(trace) = &trace {
        if final_result.is_ok() {
            if let Ok(heads) = remote.list() {
                let head_refs = heads
                    .iter()
                    .filter(|head| head.name().starts_with("refs/heads/"))
                    .count();
                let tag_refs = heads
                    .iter()
                    .filter(|head| head.name().starts_with("refs/tags/"))
                    .count();
                let default_branch = remote
                    .default_branch()
                    .ok()
                    .and_then(|name| name.as_str().ok().map(str::to_owned));
                trace.refs_advertised(heads.len(), head_refs, tag_refs, default_branch.as_deref());
            }
        }
        match &final_result {
            Ok(()) => trace.operation_end("fetch", None),
            Err(error) => trace.operation_end("fetch", Some(&error.to_string())),
        }
    }
    if inspection.is_none() {
        return final_result.map(|()| FetchedRefs::default());
    }
    if refspecs == [ALL_HEADS] {
        // download() obtains the objects and advertisement without updating refs.
        final_result?;
        let heads = remote
            .list()
            .map_err(map_remote_error)?
            .iter()
            .filter_map(|head| {
                head.name()
                    .strip_prefix("refs/heads/")
                    .map(|branch| (branch.to_owned(), head.oid()))
            })
            .collect();
        return Ok(FetchedRefs { tip: None, heads });
    }
    // Only a successful advertisement proves absence. A missing repository
    // can also return NotFound and must not authorize branch creation.
    if let Err(error) = &final_result {
        if !error.is_missing_remote_branch() {
            return final_result.map(|()| FetchedRefs::default());
        }
    }
    let heads = remote.list().map_err(map_remote_error)?;
    let advertised = heads
        .iter()
        .find(|head| Some(&head.name()) == refspecs.first());
    if let Some(head) = advertised {
        final_result?;
        return Ok(FetchedRefs {
            tip: Some(head.oid()),
            ..Default::default()
        });
    }
    Ok(FetchedRefs::default())
}

#[derive(Default)]
pub(super) struct PushGuards<'a> {
    lease: Option<(String, Oid)>,
    pinned_dst: Option<(String, Oid)>,
    endpoint: Option<&'a PublicationEndpoint>,
}

pub(super) fn push_remote_with_provider(
    remote: &mut git2::Remote<'_>,
    remote_name: &str,
    refspecs: &[&str],
    provider: Option<GitCredentialProvider>,
    guards: PushGuards<'_>,
    trust: Option<ssh_transport::SshTrust>,
    trace: Option<std::sync::Arc<crate::transport_trace::TransportTrace>>,
) -> Result<(), GitRepositoryError> {
    let _sample = crate::perf::sample("git:push");
    let PushGuards {
        lease,
        pinned_dst,
        endpoint,
    } = guards;
    let remote_url = remote
        .pushurl()
        .ok()
        .flatten()
        .or_else(|| remote.url().ok())
        .map(str::to_owned);
    if let Some(trace) = &trace {
        trace.operation_start(
            "push",
            remote_url.as_deref(),
            Some(remote_name),
            None,
            refspecs,
            None,
        );
    }
    let failure = Rc::new(RefCell::new(None));
    let provider = provider.map(|provider| Rc::new(RefCell::new(provider)));
    let mut callbacks =
        authentication_callbacks(provider.clone(), Rc::clone(&failure), trust, trace.clone());
    strict_http::configure(endpoint, &mut callbacks);
    let ref_trace = trace.clone();
    callbacks.push_update_reference(move |reference, status| {
        if let Some(trace) = &ref_trace {
            trace.push_update_reference(reference, status);
        }
        match status {
            Some(status) => Err(git2::Error::from_str(&format!(
                "push to '{reference}' rejected: {status}"
            ))),
            None => Ok(()),
        }
    });
    if lease.is_some() || pinned_dst.is_some() {
        callbacks.push_negotiation(move |updates| {
            let mut saw_pinned_target = false;
            for update in updates {
                let dst_ref = update.dst_refname()?;
                if let Some((ref target_ref, expected)) = lease {
                    if dst_ref == target_ref {
                        let actual_tip = update.src();
                        if actual_tip != expected {
                            return Err(git2::Error::from_str(&format!(
                                "{target_ref} moved since it was fetched; the lease refused the force"
                            )));
                        }
                    }
                }
                if let Some((ref target_ref, expected_dst)) = pinned_dst {
                    if dst_ref == target_ref {
                        saw_pinned_target = true;
                        if update.dst() != expected_dst {
                            return Err(git2::Error::from_str(&format!(
                                "local source ref moved before push; expected {expected_dst}, found {}; rerun sd push",
                                update.dst()
                            )));
                        }
                    }
                }
            }
            if let Some((ref target_ref, expected_dst)) = pinned_dst {
                if !saw_pinned_target {
                    return Err(git2::Error::from_str(&format!(
                        "local source ref moved before push; expected update to {target_ref} at {expected_dst}; rerun sd push"
                    )));
                }
            }
            Ok(())
        });
    }
    let mut options = PushOptions::new();
    // WHY: libgit2 defaults pb_parallelism to 1 (single-threaded); 0 auto-detects CPU threads to match git push pack.threads.
    options.packbuilder_parallelism(0);
    options.remote_callbacks(callbacks);
    if endpoint.is_some_and(|endpoint| endpoint.guarded) {
        options.follow_redirects(git2::RemoteRedirect::None);
    }
    let effective_url = remote
        .pushurl()
        .and_then(|push_url| match push_url {
            Some(url) => Ok(url.to_owned()),
            None => remote.url().map(str::to_owned),
        })
        .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
    let final_result = run_remote_operation_with_winhttp_retry(
        remote,
        Some(effective_url.as_str()),
        provider.as_ref(),
        failure,
        trace.as_ref(),
        |remote, custom_header| {
            if let Some(header) = custom_header {
                options
                    .custom_headers(&[header])
                    .follow_redirects(git2::RemoteRedirect::None);
            }
            remote.push(refspecs, Some(&mut options))
        },
        map_remote_error,
    );
    if let Some(trace) = &trace {
        match &final_result {
            Ok(()) => trace.operation_end("push", None),
            Err(error) => trace.operation_end("push", Some(&error.to_string())),
        }
    }
    final_result
}

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use git2::{Config, ConfigLevel, CredentialType, Repository};
use gix_config::AsBStr;
use sha1::{Digest, Sha1};

use super::{
    GitAuthenticationError, GitCredential, GitCredentialProvider, GitErrorDetails,
    GitRepositoryError,
};

pub(super) struct SshTransport {
    pub url: String,
    username: String,
    identities: Vec<PathBuf>,
    agent: bool,
    pub trust: SshTrust,
}

#[derive(Clone)]
pub(super) struct SshTrust {
    host: String,
    pins: Vec<HostPin>,
}

#[derive(Clone)]
struct HostPin {
    algorithm: String,
    key: Vec<u8>,
    revoked: bool,
}

fn config_error(code: &str, message: impl Into<String>) -> GitRepositoryError {
    GitRepositoryError::Config(GitErrorDetails {
        code: code.to_owned(),
        message: message.into(),
    })
}

fn unsupported(message: impl Into<String>) -> GitRepositoryError {
    config_error("UnsupportedSshConfiguration", message)
}

fn select_git_config_sources(
    config: &mut Config,
    empty: &Path,
    global: Option<&Path>,
    system: Option<&Path>,
    no_system: bool,
) -> Result<(), git2::Error> {
    // libgit2 does not apply Git's environment-based config source overrides.
    if let Some(global) = global {
        config.add_file(empty, ConfigLevel::XDG, true)?;
        config.add_file(global, ConfigLevel::Global, true)?;
    }
    if let Some(system) = if no_system { Some(empty) } else { system } {
        config.add_file(empty, ConfigLevel::ProgramData, true)?;
        config.add_file(system, ConfigLevel::System, true)?;
    }
    Ok(())
}

fn optional_text(path: &Path) -> Result<Option<String>, GitRepositoryError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(config_error(
            "SshConfigurationFile",
            format!("could not read {}: {error}", path.display()),
        )),
    }
}

fn tokens(line: &str) -> Result<Vec<String>, GitRepositoryError> {
    let mut result = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut characters = line.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '#' if quote.is_none() => break,
            '"' | '\'' if quote == Some(character) => quote = None,
            '"' | '\'' if quote.is_none() => quote = Some(character),
            '\\' if characters.peek().is_some_and(|next| {
                *next == '\\' || Some(*next) == quote || next.is_whitespace()
            }) =>
            {
                word.push(characters.next().ok_or_else(|| {
                    config_error("SshConfigurationSyntax", "missing SSH escape character")
                })?)
            }
            character if quote.is_none() && (character.is_whitespace() || character == '=') => {
                if !word.is_empty() {
                    result.push(std::mem::take(&mut word));
                }
            }
            character => word.push(character),
        }
    }
    if quote.is_some() {
        return Err(config_error(
            "SshConfigurationSyntax",
            "unterminated SSH configuration quote",
        ));
    }
    if !word.is_empty() {
        result.push(word);
    }
    Ok(result)
}

fn pattern_matches(pattern: &str, value: &str) -> bool {
    // SSH patterns use only * and ?. Known-host endpoint brackets are literal.
    let pattern = pattern.replace('[', "\\[").replace(']', "\\]");
    gix_glob::wildmatch(
        pattern.as_bytes().as_bstr(),
        value.as_bytes().as_bstr(),
        gix_glob::wildmatch::Mode::IGNORE_CASE,
    )
}

fn patterns_match<'a>(patterns: impl IntoIterator<Item = &'a str>, host: &str) -> bool {
    let mut positive = false;
    for pattern in patterns {
        if let Some(negative) = pattern.strip_prefix('!') {
            if pattern_matches(negative, host) {
                return false;
            }
        } else if pattern_matches(pattern, host) {
            positive = true;
        }
    }
    positive
}

#[derive(Default)]
struct Profile {
    values: BTreeMap<String, Vec<String>>,
    identities: Vec<String>,
}

impl Profile {
    fn parse(text: &str, host: &str) -> Result<Self, GitRepositoryError> {
        let mut profile = Self::default();
        let mut active = true;
        for (index, line) in text.lines().enumerate() {
            let words = tokens(line)?;
            let Some(keyword) = words.first() else {
                continue;
            };
            let keyword = keyword.to_ascii_lowercase();
            let values = &words[1..];
            if keyword == "host" {
                if values.is_empty() {
                    return Err(config_error(
                        "SshConfigurationSyntax",
                        "Host requires a pattern",
                    ));
                }
                active = patterns_match(values.iter().map(String::as_str), host);
                continue;
            }
            if keyword == "match" {
                return Err(unsupported(
                    "SSH Match blocks are not supported by native transport",
                ));
            }
            if !active {
                continue;
            }
            if values.is_empty() {
                return Err(config_error(
                    "SshConfigurationSyntax",
                    format!("SSH option on line {} requires a value", index + 1),
                ));
            }
            match keyword.as_str() {
                "identityfile" => {
                    if values.len() != 1 {
                        return Err(config_error(
                            "SshConfigurationSyntax",
                            "IdentityFile requires one quoted path",
                        ));
                    }
                    profile.identities.push(values[0].clone());
                }
                "userknownhostsfile" | "globalknownhostsfile" => {
                    profile
                        .values
                        .entry(keyword)
                        .or_insert_with(|| values.to_vec());
                }
                "hostname"
                | "user"
                | "port"
                | "identityagent"
                | "identitiesonly"
                | "stricthostkeychecking"
                | "batchmode"
                | "preferredauthentications"
                | "addkeystoagent" => {
                    if values.len() != 1 {
                        return Err(config_error(
                            "SshConfigurationSyntax",
                            format!("{keyword} requires one value"),
                        ));
                    }
                    profile
                        .values
                        .entry(keyword)
                        .or_insert_with(|| values.to_vec());
                }
                _ => {
                    return Err(unsupported(format!(
                        "SSH option '{keyword}' on line {} is not supported by native transport",
                        index + 1
                    )))
                }
            }
        }
        Ok(profile)
    }

    fn value(&self, key: &str) -> Option<&str> {
        self.values
            .get(key)
            .and_then(|values| values.first())
            .map(String::as_str)
    }
}

fn yes_no(value: Option<&str>, default: bool, name: &str) -> Result<bool, GitRepositoryError> {
    match value {
        None => Ok(default),
        Some(value) if value.eq_ignore_ascii_case("yes") => Ok(true),
        Some(value) if value.eq_ignore_ascii_case("no") => Ok(false),
        Some(_) => Err(unsupported(format!("{name} requires yes or no"))),
    }
}

fn expand(
    value: &str,
    home: &Path,
    host: &str,
    original_host: &str,
    username: &str,
    port: u16,
) -> Result<String, GitRepositoryError> {
    let home = home.to_str().ok_or(GitRepositoryError::NonUtf8Path)?;
    let mut result = String::new();
    let mut characters = value.chars();
    while let Some(character) = characters.next() {
        if character != '%' {
            result.push(character);
            continue;
        }
        match characters.next() {
            Some('%') => result.push('%'),
            Some('d') => result.push_str(home),
            Some('h') => result.push_str(host),
            Some('n') => result.push_str(original_host),
            Some('r') => result.push_str(username),
            Some('p') => result.push_str(&port.to_string()),
            _ => return Err(unsupported("unsupported SSH path or HostName token")),
        }
    }
    if result == "~" {
        return Ok(home.to_owned());
    }
    if let Some(relative) = result
        .strip_prefix("~/")
        .or_else(|| result.strip_prefix("~\\"))
    {
        return Ok(Path::new(home)
            .join(relative)
            .to_string_lossy()
            .into_owned());
    }
    if result.starts_with('~') {
        return Err(unsupported(
            "SSH paths for another user's home are not supported",
        ));
    }
    Ok(result)
}

fn path_value(
    value: &str,
    home: &Path,
    host: &str,
    original_host: &str,
    username: &str,
    port: u16,
) -> Result<PathBuf, GitRepositoryError> {
    let path = PathBuf::from(expand(value, home, host, original_host, username, port)?);
    Ok(if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map_err(|error| config_error("SshConfigurationPath", error.to_string()))?
            .join(path)
    })
}

fn decode_username(value: &str) -> Result<String, GitRepositoryError> {
    let mut decoded = Vec::new();
    let mut bytes = value.as_bytes().iter().copied();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = bytes.next().and_then(|byte| char::from(byte).to_digit(16));
            let low = bytes.next().and_then(|byte| char::from(byte).to_digit(16));
            let (Some(high), Some(low)) = (high, low) else {
                return Err(config_error(
                    "SshUsername",
                    "invalid percent escape in SSH username",
                ));
            };
            decoded.push((high * 16 + low) as u8);
        } else {
            decoded.push(byte);
        }
    }
    let username = String::from_utf8(decoded)
        .map_err(|_| config_error("SshUsername", "SSH username must be UTF-8"))?;
    if username.chars().any(char::is_control) {
        return Err(config_error(
            "SshUsername",
            "SSH username contains a control character",
        ));
    }
    Ok(username)
}

impl SshTransport {
    pub fn resolve(url: &str) -> Result<Self, GitRepositoryError> {
        let home = crate::config::platform_home_dir()
            .map_err(|error| config_error("SshHomeDirectory", error.to_string()))?;
        Self::resolve_at(url, &home)
    }

    fn resolve_at(remote: &str, home: &Path) -> Result<Self, GitRepositoryError> {
        let mut url = if remote.contains("://") {
            url::Url::parse(remote)
                .map_err(|_| config_error("SshRemoteUrl", "invalid SSH remote URL"))?
        } else {
            let separator = remote
                .find("]:")
                .map(|index| index + 1)
                .or_else(|| remote.find(':'))
                .ok_or_else(|| config_error("SshRemoteUrl", "invalid SCP-style remote URL"))?;
            let authority = &remote[..separator];
            let path = &remote[separator + 1..];
            let path = if path.starts_with('/') {
                path.to_owned()
            } else {
                format!("/~/{path}")
            };
            url::Url::parse(&format!("ssh://{authority}{path}"))
                .map_err(|_| config_error("SshRemoteUrl", "invalid SCP-style remote URL"))?
        };
        if url.password().is_some() {
            return Err(unsupported(
                "SSH passwords in remote URLs are not supported",
            ));
        }
        let original_host = url
            .host_str()
            .ok_or_else(|| config_error("SshRemoteUrl", "SSH remote has no host"))?
            .trim_matches(['[', ']'])
            .to_owned();
        let text = optional_text(&home.join(".ssh").join("config"))?.unwrap_or_default();
        let profile = Profile::parse(&text, &original_host)?;
        let username = if url.username().is_empty() {
            match profile.value("user") {
                Some(username) => username.to_owned(),
                None => whoami::username()
                    .map_err(|error| config_error("SshUsername", error.to_string()))?,
            }
        } else {
            decode_username(url.username())?
        };
        // Port 22 is the SSH protocol default, not an execution limit.
        let port = match url.port() {
            Some(port) => port,
            None => profile
                .value("port")
                .map(str::parse::<u16>)
                .transpose()
                .map_err(|_| config_error("SshPort", "SSH Port must be a nonzero u16"))?
                .unwrap_or(22),
        };
        if port == 0 {
            return Err(config_error("SshPort", "SSH Port must be nonzero"));
        }
        let host = expand(
            profile.value("hostname").unwrap_or(&original_host),
            home,
            &original_host,
            &original_host,
            &username,
            port,
        )?;
        let url_host = if host.contains(':') {
            format!("[{host}]")
        } else {
            host.clone()
        };
        url.set_scheme("ssh")
            .map_err(|_| config_error("SshRemoteUrl", "could not select SSH scheme"))?;
        url.set_host(Some(&url_host))
            .map_err(|_| config_error("SshHostName", "invalid SSH HostName"))?;
        url.set_username(&username)
            .map_err(|_| config_error("SshUsername", "invalid SSH User"))?;
        url.set_port(Some(port))
            .map_err(|_| config_error("SshPort", "invalid SSH Port"))?;
        let identities_only = yes_no(profile.value("identitiesonly"), false, "IdentitiesOnly")?;
        let agent = match profile.value("identityagent") {
            None => !identities_only,
            Some(value) if value.eq_ignore_ascii_case("none") => false,
            Some(_) => return Err(unsupported("explicit IdentityAgent selection is unavailable in the native SDK; use its platform agent or IdentityAgent none")),
        };
        if let Some(value) = profile.value("stricthostkeychecking") {
            if !value.eq_ignore_ascii_case("yes") && !value.eq_ignore_ascii_case("ask") {
                return Err(unsupported("native SSH requires an existing trusted host key; interactive or disabled host verification is not supported"));
            }
        }
        if profile.value("batchmode").is_some() {
            yes_no(profile.value("batchmode"), true, "BatchMode")?;
        }
        if profile
            .value("preferredauthentications")
            .is_some_and(|value| value != "publickey")
        {
            return Err(unsupported(
                "native SSH supports public-key authentication only",
            ));
        }
        if yes_no(profile.value("addkeystoagent"), false, "AddKeysToAgent")? {
            return Err(unsupported(
                "native SSH does not add identities to an agent",
            ));
        }
        let identity_values = if profile.identities.is_empty() {
            vec![
                "~/.ssh/id_rsa".to_owned(),
                "~/.ssh/id_ecdsa".to_owned(),
                "~/.ssh/id_ed25519".to_owned(),
            ]
        } else {
            profile.identities
        };
        let identities = identity_values
            .iter()
            .filter(|value| !value.eq_ignore_ascii_case("none"))
            .map(|value| path_value(value, home, &host, &original_host, &username, port))
            .collect::<Result<Vec<_>, _>>()?;
        let lookup = if port == 22 {
            host.clone()
        } else {
            format!("[{host}]:{port}")
        };
        let mut known_files = profile
            .values
            .get("userknownhostsfile")
            .cloned()
            .unwrap_or_else(|| {
                vec![
                    "~/.ssh/known_hosts".to_owned(),
                    "~/.ssh/known_hosts2".to_owned(),
                ]
            });
        if let Some(global) = profile.values.get("globalknownhostsfile") {
            known_files.extend(global.iter().cloned());
        }
        let mut pins = Vec::new();
        for value in known_files
            .iter()
            .filter(|value| !value.eq_ignore_ascii_case("none"))
        {
            let path = path_value(value, home, &host, &original_host, &username, port)?;
            if let Some(text) = optional_text(&path)? {
                pins.extend(host_pins(&text, &lookup)?);
            }
        }
        Ok(Self {
            url: url.into(),
            username,
            identities,
            agent,
            trust: SshTrust { host, pins },
        })
    }

    pub fn credential_provider(&self) -> Result<GitCredentialProvider, GitRepositoryError> {
        let mut keys = Vec::new();
        for path in &self.identities {
            match fs::metadata(path) {
                Ok(metadata) if metadata.is_file() => {
                    let mut public = path.as_os_str().to_os_string();
                    public.push(".pub");
                    let public = PathBuf::from(public);
                    let public = match fs::metadata(&public) {
                        Ok(metadata) if metadata.is_file() => Some(public),
                        Ok(_) => {
                            return Err(config_error(
                                "SshPublicKey",
                                "SSH public key must be a regular file",
                            ))
                        }
                        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                        Err(error) => return Err(config_error("SshPublicKey", error.to_string())),
                    };
                    keys.push((path.clone(), public));
                }
                Ok(_) => {
                    return Err(config_error(
                        "SshIdentityFile",
                        "SSH identity must be a regular file",
                    ))
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(config_error("SshIdentityFile", error.to_string())),
            }
        }
        let mut keys = keys.into_iter();
        let mut agent = self.agent;
        let username = self.username.clone();
        Ok(GitCredentialProvider::new(move |_, hint, allowed| {
            let username = hint.unwrap_or(&username).to_owned();
            if allowed.contains(CredentialType::USERNAME) {
                return Ok(GitCredential::Username { username });
            }
            if allowed.contains(CredentialType::SSH_KEY) {
                if agent {
                    agent = false;
                    return Ok(GitCredential::SshAgent { username });
                }
                if let Some((private_key, public_key)) = keys.next() {
                    return Ok(GitCredential::SshKey {
                        username,
                        public_key,
                        private_key,
                        passphrase: None,
                    });
                }
            }
            Err(GitAuthenticationError::SshProvider)
        }))
    }

    pub fn repository(
        &self,
        original: &Repository,
        name: &str,
        push: bool,
    ) -> Result<Repository, GitRepositoryError> {
        let mut config = original
            .config()
            .map_err(|error| config_error("SshMappedConfiguration", error.to_string()))?;
        if std::env::var_os("GIT_SSH").is_some_and(|value| !value.is_empty())
            || std::env::var_os("GIT_SSH_COMMAND").is_some_and(|value| !value.is_empty())
        {
            return Err(unsupported(
                "Git SSH command overrides are not supported by native transport",
            ));
        }
        match config.open_level(ConfigLevel::App) {
            Ok(_) => {
                return Err(unsupported(
                    "an existing App configuration backend prevents a scoped SSH URL mapping",
                ))
            }
            Err(error) if error.code() == git2::ErrorCode::NotFound => {}
            Err(error) => return Err(config_error("SshMappedConfiguration", error.to_string())),
        }
        let global = std::env::var_os("GIT_CONFIG_GLOBAL").map(PathBuf::from);
        let system = std::env::var_os("GIT_CONFIG_SYSTEM").map(PathBuf::from);
        let no_system = match std::env::var("GIT_CONFIG_NOSYSTEM") {
            Ok(value) => Config::parse_bool(value)
                .map_err(|error| config_error("SshMappedConfiguration", error.to_string()))?,
            Err(std::env::VarError::NotPresent) => false,
            Err(error) => return Err(config_error("SshMappedConfiguration", error.to_string())),
        };
        let overlay =
            std::env::temp_dir().join(format!("soda-ssh-{}.config", uuid::Uuid::new_v4()));
        let mut open = OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.mode(0o600);
        }
        drop(
            open.open(&overlay)
                .map_err(|error| config_error("SshMappedConfiguration", error.to_string()))?,
        );
        let mapped = (|| {
            let map_error =
                |error: git2::Error| config_error("SshMappedConfiguration", error.to_string());
            let mut snapshot = config.snapshot().map_err(map_error)?;
            select_git_config_sources(
                &mut snapshot,
                &overlay,
                global.as_deref(),
                system.as_deref(),
                no_system,
            )
            .map_err(map_error)?;
            // Freeze empty replacement backends before this file becomes the URL overlay.
            let mut snapshot = snapshot.snapshot().map_err(map_error)?;
            match snapshot.get_entry("core.sshCommand") {
                Ok(command) if command.has_value() && !command.value_bytes().is_empty() => {
                    return Err(unsupported(format!(
                        "core.sshCommand at {:?} level is not supported by native transport",
                        command.level()
                    )))
                }
                Ok(_) => {}
                Err(error) if error.code() == git2::ErrorCode::NotFound => {}
                Err(error) => return Err(map_error(error)),
            }
            let mut temporary = Config::open(&overlay).map_err(map_error)?;
            temporary
                .set_str(&format!("remote.{name}.url"), &self.url)
                .map_err(map_error)?;
            if push {
                temporary
                    .set_str(&format!("remote.{name}.pushurl"), &self.url)
                    .map_err(map_error)?;
            }
            snapshot
                .add_file(&overlay, ConfigLevel::App, false)
                .map_err(map_error)?;
            snapshot.snapshot().map_err(map_error)
        })();
        fs::remove_file(&overlay)
            .map_err(|error| config_error("SshMappedConfigurationCleanup", error.to_string()))?;
        let snapshot = mapped?;
        let scoped = Repository::open(original.path())
            .map_err(|error| config_error("SshMappedRepository", error.to_string()))?;
        scoped
            .set_config(&snapshot)
            .map_err(|error| config_error("SshMappedConfiguration", error.to_string()))?;
        {
            let remote = scoped
                .find_remote(name)
                .map_err(|error| config_error("SshMappedRemote", error.to_string()))?;
            if remote
                .url()
                .map_err(|error| config_error("SshMappedRemote", error.to_string()))?
                != self.url
                || (push
                    && remote
                        .pushurl()
                        .map_err(|error| config_error("SshMappedRemote", error.to_string()))?
                        != Some(self.url.as_str()))
            {
                return Err(unsupported(
                    "Git URL rewrite rules changed the mapped SSH destination",
                ));
            }
        }
        Ok(scoped)
    }
}

fn hashed_host_matches(pattern: &str, host: &str) -> Result<bool, GitRepositoryError> {
    let Some(rest) = pattern.strip_prefix("|1|") else {
        return Err(unsupported("unsupported hashed SSH known-host name"));
    };
    let (salt, expected) = rest
        .split_once('|')
        .ok_or_else(|| config_error("SshKnownHosts", "invalid hashed host name"))?;
    let salt = crate::resolution_cache::decode_base64(salt)
        .map_err(|error| config_error("SshKnownHosts", error))?;
    let expected = crate::resolution_cache::decode_base64(expected)
        .map_err(|error| config_error("SshKnownHosts", error))?;
    // RFC 2104 specifies the SHA-1 HMAC block size and pad bytes.
    let key = if salt.len() > 64 {
        Sha1::digest(&salt).to_vec()
    } else {
        salt
    };
    let mut inner = [0x36; 64];
    let mut outer = [0x5c; 64];
    for (index, byte) in key.iter().enumerate() {
        inner[index] ^= byte;
        outer[index] ^= byte;
    }
    let mut digest = Sha1::new();
    digest.update(inner);
    digest.update(host.as_bytes());
    let inner = digest.finalize();
    let mut digest = Sha1::new();
    digest.update(outer);
    digest.update(inner);
    Ok(digest.finalize().as_slice() == expected)
}

fn host_pins(text: &str, host: &str) -> Result<Vec<HostPin>, GitRepositoryError> {
    let mut pins = Vec::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let Some(first) = words.next().filter(|word| !word.starts_with('#')) else {
            continue;
        };
        let (marker, hosts) = if first.starts_with('@') {
            (
                Some(first),
                words
                    .next()
                    .ok_or_else(|| config_error("SshKnownHosts", "host-key marker has no host"))?,
            )
        } else {
            (None, first)
        };
        let matches = if hosts.starts_with('|') {
            hashed_host_matches(hosts, host)?
        } else {
            patterns_match(hosts.split(','), host)
        };
        if !matches {
            continue;
        }
        if marker.is_some_and(|marker| marker != "@revoked") {
            return Err(unsupported(
                "SSH certificate-authority host keys are not supported by native transport",
            ));
        }
        let algorithm = words
            .next()
            .ok_or_else(|| config_error("SshKnownHosts", "host-key algorithm is missing"))?;
        let key = words
            .next()
            .ok_or_else(|| config_error("SshKnownHosts", "host-key data is missing"))?;
        let key = crate::resolution_cache::decode_base64(key)
            .map_err(|error| config_error("SshKnownHosts", error))?;
        pins.push(HostPin {
            algorithm: algorithm.to_owned(),
            key,
            revoked: marker.is_some(),
        });
    }
    Ok(pins)
}

impl SshTrust {
    pub fn check(
        &self,
        certificate: &git2::cert::Cert<'_>,
        host: &str,
    ) -> Result<git2::CertificateCheckStatus, GitErrorDetails> {
        let accepted = certificate.as_hostkey().is_some_and(|certificate| {
            certificate
                .hostkey()
                .zip(certificate.hostkey_type())
                .is_some_and(|(key, kind)| {
                    host.eq_ignore_ascii_case(&self.host)
                        && !self.pins.iter().any(|pin| {
                            pin.revoked && pin.algorithm == kind.name() && pin.key == key
                        })
                        && self.pins.iter().any(|pin| {
                            !pin.revoked && pin.algorithm == kind.name() && pin.key == key
                        })
                })
        });
        if accepted {
            Ok(git2::CertificateCheckStatus::CertificateOk)
        } else {
            Err(GitErrorDetails {
                code: "SshHostKey".to_owned(),
                message: "SSH host key is unknown, changed, or revoked".to_owned(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Home(PathBuf);

    impl Home {
        fn new(config: &str) -> Result<Self, io::Error> {
            let path = std::env::temp_dir().join(format!("soda-ssh-unit-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path)?;
            let home = Self(path);
            fs::create_dir(home.0.join(".ssh"))?;
            fs::write(home.0.join(".ssh").join("config"), config)?;
            Ok(home)
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                panic!(
                    "could not remove owned test home {}: {error}",
                    self.0.display()
                );
            }
        }
    }

    fn owned_repository(home: &Home) -> Result<Repository, git2::Error> {
        let repository = Repository::init(home.0.join("repo"))?;
        let config = Config::open(&repository.path().join("config"))?;
        repository.set_config(&config)?;
        Ok(repository)
    }

    #[test]
    fn profile_preserves_first_values_additive_keys_and_host_exclusions(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let profile = Profile::parse(
                "Host alias* !alias-bad\n HostName first.example\n Port 2201\n IdentityFile first\nHost *\n HostName last.example\n Port 2202\n IdentityFile second\n",
                "alias-good",
            )?;
        assert_eq!(profile.value("hostname"), Some("first.example"));
        assert_eq!(profile.value("port"), Some("2201"));
        assert_eq!(profile.identities, ["first", "second"]);
        let excluded = Profile::parse(
            "Host alias* !alias-bad\n User first\nHost *\n User fallback\n",
            "alias-bad",
        )?;
        assert_eq!(excluded.value("user"), Some("fallback"));
        assert_eq!(
            tokens(r#"IdentityFile "C:\Users\Marcus Markiewicz\.ssh\id.rsa" # comment"#)?,
            ["IdentityFile", r"C:\Users\Marcus Markiewicz\.ssh\id.rsa"]
        );
        Ok(())
    }

    #[test]
    fn uri_user_and_port_win_while_profile_host_and_paths_apply(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = Home::new("Host alias\n HostName target.example\n User ignored\n Port 2201\n IdentityAgent none\n IdentityFile \"~/.ssh/%h.%r\"\n")?;
        let transport =
            SshTransport::resolve_at("ssh://DOMAIN%5Cuser@alias:2202/repo.git", &home.0)?;
        assert_eq!(
            transport.url,
            "ssh://DOMAIN%5Cuser@target.example:2202/repo.git"
        );
        assert_eq!(transport.username, r"DOMAIN\user");
        assert_eq!(
            transport.identities,
            [home.0.join(".ssh").join(r"target.example.DOMAIN\user")]
        );
        assert!(!transport.agent);
        Ok(())
    }

    #[test]
    fn scp_relative_path_retains_home_relative_transport_semantics(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = Home::new("Host alias\n HostName target.example\n Port 2201\n IdentityFile none\n IdentitiesOnly no\n")?;
        let transport = SshTransport::resolve_at("git@alias:relative.git", &home.0)?;
        assert_eq!(
            transport.url,
            "ssh://git@target.example:2201/~/relative.git"
        );
        assert!(transport.agent);
        assert_eq!(transport.username, "git");
        Ok(())
    }

    #[test]
    fn identity_only_provider_offers_each_owned_key_then_typed_refusal(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = Home::new("Host *\n IdentitiesOnly yes\n IdentityFile ~/.ssh/first.key\n IdentityFile ~/.ssh/second\n")?;
        fs::write(home.0.join(".ssh").join("first.key"), "owned fixture")?;
        fs::write(home.0.join(".ssh").join("first.key.pub"), "owned fixture")?;
        fs::write(home.0.join(".ssh").join("second"), "owned fixture")?;
        let transport = SshTransport::resolve_at("ssh://git@host.test/repo", &home.0)?;
        let mut provider = transport.credential_provider()?;
        let first = provider.provide(
            "ssh://git@host.test/repo",
            Some("git"),
            CredentialType::SSH_KEY,
        )?;
        assert!(
            matches!(first, GitCredential::SshKey { public_key: Some(ref public), .. } if public.ends_with("first.key.pub"))
        );
        let second = provider.provide(
            "ssh://git@host.test/repo",
            Some("git"),
            CredentialType::SSH_KEY,
        )?;
        assert!(
            matches!(second, GitCredential::SshKey { ref private_key, .. } if private_key.ends_with("second"))
        );
        assert!(matches!(
            provider.provide(
                "ssh://git@host.test/repo",
                Some("git"),
                CredentialType::SSH_KEY
            ),
            Err(GitRepositoryError::Authentication(_))
        ));
        Ok(())
    }

    #[test]
    fn unsupported_security_and_process_forms_are_explicit(
    ) -> Result<(), Box<dyn std::error::Error>> {
        for config in [
            "Host *\n IdentityAgent /other/socket\n",
            "Host *\n ProxyCommand ssh proxy\n",
            "Include other.config\n",
            "Match all\n User git\n",
            "Host *\n StrictHostKeyChecking no\n",
        ] {
            let home = Home::new(config)?;
            assert!(
                matches!(SshTransport::resolve_at("ssh://git@host.test/repo", &home.0),
                    Err(GitRepositoryError::Config(ref details)) if details.code == "UnsupportedSshConfiguration")
            );
        }
        Ok(())
    }

    #[test]
    fn known_hosts_accepts_plain_hashed_and_revoked_records(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let pins = host_pins(
                "[host.test]:2222 ssh-rsa AQID\n|1|YWJjZA==|JAV7B5Vjr3KzVjxrdNvxLIhaTj4= ssh-rsa BAUG\n@revoked [host.test]:2222 ssh-rsa BwgJ\n",
                "[host.test]:2222",
            )?;
        assert_eq!(pins.len(), 3);
        assert_eq!(pins[0].key, [1, 2, 3]);
        assert_eq!(pins[1].key, [4, 5, 6]);
        assert!(pins[2].revoked);
        assert_eq!(pins[2].key, [7, 8, 9]);
        Ok(())
    }

    #[test]
    fn mapped_repository_retains_named_specs_and_source_config(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = Home::new("Host alias\n HostName target.example\n IdentityAgent none\n")?;
        let repository = owned_repository(&home)?;
        repository.remote("origin", "ssh://git@alias/repo.git")?;
        repository
            .config()?
            .set_str("remote.origin.fetch", "+refs/heads/*:refs/remotes/custom/*")?;
        repository
            .config()?
            .set_str("remote.origin.tagOpt", "--tags")?;
        let before = fs::read(repository.path().join("config"))?;
        let transport = SshTransport::resolve_at("ssh://git@alias/repo.git", &home.0)?;
        let scoped = transport.repository(&repository, "origin", true)?;
        let remote = scoped.find_remote("origin")?;
        assert_eq!(remote.name()?, Some("origin"));
        assert_eq!(remote.url()?, transport.url);
        assert_eq!(remote.pushurl()?, Some(transport.url.as_str()));
        assert_eq!(
            scoped.config()?.get_string("remote.origin.fetch")?,
            "+refs/heads/*:refs/remotes/custom/*"
        );
        assert_eq!(
            scoped.config()?.get_string("remote.origin.tagOpt")?,
            "--tags"
        );
        assert_eq!(fs::read(repository.path().join("config"))?, before);
        Ok(())
    }

    #[test]
    fn default_provider_keeps_one_profile_for_route_and_trust(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = Home::new(
            "Host alias\n HostName first.example\n IdentityAgent none\n IdentityFile none\n",
        )?;
        let repository = owned_repository(&home)?;
        let url = "ssh://git@alias/repo.git";
        repository.remote("origin", url)?;
        let transport = SshTransport::resolve_at(url, &home.0)?;
        let mut provider = transport.credential_provider()?;
        provider.ssh_transport = Some(transport);
        fs::write(
            home.0.join(".ssh").join("config"),
            "Host *\n ProxyCommand unsupported\n",
        )?;
        let discovered = super::super::GitRepository::discover(home.0.join("repo"))?;
        let config = Config::open(&repository.path().join("config"))?;
        discovered._repository.set_config(&config)?;
        let (_, selected) = discovered.ssh_remote_repository(
            "origin",
            git2::Direction::Fetch,
            &mut Some(provider),
        )?;
        let selected = selected.ok_or("SSH route is missing")?;
        assert_eq!(selected.url, "ssh://git@first.example:22/repo.git");
        assert_eq!(selected.trust.host, "first.example");
        Ok(())
    }

    #[test]
    fn selected_git_sources_preserve_local_and_owned_global_values(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = Home::new("Host *\n IdentityAgent none\n")?;
        let repository = owned_repository(&home)?;
        repository.remote("origin", "ssh://git@host.test/repo")?;
        let before = fs::read(repository.path().join("config"))?;
        let ambient = home.0.join("ambient.config");
        fs::write(&ambient, "[core]\n sshCommand = ssh -F ambient.config\n")?;
        let global = home.0.join("owned-global.config");
        fs::write(
            &global,
            "[remote \"origin\"]\n tagOpt = --tags\n[core]\n sshCommand =\n",
        )?;
        let empty = home.0.join("empty.config");
        fs::write(&empty, "")?;
        let mut config = repository.config()?;
        for level in [
            ConfigLevel::ProgramData,
            ConfigLevel::System,
            ConfigLevel::XDG,
            ConfigLevel::Global,
        ] {
            config.add_file(&ambient, level, true)?;
        }
        assert_eq!(
            config.get_string("core.sshCommand")?,
            "ssh -F ambient.config"
        );
        let mut selected = config.snapshot()?;
        select_git_config_sources(&mut selected, &empty, Some(&global), None, true)?;
        let selected = selected.snapshot()?;
        assert_eq!(selected.get_string("core.sshCommand")?, "");
        assert_eq!(selected.get_string("remote.origin.tagOpt")?, "--tags");
        assert_eq!(
            selected.get_string("remote.origin.url")?,
            "ssh://git@host.test/repo"
        );
        assert_eq!(
            selected.get_string("remote.origin.fetch")?,
            "+refs/heads/*:refs/remotes/origin/*"
        );
        let system = home.0.join("owned-system.config");
        fs::write(&system, "[source]\n selected = owned-system\n")?;
        let mut selected_system = config.snapshot()?;
        select_git_config_sources(
            &mut selected_system,
            &empty,
            Some(&global),
            Some(&system),
            false,
        )?;
        let selected_system = selected_system.snapshot()?;
        assert_eq!(
            selected_system.get_string("source.selected")?,
            "owned-system"
        );
        assert_eq!(selected_system.get_string("core.sshCommand")?, "");
        assert_eq!(
            config.get_string("core.sshCommand")?,
            "ssh -F ambient.config"
        );
        assert_eq!(fs::read(repository.path().join("config"))?, before);
        Ok(())
    }

    #[test]
    fn configured_ssh_command_has_an_explicit_preserved_state_refusal(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = Home::new("Host *\n IdentityAgent none\n")?;
        let repository = owned_repository(&home)?;
        repository.remote("origin", "ssh://git@host.test/repo")?;
        repository
            .config()?
            .set_str("core.sshCommand", "ssh -F other.config")?;
        let before = fs::read(repository.path().join("config"))?;
        let transport = SshTransport::resolve_at("ssh://git@host.test/repo", &home.0)?;
        assert!(matches!(transport.repository(&repository, "origin", false),
            Err(GitRepositoryError::Config(ref details)) if details.code == "UnsupportedSshConfiguration"));
        assert_eq!(fs::read(repository.path().join("config"))?, before);
        Ok(())
    }

    #[test]
    fn app_conflict_and_second_rewrite_refuse_before_transport(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = Home::new("Host *\n IdentityAgent none\n")?;
        let repository = owned_repository(&home)?;
        repository.remote("origin", "ssh://git@host.test/repo")?;
        let transport = SshTransport::resolve_at("ssh://git@host.test/repo", &home.0)?;
        let app_path = home.0.join("app.config");
        fs::write(&app_path, "[remote \"origin\"]\n tagOpt = --tags\n")?;
        let mut config = repository.config()?;
        config.add_file(&app_path, ConfigLevel::App, false)?;
        assert!(matches!(transport.repository(&repository, "origin", false),
                Err(GitRepositoryError::Config(ref details)) if details.code == "UnsupportedSshConfiguration"));
        assert_eq!(config.get_string("remote.origin.tagOpt")?, "--tags");
        let mut local = Config::open(&repository.path().join("config"))?;
        local.set_str("url.ssh://other.test/.insteadOf", &transport.url)?;
        repository.set_config(&local)?;
        let before = fs::read(repository.path().join("config"))?;
        assert!(matches!(transport.repository(&repository, "origin", false),
                Err(GitRepositoryError::Config(ref details)) if details.code == "UnsupportedSshConfiguration"));
        assert_eq!(fs::read(repository.path().join("config"))?, before);
        Ok(())
    }
}

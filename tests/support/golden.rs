use crate::support::native_cli;
use git2::build::CheckoutBuilder;
use git2::{Commit, Repository, RepositoryInitOptions, Signature, Time};
use serde_json::Value;
use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

pub struct RunResult {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

const GOLDEN_AUTHOR_NAME: &str = "tester";
const GOLDEN_AUTHOR_EMAIL: &str = "t@t";

struct GoldenRepo {
    root: PathBuf,
    cwd: PathBuf,
    home: PathBuf,
    auto_init: bool,
    cl_seq: Cell<u32>,
}

impl GoldenRepo {
    fn empty() -> Self {
        let (root, cwd, home) = Self::create_dirs();
        Self {
            root,
            cwd,
            home,
            auto_init: false,
            cl_seq: Cell::new(0),
        }
    }

    fn create_dirs() -> (PathBuf, PathBuf, PathBuf) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "soda-golden-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let cwd = root.join("repo");
        let home = root.join("home");
        fs::create_dir_all(&cwd).expect("create golden repository");
        fs::create_dir_all(&home).expect("create golden home");
        fs::write(home.join("empty.gitconfig"), "").expect("write isolated Git config");
        (root, cwd, home)
    }

    fn new(seed: &[(&str, &str, &str)], auto_init: bool) -> Self {
        let (root, cwd, home) = Self::create_dirs();

        let repository =
            Repository::init_opts(&cwd, RepositoryInitOptions::new().initial_head("main"))
                .expect("initialize golden repository");
        {
            let mut config = repository.config().expect("open golden Git config");
            config
                .set_str("user.name", GOLDEN_AUTHOR_NAME)
                .expect("set golden author name");
            config
                .set_str("user.email", GOLDEN_AUTHOR_EMAIL)
                .expect("set golden author email");
            config
                .set_str("core.autocrlf", "false")
                .expect("disable golden autocrlf");
        }
        for (rel, content, message) in seed {
            commit_path(&repository, rel, content, message);
        }

        Self {
            root,
            cwd,
            home,
            auto_init,
            cl_seq: Cell::new(0),
        }
    }

    fn run_sd(&self, args: &[&str]) -> RunResult {
        self.ensure_auto_init(first_command(args));
        self.invoke(args)
    }

    fn run_sd_owned(&self, args: &[String]) -> RunResult {
        let refs = args.iter().map(String::as_str).collect::<Vec<_>>();
        self.run_sd(&refs)
    }

    fn write_file(&self, rel: &str, content: &str) {
        let path = self.cwd.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create golden file parent");
        }
        fs::write(path, content).expect("write golden worktree file");
    }

    fn write_bytes(&self, rel: &str, content: &[u8]) {
        let path = self.cwd.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create golden file parent");
        }
        fs::write(path, content).expect("write golden worktree bytes");
    }

    fn abs(&self, rel: &str) -> String {
        self.cwd.join(rel).to_string_lossy().into_owned()
    }

    fn open(
        &self,
        action: &str,
        rels: &[&str],
        cl: Option<&str>,
        content: Option<&str>,
    ) -> RunResult {
        for rel in rels {
            if action == "delete" {
                let _ = fs::remove_file(self.cwd.join(rel));
            } else {
                let body = content.map(str::to_owned).unwrap_or_else(|| {
                    if action == "add" {
                        format!("{rel}\n")
                    } else {
                        format!("{rel} edited\n")
                    }
                });
                self.write_file(rel, &body);
            }
        }
        let changelist = cl.unwrap_or("default");
        let mut args = vec!["assign".to_owned(), "-c".to_owned(), changelist.to_owned()];
        args.extend(rels.iter().map(|rel| (*rel).to_owned()));
        self.run_sd_owned(&args)
    }

    fn new_cl(&self, desc: &str) -> String {
        let slug = {
            let mut token = String::new();
            let mut previous_dash = false;
            for ch in desc.chars() {
                if ch.is_ascii_alphanumeric() {
                    token.push(ch.to_ascii_lowercase());
                    previous_dash = false;
                } else if !previous_dash && !token.is_empty() {
                    token.push('-');
                    previous_dash = true;
                }
            }
            let token = token.trim_matches('-').to_owned();
            if token.is_empty() {
                "cl".to_owned()
            } else {
                token
            }
        };
        let seq = self.cl_seq.get() + 1;
        self.cl_seq.set(seq);
        let name = format!("{slug}-{seq}");
        let result = self.run_sd(&["change", &name]);
        assert_eq!(
            result.status, 0,
            "sd change {name} failed\nstdout:\n{}\nstderr:\n{}",
            result.stdout, result.stderr
        );
        name
    }

    fn run_git(&self, args: &[&str]) -> RunResult {
        let config = self.home.join("empty.gitconfig");
        let output = Command::new("git")
            .current_dir(&self.cwd)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("LOCALAPPDATA", &self.home)
            .env("GIT_CONFIG_GLOBAL", &config)
            .env("GIT_CONFIG_SYSTEM", &config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_NAME", GOLDEN_AUTHOR_NAME)
            .env("GIT_AUTHOR_EMAIL", GOLDEN_AUTHOR_EMAIL)
            .env("GIT_COMMITTER_NAME", GOLDEN_AUTHOR_NAME)
            .env("GIT_COMMITTER_EMAIL", GOLDEN_AUTHOR_EMAIL)
            .args(args)
            .output()
            .expect("invoke git for golden scenario");
        RunResult {
            status: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    fn with_origin(&self) {
        let remote_path = self.cwd.join("remote.git");
        Repository::init_opts(
            &remote_path,
            RepositoryInitOptions::new().bare(true).initial_head("main"),
        )
        .expect("create golden bare remote");
        let remote_url = remote_path.to_string_lossy().into_owned();
        let repository = Repository::open(&self.cwd).expect("open golden repository");
        let mut remote = repository
            .remote("origin", &remote_url)
            .expect("add golden origin remote");
        remote
            .push(&["refs/heads/main:refs/heads/main"], None)
            .expect("push golden main branch to origin");
        let head_id = repository
            .head()
            .expect("golden HEAD")
            .target()
            .expect("golden HEAD target");
        repository
            .reference(
                "refs/remotes/origin/main",
                head_id,
                true,
                "golden origin push",
            )
            .expect("update golden remote-tracking ref");
    }

    fn checkout_head_path(&self, rel: &str) {
        let repository = Repository::open(&self.cwd).expect("open golden repository");
        let mut checkout = CheckoutBuilder::new();
        checkout.force().path(rel);
        repository
            .checkout_head(Some(&mut checkout))
            .expect("checkout golden head path");
    }

    fn rev_parse(&self, spec: &str) -> String {
        let repository = Repository::open(&self.cwd).expect("open golden repository");
        let id = repository
            .revparse_single(spec)
            .unwrap_or_else(|err| panic!("rev-parse {spec}: {err}"))
            .id()
            .to_string();
        id
    }

    fn ensure_auto_init(&self, command: Option<&str>) {
        if !self.auto_init {
            return;
        }
        if matches!(command, Some("init" | "clone" | "connect" | "status")) {
            return;
        }
        if self.cwd.join(".sd").join("meta.json").is_file() {
            return;
        }
        soda_rs::lifecycle::init(&self.cwd, &[]).expect("initialize golden fixture");
    }

    fn invoke(&self, args: &[&str]) -> RunResult {
        let config = self.home.join("empty.gitconfig");
        let output = Command::new(env!("CARGO_BIN_EXE_sd"))
            .current_dir(&self.cwd)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("LOCALAPPDATA", &self.home)
            .env("GIT_CONFIG_GLOBAL", &config)
            .env("GIT_CONFIG_SYSTEM", &config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_NAME", GOLDEN_AUTHOR_NAME)
            .env("GIT_AUTHOR_EMAIL", GOLDEN_AUTHOR_EMAIL)
            .env("GIT_COMMITTER_NAME", GOLDEN_AUTHOR_NAME)
            .env("GIT_COMMITTER_EMAIL", GOLDEN_AUTHOR_EMAIL)
            .args(args)
            .output()
            .expect("invoke Rust CLI for golden scenario");
        RunResult {
            status: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).expect("golden stdout must be UTF-8"),
            stderr: String::from_utf8(output.stderr).expect("golden stderr must be UTF-8"),
        }
    }
}

impl Drop for GoldenRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn first_command<'a>(args: &'a [&'a str]) -> Option<&'a str> {
    args.iter()
        .copied()
        .find(|argument| !argument.starts_with('-'))
}

fn commit_path(repository: &Repository, rel: &str, content: &str, message: &str) {
    let workdir = repository
        .workdir()
        .expect("golden repository has a workdir");
    let path = workdir.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create golden seed parent");
    }
    fs::write(&path, content).expect("write golden seed file");
    let mut index = repository.index().expect("open golden index");
    index
        .add_path(Path::new(rel))
        .expect("stage golden seed file");
    index.write().expect("write golden index");
    let tree_id = index.write_tree().expect("write golden tree");
    let tree = repository.find_tree(tree_id).expect("open golden tree");
    let signature = Signature::new(
        GOLDEN_AUTHOR_NAME,
        GOLDEN_AUTHOR_EMAIL,
        &Time::new(1_700_000_000, 0),
    )
    .expect("create golden signature");
    let parent = repository
        .head()
        .ok()
        .and_then(|head| head.peel_to_commit().ok());
    let parents: Vec<&Commit> = parent.as_ref().into_iter().collect();
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            message,
            &tree,
            &parents,
        )
        .expect("commit golden seed");
}

fn corpus_dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("golden")
        .join(name)
}

fn current_user() -> &'static str {
    static USER: OnceLock<String> = OnceLock::new();
    USER.get_or_init(|| whoami::username().unwrap_or_else(|_| "unknown-user".to_owned()))
}

fn current_host() -> &'static str {
    static HOST: OnceLock<String> = OnceLock::new();
    HOST.get_or_init(|| whoami::hostname().unwrap_or_else(|_| "unknown-host".to_owned()))
}

fn replace_all(haystack: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return haystack.to_owned();
    }
    haystack.replace(needle, replacement)
}

fn replace_path_token(input: &str, token: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let marker_bytes = token.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(marker_bytes) {
            out.push_str(token);
            i += marker_bytes.len();
            if i < bytes.len() && matches!(bytes[i], b'\\' | b'/') {
                out.push('/');
                i += 1;
                while i < bytes.len() {
                    let next = bytes[i];
                    if next == b'\\' || next == b'/' {
                        if !out.ends_with('/') {
                            out.push('/');
                        }
                        i += 1;
                        continue;
                    }
                    if next.is_ascii_whitespace() || next == b'"' || next == b'\'' {
                        break;
                    }
                    let character = input[i..].chars().next().expect("UTF-8 boundary");
                    out.push(character);
                    i += character.len_utf8();
                }
            }
            continue;
        }
        let character = input[i..].chars().next().expect("UTF-8 boundary");
        out.push(character);
        i += character.len_utf8();
    }
    out
}

fn replace_prefix_line(input: &str, prefix: &str, replacement: &str) -> String {
    input
        .lines()
        .map(|line| {
            if let Some(rest) = line.strip_prefix(prefix) {
                if rest
                    .chars()
                    .next()
                    .map(|c| c.is_whitespace())
                    .unwrap_or(false)
                {
                    replacement.to_owned()
                } else {
                    line.to_owned()
                }
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn replace_hex_runs(input: &str, min: usize, max: usize, token: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_hexdigit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                i += 1;
            }
            let len = i - start;
            let prev_word = start > 0 && is_word_byte(bytes[start - 1]);
            let next_word = i < bytes.len() && is_word_byte(bytes[i]);
            let slice = &input[start..i];
            if !prev_word
                && !next_word
                && len >= min
                && len <= max
                && slice.bytes().all(|b| b.is_ascii_hexdigit())
                && (slice.bytes().any(|b| b.is_ascii_alphabetic())
                    || min >= 40
                    || token == "<SHA>"
                    || token == "<SHA12>"
                    || token == "<SHA40>")
            {
                out.push_str(token);
                continue;
            }
            out.push_str(slice);
            continue;
        }
        let character = input[i..].chars().next().expect("UTF-8 boundary");
        out.push(character);
        i += character.len_utf8();
    }
    out
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn replace_uuids(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if let Some(len) = uuid_len(&input[i..]) {
            let prev_word = i > 0 && is_word_byte(bytes[i - 1]);
            let next_word = i + len < bytes.len() && is_word_byte(bytes[i + len]);
            if !prev_word && !next_word {
                out.push_str("<UUID>");
                i += len;
                continue;
            }
        }
        let character = input[i..].chars().next().expect("UTF-8 boundary");
        out.push(character);
        i += character.len_utf8();
    }
    out
}

fn uuid_len(input: &str) -> Option<usize> {
    const LEN: usize = 36;
    if input.len() < LEN {
        return None;
    }
    let candidate = &input.as_bytes()[..LEN];
    let is_hex = |b: u8| b.is_ascii_hexdigit();
    if candidate[8] != b'-'
        || candidate[13] != b'-'
        || candidate[18] != b'-'
        || candidate[23] != b'-'
    {
        return None;
    }
    if !candidate[0..8].iter().all(|b| is_hex(*b)) {
        return None;
    }
    if !candidate[9..13].iter().all(|b| is_hex(*b)) {
        return None;
    }
    if !(candidate[14] >= b'1' && candidate[14] <= b'5') {
        return None;
    }
    if !candidate[15..18].iter().all(|b| is_hex(*b)) {
        return None;
    }
    if !matches!(candidate[19], b'8' | b'9' | b'a' | b'b' | b'A' | b'B') {
        return None;
    }
    if !candidate[20..23].iter().all(|b| is_hex(*b)) {
        return None;
    }
    if !candidate[24..36].iter().all(|b| is_hex(*b)) {
        return None;
    }
    Some(LEN)
}

fn replace_digits_after(input: &str, prefix: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(prefix) {
        let after = &rest[idx + prefix.len()..];
        if after.as_bytes().first().is_some_and(|b| b.is_ascii_digit()) {
            out.push_str(&rest[..idx]);
            out.push_str(replacement);
            rest = after.trim_start_matches(|c: char| c.is_ascii_digit());
            continue;
        }
        out.push_str(&rest[..idx + prefix.len()]);
        rest = after;
    }
    out.push_str(rest);
    out
}

fn replace_quoted_field(input: &str, field: &str, replacement: &str) -> String {
    let prefix = format!("\"{field}\":\"");
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(&prefix) {
        out.push_str(&rest[..idx]);
        out.push_str(replacement);
        rest = &rest[idx + prefix.len()..];
        if let Some(end) = rest.find('"') {
            rest = &rest[end + 1..];
        }
    }
    out.push_str(rest);
    out
}

fn replace_shelf_ids(input: &str) -> String {
    let prefix = "\"id\":\"s-";
    let alphabet = b"0123456789abcdefghjkmnpqrstvwxyz";
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if input[i..].starts_with(prefix) {
            let start = i + prefix.len();
            let end = start + 10;
            if end < bytes.len()
                && bytes[end] == b'"'
                && bytes[start..end]
                    .iter()
                    .all(|b| alphabet.contains(&b.to_ascii_lowercase()))
            {
                out.push_str("\"id\":\"<SHELFID>\"");
                i = end + 1;
                continue;
            }
        }
        let character = input[i..].chars().next().expect("UTF-8 boundary");
        out.push(character);
        i += character.len_utf8();
    }
    out
}

fn replace_iso_timestamps(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if looks_like_iso(&input[i..]) {
            let mut end = i + 19;
            if end < bytes.len() && bytes[end] == b'.' {
                end += 1;
                while end < bytes.len() && bytes[end].is_ascii_digit() {
                    end += 1;
                }
            }
            if end < bytes.len() && (bytes[end] == b'Z' || bytes[end] == b'+' || bytes[end] == b'-')
            {
                if bytes[end] == b'Z' {
                    end += 1;
                } else {
                    end += 1;
                    if end + 1 < bytes.len()
                        && bytes[end].is_ascii_digit()
                        && bytes[end + 1].is_ascii_digit()
                    {
                        end += 2;
                        if end < bytes.len() && bytes[end] == b':' {
                            end += 1;
                        }
                        if end + 1 < bytes.len()
                            && bytes[end].is_ascii_digit()
                            && bytes[end + 1].is_ascii_digit()
                        {
                            end += 2;
                        }
                    }
                }
                let prev_word = i > 0 && is_word_byte(bytes[i - 1]);
                let next_word = end < bytes.len() && is_word_byte(bytes[end]);
                if !prev_word && !next_word {
                    out.push_str("<TS>");
                    i = end;
                    continue;
                }
            }
        }
        let character = input[i..].chars().next().expect("UTF-8 boundary");
        out.push(character);
        i += character.len_utf8();
    }
    out
}

fn looks_like_iso(input: &str) -> bool {
    let bytes = input.as_bytes();
    if bytes.len() < 19 {
        return false;
    }
    bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[13] == b':'
        && bytes[16] == b':'
        && bytes[0..4].iter().all(|b| b.is_ascii_digit())
        && bytes[5..7].iter().all(|b| b.is_ascii_digit())
        && bytes[8..10].iter().all(|b| b.is_ascii_digit())
        && bytes[11..13].iter().all(|b| b.is_ascii_digit())
        && bytes[14..16].iter().all(|b| b.is_ascii_digit())
        && bytes[17..19].iter().all(|b| b.is_ascii_digit())
}

fn replace_slash_timestamps(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if looks_like_slash_ts(&input[i..]) {
            let prev_word = i > 0 && is_word_byte(bytes[i - 1]);
            let next = i + 19;
            let next_word = next < bytes.len() && is_word_byte(bytes[next]);
            if !prev_word && !next_word {
                out.push_str("<TS>");
                i = next;
                continue;
            }
        }
        let character = input[i..].chars().next().expect("UTF-8 boundary");
        out.push(character);
        i += character.len_utf8();
    }
    out
}

fn looks_like_slash_ts(input: &str) -> bool {
    let bytes = input.as_bytes();
    if bytes.len() < 19 {
        return false;
    }
    bytes[4] == b'/'
        && bytes[7] == b'/'
        && bytes[10] == b' '
        && bytes[13] == b':'
        && bytes[16] == b':'
        && bytes[0..4].iter().all(|b| b.is_ascii_digit())
        && bytes[5..7].iter().all(|b| b.is_ascii_digit())
        && bytes[8..10].iter().all(|b| b.is_ascii_digit())
        && bytes[11..13].iter().all(|b| b.is_ascii_digit())
        && bytes[14..16].iter().all(|b| b.is_ascii_digit())
        && bytes[17..19].iter().all(|b| b.is_ascii_digit())
}

fn replace_git_show_dates(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut output = String::with_capacity(input.len());
    let mut index = 0;
    while index < bytes.len() {
        if let Some(end) = git_show_date_end(bytes, index) {
            output.push_str("<TS>");
            index = end;
        } else {
            let character = input[index..].chars().next().expect("valid UTF-8 boundary");
            output.push(character);
            index += character.len_utf8();
        }
    }
    output
}

fn git_show_date_end(bytes: &[u8], start: usize) -> Option<usize> {
    const WEEKDAYS: [&[u8]; 7] = [b"Sun", b"Mon", b"Tue", b"Wed", b"Thu", b"Fri", b"Sat"];
    let weekday = bytes.get(start..start.checked_add(3)?)?;
    if !WEEKDAYS.contains(&weekday) || bytes.get(start + 3) != Some(&b' ') {
        return None;
    }

    let mut index = start + 4;
    let month = bytes.get(index..index.checked_add(3)?)?;
    if !month
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
    {
        return None;
    }
    index += 3;
    if !take_byte(bytes, &mut index, b' ') {
        return None;
    }
    while bytes.get(index) == Some(&b' ') {
        index += 1;
    }
    let day_start = index;
    while index - day_start < 2 && bytes.get(index).is_some_and(u8::is_ascii_digit) {
        index += 1;
    }
    if index == day_start
        || !take_byte(bytes, &mut index, b' ')
        || !take_digits(bytes, &mut index, 2)
        || !take_byte(bytes, &mut index, b':')
        || !take_digits(bytes, &mut index, 2)
        || !take_byte(bytes, &mut index, b':')
        || !take_digits(bytes, &mut index, 2)
        || !take_byte(bytes, &mut index, b' ')
        || !take_digits(bytes, &mut index, 4)
        || !take_byte(bytes, &mut index, b' ')
    {
        return None;
    }
    if !matches!(bytes.get(index), Some(b'+') | Some(b'-')) {
        return None;
    }
    index += 1;
    take_digits(bytes, &mut index, 4).then_some(index)
}

fn take_byte(bytes: &[u8], index: &mut usize, expected: u8) -> bool {
    if bytes.get(*index) != Some(&expected) {
        return false;
    }
    *index += 1;
    true
}

fn take_digits(bytes: &[u8], index: &mut usize, count: usize) -> bool {
    let Some(end) = index.checked_add(count) else {
        return false;
    };
    if !bytes
        .get(*index..end)
        .is_some_and(|digits| digits.iter().all(u8::is_ascii_digit))
    {
        return false;
    }
    *index = end;
    true
}

fn replace_quoted_cl(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let start = i + 1;
            let mut j = start;
            while j < bytes.len() && bytes[j].is_ascii_hexdigit() {
                j += 1;
            }
            let hex_len = j - start;
            if (4..=12).contains(&hex_len) && j < bytes.len() && bytes[j] == b'.' {
                let mut k = j + 1;
                while k < bytes.len() && bytes[k].is_ascii_digit() {
                    k += 1;
                }
                if k > j + 1 && k < bytes.len() && bytes[k] == b'"' {
                    out.push_str("\"<CL>\"");
                    i = k + 1;
                    continue;
                }
            }
        }
        let character = input[i..].chars().next().expect("UTF-8 boundary");
        out.push(character);
        i += character.len_utf8();
    }
    out
}

fn replace_change_cls(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let lower = input.to_ascii_lowercase();
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &lower[i..];
        if rest.starts_with("change ") {
            let prefix_len = "change ".len();
            out.push_str(&input[i..i + prefix_len]);
            i += prefix_len;
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                i += 1;
            }
            let hex_len = i - start;
            if (4..=12).contains(&hex_len) && i < bytes.len() && bytes[i] == b'.' {
                let mut k = i + 1;
                while k < bytes.len() && bytes[k].is_ascii_digit() {
                    k += 1;
                }
                if k > i + 1 {
                    out.push_str("<CL>");
                    out.push_str(&input[i..k]);
                    i = k;
                    continue;
                }
            }
            out.push_str(&input[start..i]);
            continue;
        }
        let character = input[i..].chars().next().expect("UTF-8 boundary");
        out.push(character);
        i += character.len_utf8();
    }
    out
}

fn replace_node_version(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find("Node ") {
        out.push_str(&rest[..idx]);
        let after = &rest[idx + 5..];
        let mut i = 0;
        let bytes = after.as_bytes();
        let mut parts = 0;
        while i < bytes.len() && parts < 3 {
            if parts > 0 {
                if bytes[i] != b'.' {
                    break;
                }
                i += 1;
            }
            if !bytes.get(i).is_some_and(|b| b.is_ascii_digit()) {
                break;
            }
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            parts += 1;
        }
        if parts == 3 {
            out.push_str("Node <VER>");
            rest = &after[i..];
            continue;
        }
        out.push_str("Node ");
        rest = after;
    }
    out.push_str(rest);
    out
}

fn normalize(input: &str, cwd: &str, home: &str) -> String {
    let mut out = input.to_owned();
    let canonical_str = |raw: &str| -> Option<String> {
        let canonical = fs::canonicalize(raw).ok()?;
        let text = canonical.to_string_lossy();
        let stripped = text
            .strip_prefix(r"\\?\UNC\")
            .map(|unc| format!(r"\\{unc}"))
            .or_else(|| text.strip_prefix(r"\\?\").map(str::to_owned))
            .unwrap_or_else(|| text.into_owned());
        (stripped != raw).then_some(stripped)
    };
    let mut replacements: Vec<(String, &str)> = Vec::new();
    for (raw, token) in [(home, "<HOME>"), (cwd, "<CWD>")] {
        if let Some(canonical) = canonical_str(raw) {
            replacements.push((canonical, token));
        }
        replacements.push((raw.to_owned(), token));
    }
    for (path, token) in &replacements {
        out = replace_all(&out, path, token);
        out = replace_all(&out, &path.replace('\\', "/"), token);
        out = replace_all(&out, &path.replace('\\', "\\\\"), token);
    }
    out = replace_path_token(&out, "<CWD>");
    out = replace_path_token(&out, "<HOME>");
    let basename = Path::new(cwd)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    out = replace_all(
        &out,
        &format!("\"name\":\"{basename}\""),
        "\"name\":\"<CWD_BASENAME>\"",
    );
    let user = current_user();
    if !user.is_empty() {
        out = replace_all(&out, &format!("\"user\":\"{user}\""), "\"user\":\"<USER>\"");
        out = replace_prefix_line(&out, "User:", "User: <USER>");
    }
    let host = current_host();
    if !host.is_empty() {
        out = replace_all(&out, &format!("\"host\":\"{host}\""), "\"host\":\"<HOST>\"");
        out = replace_prefix_line(&out, "Host:", "Host: <HOST>");
    }
    out = replace_prefix_line(&out, "Server date:", "Server date: <TS>");
    out = replace_quoted_field(&out, "serverDate", "\"serverDate\":\"<TS>\"");
    out = replace_digits_after(&out, "\"timingMs\":", "\"timingMs\":<MS>");
    out = replace_shelf_ids(&out);
    out = replace_quoted_field(&out, "cliVersion", "\"cliVersion\":\"<VER>\"");
    out = replace_node_version(&out);
    out = replace_quoted_field(&out, "snapshotToken", "\"snapshotToken\":\"<TOKEN>\"");
    out = replace_quoted_field(&out, "sodaStateToken", "\"sodaStateToken\":\"<TOKEN>\"");
    out = replace_change_cls(&out);
    out = replace_quoted_cl(&out);
    out = replace_uuids(&out);
    out = replace_hex_runs(&out, 40, 40, "<SHA40>");
    out = replace_hex_runs(&out, 12, 12, "<SHA12>");
    out = replace_hex_runs(&out, 7, 11, "<SHA>");
    out = replace_iso_timestamps(&out);
    out = replace_slash_timestamps(&out);
    out = replace_git_show_dates(&out);
    out = out.replace("\r\n", "\n");
    out
}

fn json_for_compare(normalized: &str) -> Option<Value> {
    serde_json::from_str(&normalized.replace("<MS>", "0")).ok()
}

fn assert_stream(name: &str, label: &str, actual: &str, expected: &str) {
    let actual = native_cli::normalize_version_banners(actual);
    let expected = native_cli::normalize_version_banners(&native_cli::expected(expected));
    match (json_for_compare(&actual), json_for_compare(&expected)) {
        (Some(actual_json), Some(expected_json)) => {
            assert_eq!(
                actual_json, expected_json,
                "{label} JSON mismatch for {name}\nactual: {actual}\nexpected: {expected}"
            );
        }
        _ => {
            assert_eq!(actual, expected, "{label} mismatch for {name}");
        }
    }
}

fn normalized_marker_label(line: &str, fence: &str) -> String {
    let label = line
        .strip_prefix(fence)
        .expect("conflict marker must start with its fence");
    let normalized = label.replace('\\', "/");
    if let Some((parent, side)) = normalized.rsplit_once('/') {
        if parent
            .rsplit('/')
            .next()
            .is_some_and(|directory| directory.starts_with("sd-carry-"))
        {
            return side.to_owned();
        }
    }
    label.to_owned()
}

#[test]
fn quality_normalize_preserves_unicode() {
    let input = "naïve 雪 مرحبا 550e8400-e29b-41d4-a716-446655440000 2026-11-12T12:34:56.123Z";
    let normalized = normalize(input, "/tmp/soda-cwd", "/tmp/soda-home");
    assert!(normalized.contains("naïve"));
    assert!(normalized.contains("雪"));
    assert!(normalized.contains("مرحبا"));
    assert!(normalized.contains("<UUID>"));
    assert!(normalized.contains("<TS>"));
    assert_eq!(
        normalize(&normalized, "/tmp/soda-cwd", "/tmp/soda-home"),
        normalized
    );
}

#[test]
fn marker_label_normalization_preserves_only_reference_side_names() {
    assert_eq!(
        normalized_marker_label("<<<<<<< /tmp/sd-carry-random/ours", "<<<<<<< "),
        "ours"
    );
    assert_eq!(
        normalized_marker_label(r">>>>>>> C:\Temp\sd-carry-random\theirs", ">>>>>>> "),
        "theirs"
    );
    assert_eq!(
        normalized_marker_label("<<<<<<< notes/ours", "<<<<<<< "),
        "notes/ours"
    );
    assert_eq!(
        normalized_marker_label(r"<<<<<<< notes\ours", "<<<<<<< "),
        r"notes\ours"
    );
}

fn assert_scenario(name: &str, repo: &GoldenRepo, result: &RunResult) {
    let dir = corpus_dir(name);
    let expected_stdout_path = dir.join("stdout.txt");
    assert!(
        expected_stdout_path.is_file(),
        "no golden captured at {}",
        expected_stdout_path.display()
    );
    let cwd = repo.cwd.to_string_lossy().into_owned();
    let home = repo.home.to_string_lossy().into_owned();
    let actual_stdout = normalize(&result.stdout, &cwd, &home);
    let expected_stdout = normalize(
        &fs::read_to_string(&expected_stdout_path).expect("read golden stdout"),
        &cwd,
        &home,
    );
    assert_stream(name, "stdout", &actual_stdout, &expected_stdout);

    let expected_stderr_path = dir.join("stderr.txt");
    if expected_stderr_path.is_file() {
        let actual_stderr = normalize(&result.stderr, &cwd, &home);
        let expected_stderr = normalize(
            &fs::read_to_string(&expected_stderr_path).expect("read golden stderr"),
            &cwd,
            &home,
        );
        assert_stream(name, "stderr", &actual_stderr, &expected_stderr);
    }

    let expected_exit_path = dir.join("exit-code.txt");
    if expected_exit_path.is_file() {
        let expected_exit: i32 = fs::read_to_string(&expected_exit_path)
            .expect("read golden exit")
            .trim()
            .parse()
            .expect("golden exit code");
        assert_eq!(
            result.status, expected_exit,
            "exit code mismatch for {name}"
        );
    } else {
        assert_eq!(
            result.status, 0,
            "unexpected non-zero exit {} for {name}",
            result.status
        );
    }
}

fn require_ok(result: RunResult, label: &str) -> RunResult {
    assert_eq!(
        result.status, 0,
        "{label} failed\nstdout:\n{}\nstderr:\n{}",
        result.stdout, result.stderr
    );
    result
}

fn json_data0_string(stdout: &str, field: &str) -> String {
    let value: Value = serde_json::from_str(stdout)
        .unwrap_or_else(|err| panic!("parse golden command JSON: {err}\n{stdout}"));
    value["data"][0][field]
        .as_str()
        .unwrap_or_else(|| panic!("missing JSON field {field} in {stdout}"))
        .to_owned()
}

fn make_conflict(repo: &GoldenRepo) {
    require_ok(
        repo.run_sd(&["stream", "create", "feature-x"]),
        "stream create feature-x",
    );
    require_ok(
        repo.open("edit", &["base.txt"], None, Some("L1\nSTREAM\n")),
        "open base.txt",
    );
    require_ok(
        repo.run_sd(&["submit", "-d", "stream edit"]),
        "submit stream edit",
    );
    require_ok(
        repo.run_sd(&["stream", "switch", "default"]),
        "stream switch default",
    );
    require_ok(
        repo.open("edit", &["conf.txt"], None, Some("BASE-CHANGED\n")),
        "open conf.txt",
    );
    require_ok(
        repo.run_sd(&["submit", "-d", "main edit"]),
        "submit main edit",
    );
    require_ok(
        repo.run_sd(&["stream", "switch", "feature-x"]),
        "stream switch feature-x",
    );
    repo.write_file("conf.txt", "PENDING\n");
    require_ok(repo.run_sd(&["pull"]), "pull conflict");
}

fn divergent_streams(repo: &GoldenRepo) {
    require_ok(
        repo.run_sd(&["stream", "create", "feature-a"]),
        "stream create feature-a",
    );
    require_ok(
        repo.open("edit", &["conf.txt"], None, Some("AAA\n")),
        "open conf.txt on feature-a",
    );
    require_ok(repo.run_sd(&["submit", "-d", "a edit"]), "submit a edit");
    require_ok(
        repo.run_sd(&["stream", "switch", "default"]),
        "stream switch default",
    );
    require_ok(
        repo.run_sd(&["stream", "create", "feature-b"]),
        "stream create feature-b",
    );
    require_ok(
        repo.open("edit", &["conf.txt"], None, Some("BBB\n")),
        "open conf.txt on feature-b",
    );
    assert_eq!(repo.run_sd(&["submit", "-d", "b edit"]).status, 0);
}

fn execute_named(name: &str) {
    match name {
        "opened-empty" => {
            let repo = GoldenRepo::new(&[("a.txt", "a\n", "first")], true);
            let result = repo.run_sd(&["opened"]);
            assert_scenario(name, &repo, &result);
        }
        "opened-one-edit" => {
            let repo = GoldenRepo::new(&[("a.txt", "a\n", "first")], true);
            repo.write_file("a.txt", "a edited\n");
            let result = repo.run_sd(&["opened"]);
            assert_scenario(name, &repo, &result);
        }
        "status-clean" => {
            let repo = GoldenRepo::new(&[("a.txt", "a\n", "first")], true);
            assert_eq!(repo.run_sd(&["init"]).status, 0);
            let result = repo.run_sd(&["status"]);
            assert_scenario(name, &repo, &result);
        }
        "status-one-edit" => {
            let repo = GoldenRepo::new(&[("a.txt", "a\n", "first")], true);
            assert_eq!(repo.run_sd(&["init"]).status, 0);
            repo.write_file("a.txt", "a edited\n");
            let result = repo.run_sd(&["status"]);
            assert_scenario(name, &repo, &result);
        }
        "status-uninitialized" => {
            let repo = GoldenRepo::new(&[("a.txt", "a\n", "first")], false);
            repo.write_file("a.txt", "a edited\n");
            let result = repo.run_sd(&["status"]);
            assert_scenario(name, &repo, &result);
        }
        "print-head" => {
            let repo = GoldenRepo::new(&[("a.txt", "line1\nline2\n", "first")], true);
            let result = repo.run_sd(&["print", "a.txt"]);
            assert_scenario(name, &repo, &result);
        }
        "help-bare" => {
            let repo = GoldenRepo::empty();
            let result = repo.run_sd(&["help"]);
            assert_scenario(name, &repo, &result);
        }
        "help-pack" => {
            let repo = GoldenRepo::empty();
            let result = repo.run_sd(&["help", "pack"]);
            assert_scenario(name, &repo, &result);
        }
        "help-apply" => {
            let repo = GoldenRepo::empty();
            let result = repo.run_sd(&["help", "apply"]);
            assert_scenario(name, &repo, &result);
        }
        "help-history" => {
            let repo = GoldenRepo::empty();
            let result = repo.run_sd(&["help", "history"]);
            assert_scenario(name, &repo, &result);
        }
        "help-journal" => {
            let repo = GoldenRepo::empty();
            let result = repo.run_sd(&["help", "journal"]);
            assert_scenario(name, &repo, &result);
        }
        "help-undo" => {
            let repo = GoldenRepo::empty();
            let result = repo.run_sd(&["help", "undo"]);
            assert_scenario(name, &repo, &result);
        }
        "help-redo" => {
            let repo = GoldenRepo::empty();
            let result = repo.run_sd(&["help", "redo"]);
            assert_scenario(name, &repo, &result);
        }
        "help-assign" => {
            let repo = GoldenRepo::empty();
            let result = repo.run_sd(&["help", "assign"]);
            assert_scenario(name, &repo, &result);
        }
        "help-label" => {
            let repo = GoldenRepo::empty();
            let result = repo.run_sd(&["help", "label"]);
            assert_scenario(name, &repo, &result);
        }
        "help-labels" => {
            let repo = GoldenRepo::empty();
            let result = repo.run_sd(&["help", "labels"]);
            assert_scenario(name, &repo, &result);
        }
        "help-opened" => {
            let repo = GoldenRepo::empty();
            let result = repo.run_sd(&["help", "opened"]);
            assert_scenario(name, &repo, &result);
        }
        "help-change" => {
            let repo = GoldenRepo::empty();
            let result = repo.run_sd(&["help", "change"]);
            assert_scenario(name, &repo, &result);
        }
        "help-submit" => {
            let repo = GoldenRepo::empty();
            let result = repo.run_sd(&["help", "submit"]);
            assert_scenario(name, &repo, &result);
        }
        "files-glob" => {
            let repo = GoldenRepo::new(
                &[
                    ("src/foo.ts", "x\n", "c1"),
                    ("src/bar.ts", "y\n", "c2"),
                    ("README.md", "z\n", "c3"),
                ],
                true,
            );
            let result = repo.run_sd(&["files", "src/..."]);
            assert_scenario(name, &repo, &result);
        }
        "label-create" => {
            let repo = GoldenRepo::new(&[("a.txt", "a\n", "first")], true);
            let result = repo.run_sd(&["label", "release-1"]);
            assert_scenario(name, &repo, &result);
        }
        "labels-list" => {
            let repo = GoldenRepo::new(&[("a.txt", "a\n", "first")], true);
            assert_eq!(repo.run_sd(&["label", "release-1"]).status, 0);
            let result = repo.run_sd(&["labels"]);
            assert_scenario(name, &repo, &result);
        }
        "stream-list" => {
            let repo = GoldenRepo::new(&[("a.txt", "a\n", "first")], true);
            assert_eq!(repo.run_sd(&["stream", "create", "feature-x"]).status, 0);
            let result = repo.run_sd(&["stream"]);
            assert_scenario(name, &repo, &result);
        }
        "filelog-two-commits" => {
            let repo = GoldenRepo::new(
                &[("a.txt", "v1\n", "first"), ("a.txt", "v2\n", "second")],
                true,
            );
            let result = repo.run_sd(&["filelog", "a.txt"]);
            assert_scenario(name, &repo, &result);
        }
        "describe-head" => {
            let repo = GoldenRepo::new(
                &[
                    ("a.txt", "one\ntwo\nthree\n", "first"),
                    ("a.txt", "one\nTWO\nthree\n", "second commit message"),
                ],
                true,
            );
            let result = repo.run_sd(&["describe", "HEAD"]);
            assert_scenario(name, &repo, &result);
        }
        "materialize-default" => {
            let repo = GoldenRepo::new(&[("a.txt", "one\ntwo\n", "first")], true);
            assert_eq!(
                repo.open("edit", &["a.txt"], None, Some("one\nTWO\n"))
                    .status,
                0
            );
            let result = repo.run_sd(&["materialize", "a.txt", "-c", "default"]);
            assert_scenario(name, &repo, &result);
        }
        "chunks-split" => {
            let repo = GoldenRepo::new(&[("f.txt", "1\n2\n3\n4\n5\n", "first")], true);
            repo.write_file("f.txt", "1\nB\n3\nD\n5\n");
            assert_eq!(repo.run_sd(&["change", "fix"]).status, 0);
            assert_eq!(repo.run_sd(&["chunk", "-c", "fix", "f.txt:2-2"]).status, 0);
            let result = repo.run_sd(&["chunks", "f.txt"]);
            assert_scenario(name, &repo, &result);
        }
        "config-list" => {
            let repo = GoldenRepo::new(&[("a.txt", "a\n", "first")], true);
            assert_eq!(
                repo.run_sd(&["config", "set", "pack.client", "SODA-CLIENT"])
                    .status,
                0
            );
            let result = repo.run_sd(&["config", "list"]);
            assert_scenario(name, &repo, &result);
        }
        "config-get" => {
            let repo = GoldenRepo::new(&[("a.txt", "a\n", "first")], true);
            assert_eq!(
                repo.run_sd(&["config", "set", "pack.client", "SODA-CLIENT"])
                    .status,
                0
            );
            let result = repo.run_sd(&["config", "get", "pack.client", "-g"]);
            assert_scenario(name, &repo, &result);
        }
        "change-create" => {
            let repo = GoldenRepo::new(&[("a.txt", "a\n", "first")], true);
            let result = repo.run_sd(&["change", "fix-auth"]);
            assert_scenario(name, &repo, &result);
        }
        "assign-to-cl" => {
            let repo = GoldenRepo::new(&[("a.txt", "a\n", "first")], true);
            repo.write_file("a.txt", "a edited\n");
            assert_eq!(repo.run_sd(&["change", "fix-auth"]).status, 0);
            let result = repo.run_sd(&["assign", "-c", "fix-auth", "a.txt"]);
            assert_scenario(name, &repo, &result);
        }
        "revert-one" => {
            let repo = GoldenRepo::new(&[("a.txt", "a\n", "first")], true);
            assert_eq!(
                repo.open("edit", &["a.txt"], None, Some("a edited\n"))
                    .status,
                0
            );
            let result = repo.run_sd(&["revert", "a.txt"]);
            assert_scenario(name, &repo, &result);
        }
        "chunk-assign" => {
            let repo = GoldenRepo::new(&[("f.txt", "1\n2\n3\n", "first")], true);
            repo.write_file("f.txt", "1\nB\n3\n");
            assert_eq!(repo.run_sd(&["change", "fix"]).status, 0);
            let result = repo.run_sd(&["chunk", "-c", "fix", "f.txt:2-2"]);
            assert_scenario(name, &repo, &result);
        }
        "diff-one" => {
            let repo = GoldenRepo::new(&[("a.txt", "one\ntwo\nthree\n", "first")], true);
            assert_eq!(
                repo.open("edit", &["a.txt"], None, Some("one\nTWO\nthree\n"))
                    .status,
                0
            );
            let result = repo.run_sd(&["diff", "a.txt"]);
            assert_scenario(name, &repo, &result);
        }
        "shelf-save-cl" => {
            let repo = GoldenRepo::new(&[("a.txt", "a\n", "first")], true);
            let cl = repo.new_cl("to-shelve");
            assert_eq!(
                repo.open("edit", &["a.txt"], Some(&cl), Some("shelved\n"))
                    .status,
                0
            );
            let result = repo.run_sd(&["shelf", "save", &cl]);
            assert_scenario(name, &repo, &result);
        }
        "shelf-restore-cl" => {
            let repo = GoldenRepo::new(&[("a.txt", "a\n", "first")], true);
            let cl = repo.new_cl("to-shelve");
            assert_eq!(
                repo.open("edit", &["a.txt"], Some(&cl), Some("shelved\n"))
                    .status,
                0
            );
            let saved = repo.run_sd(&["shelf", "save", &cl]);
            assert_eq!(saved.status, 0, "shelf save failed: {}", saved.stdout);
            let shelf_id = json_data0_string(&saved.stdout, "id");
            let _ = repo.run_sd(&["revert", "a.txt"]);
            repo.checkout_head_path("a.txt");
            let result = repo.run_sd(&["shelf", "restore", &shelf_id]);
            assert_scenario(name, &repo, &result);
        }
        "submit-default" => {
            let repo = GoldenRepo::new(&[("a.txt", "a\n", "first")], true);
            assert_eq!(
                repo.open("edit", &["a.txt"], None, Some("a edited\n"))
                    .status,
                0
            );
            let result = repo.run_sd(&["submit", "-d", "edit a"]);
            assert_scenario(name, &repo, &result);
        }
        "revert-submitted" => {
            let repo = GoldenRepo::new(&[("a.txt", "v1\n", "first")], true);
            assert_eq!(repo.open("edit", &["a.txt"], None, Some("v2\n")).status, 0);
            let sub = repo.run_sd(&["submit", "-d", "second"]);
            assert_eq!(sub.status, 0, "submit failed: {}", sub.stdout);
            let sha = json_data0_string(&sub.stdout, "submittedChange");
            let result = repo.run_sd(&["revert", &sha]);
            assert_scenario(name, &repo, &result);
        }
        "pack-cl" => {
            let repo = GoldenRepo::new(&[("a.txt", "a\n", "first")], true);
            assert_eq!(
                repo.open("edit", &["a.txt"], None, Some("a edited\n"))
                    .status,
                0
            );
            let dpk = repo.abs("pack.dpk");
            let result = repo.run_sd(&["pack", "default", "-o", &dpk]);
            assert_scenario(name, &repo, &result);
        }
        "apply-dpk" => {
            let repo = GoldenRepo::new(&[("a.txt", "a\n", "first")], true);
            assert_eq!(
                repo.open("edit", &["a.txt"], None, Some("a edited\n"))
                    .status,
                0
            );
            let dpk = repo.abs("pack.dpk");
            assert_eq!(repo.run_sd(&["pack", "default", "-o", &dpk]).status, 0);
            assert_eq!(repo.run_sd(&["revert", "a.txt"]).status, 0);
            repo.checkout_head_path("a.txt");
            let result = repo.run_sd(&["apply", &dpk]);
            assert_scenario(name, &repo, &result);
        }
        "rewind-preview" => {
            let repo = GoldenRepo::new(&[("a.txt", "base\n", "first")], true);
            assert_eq!(
                repo.open("edit", &["a.txt"], None, Some("target\n")).status,
                0
            );
            let sub = repo.run_sd(&["submit", "-d", "target"]);
            assert_eq!(sub.status, 0, "submit failed: {}", sub.stdout);
            let sha = json_data0_string(&sub.stdout, "submittedChange");
            assert_eq!(repo.open("edit", &["a.txt"], None, Some("tip\n")).status, 0);
            assert_eq!(repo.run_sd(&["submit", "-d", "tip"]).status, 0);
            let spec = format!("a.txt@{sha}");
            let result = repo.run_sd(&["rewind", &spec, "-n"]);
            assert_scenario(name, &repo, &result);
        }
        "conflicts-list" => {
            let repo = GoldenRepo::new(
                &[("base.txt", "L1\n", "c1"), ("conf.txt", "orig\n", "c2")],
                true,
            );
            make_conflict(&repo);
            let result = repo.run_sd(&["conflicts"]);
            assert_scenario(name, &repo, &result);
            let head = repo.rev_parse("HEAD");
            let stream_head = repo.rev_parse("refs/sd/streams/feature-x");
            assert_eq!(
                head, stream_head,
                "rebased HEAD must match the named stream reference"
            );
            let conflict = fs::read_to_string(repo.cwd.join("conf.txt"))
                .expect("read materialized carried conflict");
            let lines = conflict.lines().collect::<Vec<_>>();
            assert_eq!(
                lines.len(),
                5,
                "carried conflict must use the reference's two-way marker layout: {conflict:?}"
            );
            assert!(lines[0].starts_with("<<<<<<< "));
            assert_eq!(normalized_marker_label(lines[0], "<<<<<<< "), "ours");
            assert_eq!(lines[1], "PENDING");
            assert_eq!(lines[2], "=======");
            assert_eq!(lines[3], "BASE-CHANGED");
            assert!(lines[4].starts_with(">>>>>>> "));
            assert_eq!(normalized_marker_label(lines[4], ">>>>>>> "), "theirs");
        }
        "conflicts-chunks" => {
            let repo = GoldenRepo::new(
                &[("base.txt", "L1\n", "c1"), ("conf.txt", "orig\n", "c2")],
                true,
            );
            make_conflict(&repo);
            let result = repo.run_sd(&["conflicts", "-c"]);
            assert_scenario(name, &repo, &result);
        }
        "merge-conflict" => {
            let repo = GoldenRepo::new(
                &[("base.txt", "L1\n", "c1"), ("conf.txt", "orig\n", "c2")],
                true,
            );
            divergent_streams(&repo);
            let result = repo.run_sd(&["merge", "feature-a"]);
            assert_scenario(name, &repo, &result);
        }
        "resolve-conflict" => {
            let repo = GoldenRepo::new(
                &[("base.txt", "L1\n", "c1"), ("conf.txt", "orig\n", "c2")],
                true,
            );
            make_conflict(&repo);
            repo.write_file("conf.txt", "RESOLVED\n");
            let result = repo.run_sd(&["resolve", "conf.txt"]);
            assert_scenario(name, &repo, &result);
        }
        "vdiff-html" => {
            let repo = GoldenRepo::new(&[("a.txt", "one\ntwo\nthree\n", "first")], true);
            assert_eq!(
                repo.open("edit", &["a.txt"], None, Some("one\nTWO\nthree\n"))
                    .status,
                0
            );
            let html = repo.abs("vdiff.html");
            let result = repo.run_sd(&["vdiff", "-o", &html]);
            assert_scenario(name, &repo, &result);
            let document = fs::read_to_string(&html).expect("read vdiff HTML artifact");
            assert!(
                document.starts_with("<!doctype html>"),
                "vdiff artifact must be a static HTML document"
            );
            assert!(
                document.contains("TWO"),
                "vdiff artifact must contain the changed worktree text"
            );
        }
        "schema-summary" => {
            let repo = GoldenRepo::empty();
            let result = repo.run_sd(&["schema", "-s"]);
            assert_scenario(name, &repo, &result);
        }
        "schema-doctor" => {
            let repo = GoldenRepo::empty();
            let result = repo.run_sd(&["schema", "doctor"]);
            assert_scenario(name, &repo, &result);
        }
        "push-preview" => {
            let repo = GoldenRepo::new(
                &[
                    (".gitignore", "/remote.git\n", "ignore remote"),
                    ("a.txt", "a\n", "first"),
                ],
                true,
            );
            repo.with_origin();
            assert_eq!(
                repo.open("edit", &["a.txt"], None, Some("a edited\n"))
                    .status,
                0
            );
            assert_eq!(repo.run_sd(&["submit", "-d", "local work"]).status, 0);
            let result = repo.run_sd(&["push", "-n"]);
            assert_scenario(name, &repo, &result);
        }
        "pull-preview" => {
            let repo = GoldenRepo::new(
                &[
                    (".gitignore", "/remote.git\n", "ignore remote"),
                    ("a.txt", "a\n", "first"),
                ],
                true,
            );
            repo.with_origin();
            let result = repo.run_sd(&["pull", "-n"]);
            assert_scenario(name, &repo, &result);
        }
        "sync-preview" => {
            let repo = GoldenRepo::new(
                &[
                    (".gitignore", "/remote.git\n", "ignore remote"),
                    ("a.txt", "a\n", "first"),
                ],
                true,
            );
            repo.with_origin();
            assert_eq!(
                repo.open("edit", &["a.txt"], None, Some("a edited\n"))
                    .status,
                0
            );
            assert_eq!(repo.run_sd(&["submit", "-d", "local work"]).status, 0);
            let result = repo.run_sd(&["sync", "-n"]);
            assert_scenario(name, &repo, &result);
        }
        other => panic!("unknown golden scenario: {other}"),
    }
}

pub const CATALOG: &[&str] = &[
    "opened-empty",
    "opened-one-edit",
    "status-clean",
    "status-one-edit",
    "status-uninitialized",
    "print-head",
    "help-bare",
    "help-pack",
    "help-apply",
    "help-history",
    "help-journal",
    "help-undo",
    "help-redo",
    "help-assign",
    "help-label",
    "help-labels",
    "help-opened",
    "help-change",
    "help-submit",
    "files-glob",
    "label-create",
    "labels-list",
    "stream-list",
    "filelog-two-commits",
    "describe-head",
    "materialize-default",
    "chunks-split",
    "config-list",
    "config-get",
    "change-create",
    "assign-to-cl",
    "revert-one",
    "chunk-assign",
    "diff-one",
    "shelf-save-cl",
    "shelf-restore-cl",
    "submit-default",
    "revert-submitted",
    "pack-cl",
    "apply-dpk",
    "rewind-preview",
    "conflicts-list",
    "conflicts-chunks",
    "merge-conflict",
    "resolve-conflict",
    "vdiff-html",
    "schema-summary",
    "schema-doctor",
    "push-preview",
    "pull-preview",
    "sync-preview",
];

pub const MATCHING_CATALOG: &[&str] = &[
    "opened-empty",
    "opened-one-edit",
    "status-clean",
    "status-one-edit",
    "status-uninitialized",
    "print-head",
    "files-glob",
    "help-pack",
    "help-apply",
    "help-history",
    "help-journal",
    "help-undo",
    "help-redo",
    "help-assign",
    "help-label",
    "help-labels",
    "help-opened",
    "help-change",
    "help-submit",
    "label-create",
    "labels-list",
    "stream-list",
    "filelog-two-commits",
    "describe-head",
    "materialize-default",
    "chunks-split",
    "config-list",
    "config-get",
    "change-create",
    "assign-to-cl",
    "revert-one",
    "chunk-assign",
    "diff-one",
    "shelf-save-cl",
    "shelf-restore-cl",
    "submit-default",
    "revert-submitted",
    "pack-cl",
    "apply-dpk",
    "rewind-preview",
    "conflicts-list",
    "conflicts-chunks",
    "merge-conflict",
    "resolve-conflict",
    "schema-summary",
    "schema-doctor",
    "push-preview",
    "pull-preview",
    "sync-preview",
];

const HISTORICAL_DRIFT: &[(&str, &str)] = &[
    (
        "help-bare",
        "G11 approved static VDiff export retirement changes the advertised help surface",
    ),
    (
        "vdiff-html",
        "G11 approved static VDiff export retirement refuses before writing HTML",
    ),
];

const EXTRA_GOLDEN_DIRS: &[&str] = &[
    "branch-list",
    "changes-limit-2",
    "doctor",
    "help-reopen",
    "log-smartlog",
    "reopen-to-cl",
    "undo-submitted",
];

fn opened_file_type(opened: &Value, path: &str) -> Option<String> {
    let changelists = opened["data"]["changelists"].as_array()?;
    for changelist in changelists {
        let files = changelist["files"].as_array()?;
        for file in files {
            if file["path"] == path {
                return file["type"].as_str().map(str::to_owned);
            }
        }
    }
    None
}

pub fn assert_opened_classified_workspace_types() {
    let repo = GoldenRepo::new(&[("tracked.txt", "base\n", "first")], true);
    repo.write_file("tracked.txt", "edited\n");
    let text = repo.run_sd(&["opened"]);
    assert_eq!(text.status, 0, "opened text\n{}", text.stderr);
    let text_json: Value = serde_json::from_str(&text.stdout).expect("opened text JSON");
    assert_eq!(
        opened_file_type(&text_json, "tracked.txt").as_deref(),
        Some("text")
    );

    repo.write_bytes("data.bin", b"prefix\0suffix");
    let binary = repo.run_sd(&["opened"]);
    assert_eq!(binary.status, 0, "opened binary\n{}", binary.stderr);
    let binary_json: Value = serde_json::from_str(&binary.stdout).expect("opened binary JSON");
    assert_eq!(
        opened_file_type(&binary_json, "data.bin").as_deref(),
        Some("binary")
    );

    let deleted_repo = GoldenRepo::new(&[("gone.txt", "keep\n", "first")], true);
    fs::remove_file(deleted_repo.cwd.join("gone.txt")).expect("remove tracked file");
    let deleted = deleted_repo.run_sd(&["opened"]);
    assert_eq!(deleted.status, 0, "opened delete\n{}", deleted.stderr);
    let deleted_json: Value = serde_json::from_str(&deleted.stdout).expect("opened delete JSON");
    assert_eq!(
        opened_file_type(&deleted_json, "gone.txt").as_deref(),
        Some("")
    );
}

pub fn assert_opened_deleted_owned_edit() {
    for path in ["owned.txt", "Owned.txt"] {
        assert_opened_deleted_edit_path(path);
    }
}

fn assert_opened_deleted_edit_path(path: &str) {
    let repo = GoldenRepo::new(&[(path, "base\n", "first")], true);
    repo.write_file(path, "edited\n");
    let assigned = repo.run_sd(&["assign", "-c", "native-tooling", path]);
    assert_eq!(assigned.status, 0, "assign owned edit\n{}", assigned.stdout);
    let before = repo.run_sd(&["opened", "-c", "native-tooling"]);
    let before_payload: Value = serde_json::from_str(&before.stdout).expect("owned edit JSON");
    assert_eq!(
        before_payload["data"]["changelists"][0]["files"][0]["action"], "edit",
        "{}",
        before.stdout
    );
    fs::remove_file(repo.cwd.join(path)).expect("remove previously owned edit");
    let native_status = repo.run_git(&["status", "--porcelain"]);
    assert_eq!(native_status.stdout.trim(), format!("D {path}"));
    let status = repo.run_sd(&["status"]);
    let status_payload: Value =
        serde_json::from_str(&status.stdout).expect("owned deletion status");
    assert_eq!(
        status_payload["data"]["files"][0]["action"], "delete",
        "{}",
        status.stdout
    );
    let opened = repo.run_sd(&["opened", "-c", "native-tooling"]);
    assert_eq!(opened.status, 0, "opened owned delete\n{}", opened.stdout);
    let payload: Value = serde_json::from_str(&opened.stdout).expect("owned deletion JSON");
    let file = payload["data"]["changelists"]
        .as_array()
        .expect("changelists")
        .iter()
        .flat_map(|cl| cl["files"].as_array().expect("opened files"))
        .find(|file| file["path"] == "owned.txt")
        .expect("owned deletion record");
    let after_opened = repo.run_git(&["status", "--porcelain"]);
    assert_eq!(
        file["action"], "delete",
        "status: {}\nopened: {}\ngit after opened: {}",
        status.stdout, opened.stdout, after_opened.stdout
    );
    assert_eq!(file["type"], "text");
    assert_eq!(file["rev"], "head");
    assert_eq!(after_opened.stdout.trim(), format!("D {path}"));
    let reconciled = repo.run_sd(&["status"]);
    let reconciled_payload: Value =
        serde_json::from_str(&reconciled.stdout).expect("reconciled deletion status");
    assert_eq!(reconciled_payload["data"]["summary"]["deleted"], 1);
    assert_eq!(reconciled_payload["data"]["summary"]["staleOpened"], 0);
    let reverted = repo.run_sd(&["revert", "-c", "native-tooling", path]);
    assert_eq!(reverted.status, 0, "explicit restore\n{}", reverted.stdout);
    assert_eq!(
        fs::read(repo.cwd.join(path)).expect("restored file"),
        b"base\n"
    );
    let clean = repo.run_sd(&["status"]);
    let clean_payload: Value = serde_json::from_str(&clean.stdout).expect("restored status");
    assert_eq!(clean_payload["data"]["summary"]["clean"], true);
}

pub fn assert_opened_rename_destination() {
    let repo = GoldenRepo::new(&[("old.txt", "rename content\n", "first")], true);
    fs::rename(repo.cwd.join("old.txt"), repo.cwd.join("new.txt")).expect("rename tracked file");
    let status = repo.run_sd(&["status"]);
    assert_eq!(status.status, 0, "rename status\n{}", status.stdout);
    let status_payload: Value = serde_json::from_str(&status.stdout).expect("rename status JSON");
    assert_eq!(status_payload["data"]["files"][0]["path"], "new.txt");
    assert_eq!(status_payload["data"]["files"][0]["action"], "move");
    assert_eq!(status_payload["data"]["files"][0]["type"], "unknown");
    let opened = repo.run_sd(&["opened"]);
    assert_eq!(opened.status, 0, "opened rename\n{}", opened.stdout);
    let payload: Value = serde_json::from_str(&opened.stdout).expect("opened rename JSON");
    let file = &payload["data"]["changelists"][0]["files"][0];
    assert_eq!(file["path"], "new.txt");
    assert_eq!(file["action"], "move");
    assert_eq!(file["type"], "text");
}

pub fn assert_matching_scenario(name: &str) {
    assert!(
        MATCHING_CATALOG.contains(&name),
        "golden scenario {name} is not registered in MATCHING_CATALOG"
    );
    execute_named(name);
}

pub fn assert_catalog_inventory() {
    assert_eq!(
        HISTORICAL_DRIFT
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>(),
        ["help-bare", "vdiff-html"],
        "approved G11 retirements retain their immutable historical goldens"
    );
    assert_eq!(
        MATCHING_CATALOG.len() + HISTORICAL_DRIFT.len(),
        CATALOG.len(),
        "matching plus historical drift must cover the catalog"
    );
    for name in CATALOG {
        let matching = MATCHING_CATALOG.iter().any(|item| item == name);
        let drifted = HISTORICAL_DRIFT.iter().any(|(item, _)| item == name);
        assert!(
            matching || drifted,
            "{name} must be classified as matching or historical drift"
        );
        assert!(
            corpus_dir(name).join("stdout.txt").is_file(),
            "catalog golden stdout missing for {name}"
        );
    }
    for (name, reason) in HISTORICAL_DRIFT {
        assert!(
            !reason.is_empty(),
            "historical drift {name} needs a recorded reason"
        );
        assert!(
            corpus_dir(name).join("stdout.txt").is_file(),
            "historical drift golden stdout missing for {name}"
        );
    }
    for name in EXTRA_GOLDEN_DIRS {
        assert!(
            corpus_dir(name).join("stdout.txt").is_file(),
            "extra golden stdout missing for {name}"
        );
    }
}

#[cfg(test)]
mod live_conflict_owner_tests {
    use super::*;

    #[test]
    fn conflicts_views_follow_live_changelist_owners() {
        let repo = GoldenRepo::new(
            &[("base.txt", "L1\n", "c1"), ("conf.txt", "orig\n", "c2")],
            true,
        );
        make_conflict(&repo);
        let changelist = repo.new_cl("reassigned conflict");
        require_ok(
            repo.open(
                "edit",
                &["conf.txt"],
                Some(&changelist),
                Some("REASSIGNED\n"),
            ),
            "reassign carried conflict",
        );

        let whole = require_ok(repo.run_sd(&["conflicts"]), "conflicts");
        let whole: Value =
            serde_json::from_str(&whole.stdout).expect("parse whole-file conflicts output");

        let chunks = require_ok(repo.run_sd(&["conflicts", "-c"]), "conflicts -c");
        let chunks: Value =
            serde_json::from_str(&chunks.stdout).expect("parse chunk conflicts output");

        let actual_owners = [
            whole["data"][0]["cls"].clone(),
            chunks["data"][0]["cls"].clone(),
        ];
        let expected_owners = [
            serde_json::json!([changelist.clone()]),
            serde_json::json!([changelist]),
        ];
        assert_eq!(actual_owners, expected_owners);
    }
}

use git2::{Repository, Signature};
use serde_json::{json, Value};
use soda_rs::{render_at, CliOutput, SUCCESS_EXIT_CODE};
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;

struct SelectorFixture {
    root: PathBuf,
}

impl SelectorFixture {
    fn new(initial_files: &[(&str, &str)]) -> Self {
        let root = std::env::temp_dir().join(format!("soda-path-selectors-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).expect("create selector fixture dir");
        for (relative, content) in initial_files {
            write_file(&root, relative, content);
        }
        let repository = Repository::init(&root).expect("init git repo");
        let mut config = repository.config().expect("open git config");
        config
            .set_str("user.name", "Soda Selector Test")
            .expect("set user.name");
        config
            .set_str("user.email", "selector-test@example.invalid")
            .expect("set user.email");
        config
            .set_str("core.autocrlf", "false")
            .expect("set autocrlf");
        commit_all(&repository, initial_files, "initial commit");

        let initialized = render_at(&root, ["init"]);
        expect_ok_data(&initialized, "init");

        let profile_dir = root.join(".sd").join("test-profile");
        fs::create_dir_all(&profile_dir).expect("create profile dir");
        let cfg = json!({ "profileDir": profile_dir.to_string_lossy() });
        fs::write(
            root.join(".sd").join("config.json"),
            serde_json::to_vec(&cfg).expect("serialize config"),
        )
        .expect("write config.json");

        Self { root }
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn write(&self, relative: &str, content: &str) {
        write_file(&self.root, relative, content);
    }

    fn read(&self, relative: &str) -> String {
        fs::read_to_string(self.root.join(relative)).expect("read fixture file")
    }

    fn commit_files(&self, files: &[(&str, &str)], message: &str) {
        for (relative, content) in files {
            self.write(relative, content);
        }
        let repository = Repository::open(&self.root).expect("open git repo");
        commit_all(&repository, files, message);
    }
}

impl Drop for SelectorFixture {
    fn drop(&mut self) {
        let _ = remove_dir_best_effort(&self.root);
    }
}

fn write_file(root: &Path, relative: &str, content: &str) {
    let full = root.join(relative);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(full, content).expect("write file");
}

fn commit_all(repository: &Repository, files: &[(&str, &str)], message: &str) {
    let mut index = repository.index().expect("open index");
    for (relative, _) in files {
        index
            .add_path(Path::new(relative))
            .expect("stage fixture file");
    }
    index.write().expect("write index");
    let tree_id = index.write_tree().expect("write tree");
    let tree = repository.find_tree(tree_id).expect("find tree");
    let signature =
        Signature::now("Soda Selector Test", "selector-test@example.invalid").expect("signature");
    let parent = repository
        .head()
        .ok()
        .and_then(|head| head.peel_to_commit().ok());
    let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            message,
            &tree,
            &parents,
        )
        .expect("commit fixture");
}

fn remove_dir_best_effort(path: &Path) -> io::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    fs::remove_dir_all(path)
}

fn expect_ok_data(output: &CliOutput, label: &str) -> Value {
    assert_eq!(
        output.exit_code, SUCCESS_EXIT_CODE,
        "{label} failed (exit {}): stdout={} stderr={}",
        output.exit_code, output.stdout, output.stderr
    );
    let envelope: Value = serde_json::from_str(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "{label} produced invalid json: {error}\nstdout={}",
            output.stdout
        )
    });
    assert_eq!(
        envelope.get("ok"),
        Some(&Value::Bool(true)),
        "{label} envelope not ok: {envelope}"
    );
    envelope
        .get("data")
        .cloned()
        .unwrap_or_else(|| panic!("{label} missing data field: {envelope}"))
}

fn expect_err_contains(output: &CliOutput, label: &str, needle: &str) {
    assert_ne!(
        output.exit_code, SUCCESS_EXIT_CODE,
        "{label} unexpectedly succeeded: stdout={}",
        output.stdout
    );
    let combined = format!("{}\n{}", output.stdout, output.stderr);
    assert!(
        combined.contains(needle),
        "{label} error did not contain {needle:?}; got:\n{combined}"
    );
}

fn path_set(value: &Value, key: &str) -> BTreeSet<String> {
    let items = if let Some(array) = value.as_array() {
        array.as_slice()
    } else if let Some(array) = value.get("files").and_then(Value::as_array) {
        array.as_slice()
    } else if let Some(array) = value.get("items").and_then(Value::as_array) {
        array.as_slice()
    } else if let Some(array) = value.get("records").and_then(Value::as_array) {
        array.as_slice()
    } else {
        panic!("expected json array or files/items/records object; got: {value}");
    };
    items
        .iter()
        .filter_map(|item| {
            item.as_str()
                .map(str::to_owned)
                .or_else(|| item.get(key).and_then(Value::as_str).map(str::to_owned))
        })
        .collect()
}

fn opened_path_set(data: &Value) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let Some(changelists) = data.get("changelists").and_then(Value::as_array) {
        for cl in changelists {
            if let Some(files) = cl.get("files").and_then(Value::as_array) {
                for file in files {
                    if let Some(path) = file.get("path").and_then(Value::as_str) {
                        out.insert(path.to_owned());
                    }
                }
            }
        }
    } else if let Some(files) = data.get("files").and_then(Value::as_array) {
        for file in files {
            if let Some(path) = file.get("path").and_then(Value::as_str) {
                out.insert(path.to_owned());
            }
        }
    } else if let Some(array) = data.as_array() {
        for item in array {
            if let Some(path) = item.get("path").and_then(Value::as_str) {
                out.insert(path.to_owned());
            }
        }
    } else {
        panic!("unexpected opened data shape: {data}");
    }
    out
}

fn set_of(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn assign_path_selectors_distinguish_single_dir_star_recursive_ellipsis_subdir_and_bare_dir() {
    let fixture = SelectorFixture::new(&[
        ("foo/a.txt", "a1\n"),
        ("foo/b.txt", "b1\n"),
        ("foo/sub/c.txt", "c1\n"),
        ("bar/d.txt", "d1\n"),
        ("root.txt", "r1\n"),
    ]);

    fixture.write("foo/a.txt", "a2\n");
    fixture.write("foo/b.txt", "b2\n");
    fixture.write("foo/new.txt", "n1\n");
    fixture.write("foo/sub/c.txt", "c2\n");
    fixture.write("foo/sub/nested.txt", "ns1\n");
    fixture.write("bar/d.txt", "d2\n");
    fixture.write("root.txt", "r2\n");

    let bare_err = render_at(fixture.root(), ["assign", "-c", "bad", "foo"]);
    expect_err_contains(
        &bare_err,
        "assign bare dir",
        "a bare directory is not a selector",
    );
    expect_err_contains(&bare_err, "assign bare dir hint", "foo/...");

    let bare_slash_err = render_at(fixture.root(), ["assign", "-c", "bad", "foo/"]);
    expect_err_contains(
        &bare_slash_err,
        "assign bare dir with slash",
        "a bare directory is not a selector",
    );

    let no_match = render_at(fixture.root(), ["assign", "-c", "empty", "./bar/*.rs"]);
    expect_err_contains(&no_match, "assign no match", "no opened files match");

    // ./foo/* selects ONLY direct children of foo/, not foo/sub/*
    let direct = expect_ok_data(
        &render_at(fixture.root(), ["assign", "-c", "direct", "./foo/*"]),
        "assign ./foo/*",
    );
    assert_eq!(
        path_set(&direct, "path"),
        set_of(&["foo/a.txt", "foo/b.txt", "foo/new.txt"])
    );

    // ./foo/... selects recursively including foo/sub/*
    let tree = expect_ok_data(
        &render_at(fixture.root(), ["assign", "-c", "tree", "./foo/..."]),
        "assign ./foo/...",
    );
    assert_eq!(
        path_set(&tree, "path"),
        set_of(&[
            "foo/a.txt",
            "foo/b.txt",
            "foo/new.txt",
            "foo/sub/c.txt",
            "foo/sub/nested.txt",
        ])
    );

    // Running `sd assign -c only-bar .` inside bar/ scopes to bar/ only
    let bar_cwd = fixture.root().join("bar");
    let subdir_dot = expect_ok_data(
        &render_at(&bar_cwd, ["assign", "-c", "only-bar", "."]),
        "assign . from bar/",
    );
    assert_eq!(path_set(&subdir_dot, "path"), set_of(&["bar/d.txt"]));

    // root.txt remains in default (not touched by foo/*, foo/..., or bar .)
    let opened_default = expect_ok_data(
        &render_at(fixture.root(), ["opened", "-c", "default"]),
        "opened default",
    );
    assert_eq!(opened_path_set(&opened_default), set_of(&["root.txt"]));

    let opened_tree = expect_ok_data(
        &render_at(fixture.root(), ["opened", "-c", "tree"]),
        "opened tree",
    );
    assert_eq!(
        opened_path_set(&opened_tree),
        set_of(&[
            "foo/a.txt",
            "foo/b.txt",
            "foo/new.txt",
            "foo/sub/c.txt",
            "foo/sub/nested.txt",
        ])
    );
}

#[test]
fn opened_path_selectors_filter_by_dir_star_ellipsis_subdir_and_changelist() {
    let fixture = SelectorFixture::new(&[
        ("foo/a.txt", "a1\n"),
        ("foo/sub/c.txt", "c1\n"),
        ("bar/d.txt", "d1\n"),
    ]);

    fixture.write("foo/a.txt", "a2\n");
    fixture.write("foo/sub/c.txt", "c2\n");
    fixture.write("bar/d.txt", "d2\n");

    expect_ok_data(
        &render_at(fixture.root(), ["assign", "-c", "cl1", "./foo/..."]),
        "assign cl1",
    );
    expect_ok_data(
        &render_at(fixture.root(), ["assign", "-c", "cl2", "bar/d.txt"]),
        "assign cl2",
    );

    let by_dir = expect_ok_data(
        &render_at(fixture.root(), ["opened", "-a", "foo/"]),
        "opened foo/",
    );
    assert_eq!(
        opened_path_set(&by_dir),
        set_of(&["foo/a.txt", "foo/sub/c.txt"])
    );

    let by_star = expect_ok_data(
        &render_at(fixture.root(), ["opened", "-a", "./foo/*"]),
        "opened ./foo/*",
    );
    assert_eq!(opened_path_set(&by_star), set_of(&["foo/a.txt"]));

    let by_ellipsis = expect_ok_data(
        &render_at(fixture.root(), ["opened", "-c", "cl1", "./foo/..."]),
        "opened -c cl1 ./foo/...",
    );
    assert_eq!(
        opened_path_set(&by_ellipsis),
        set_of(&["foo/a.txt", "foo/sub/c.txt"])
    );

    let foo_cwd = fixture.root().join("foo");
    let by_subdir_dot = expect_ok_data(
        &render_at(&foo_cwd, ["opened", "-a", "."]),
        "opened -a . from foo/",
    );
    assert_eq!(
        opened_path_set(&by_subdir_dot),
        set_of(&["foo/a.txt", "foo/sub/c.txt"])
    );
}

#[test]
fn chunks_and_diff_path_selectors_match_star_ellipsis_subdir_and_reject_bare_dir() {
    let fixture = SelectorFixture::new(&[
        ("foo/a.txt", "a1\n"),
        ("foo/sub/c.txt", "c1\n"),
        ("bar/d.txt", "d1\n"),
    ]);

    fixture.write("foo/a.txt", "a2\n");
    fixture.write("foo/sub/c.txt", "c2\n");
    fixture.write("bar/d.txt", "d2\n");

    let chunks_bare = render_at(fixture.root(), ["chunks", "foo"]);
    expect_err_contains(
        &chunks_bare,
        "chunks bare dir",
        "a bare directory is not a selector",
    );

    let chunks_star = expect_ok_data(
        &render_at(fixture.root(), ["chunks", "./foo/*"]),
        "chunks ./foo/*",
    );
    assert_eq!(path_set(&chunks_star, "path"), set_of(&["foo/a.txt"]));

    let chunks_tree = expect_ok_data(
        &render_at(fixture.root(), ["chunks", "./foo/..."]),
        "chunks ./foo/...",
    );
    assert_eq!(
        path_set(&chunks_tree, "path"),
        set_of(&["foo/a.txt", "foo/sub/c.txt"])
    );

    let foo_cwd = fixture.root().join("foo");
    let chunks_subdir = expect_ok_data(&render_at(&foo_cwd, ["chunks", "."]), "chunks . from foo/");
    assert_eq!(
        path_set(&chunks_subdir, "path"),
        set_of(&["foo/a.txt", "foo/sub/c.txt"])
    );

    let diff_bare = render_at(fixture.root(), ["diff", "-v", "stat", "foo"]);
    expect_err_contains(
        &diff_bare,
        "diff bare dir",
        "a bare directory is not a selector",
    );

    let diff_star = expect_ok_data(
        &render_at(fixture.root(), ["diff", "-v", "stat", "./foo/*"]),
        "diff ./foo/*",
    );
    assert_eq!(path_set(&diff_star, "path"), set_of(&["foo/a.txt"]));

    let diff_tree = expect_ok_data(
        &render_at(fixture.root(), ["diff", "-v", "stat", "./foo/..."]),
        "diff ./foo/...",
    );
    assert_eq!(
        path_set(&diff_tree, "path"),
        set_of(&["foo/a.txt", "foo/sub/c.txt"])
    );

    let diff_multi = expect_ok_data(
        &render_at(
            fixture.root(),
            ["diff", "-v", "stat", "foo/a.txt", "bar/d.txt"],
        ),
        "diff two literals",
    );
    assert_eq!(
        path_set(&diff_multi, "path"),
        set_of(&["foo/a.txt", "bar/d.txt"])
    );

    let diff_subdir = expect_ok_data(
        &render_at(&foo_cwd, ["diff", "-v", "stat", "."]),
        "diff . from foo/",
    );
    assert_eq!(
        path_set(&diff_subdir, "path"),
        set_of(&["foo/a.txt", "foo/sub/c.txt"])
    );
}

#[test]
fn revert_path_selectors_scope_to_star_ellipsis_and_subdir_dot() {
    let fixture = SelectorFixture::new(&[
        ("foo/a.txt", "a1\n"),
        ("foo/sub/c.txt", "c1\n"),
        ("bar/d.txt", "d1\n"),
    ]);

    fixture.write("foo/a.txt", "a2\n");
    fixture.write("foo/sub/c.txt", "c2\n");
    fixture.write("bar/d.txt", "d2\n");

    let bare_err = render_at(fixture.root(), ["revert", "foo"]);
    expect_err_contains(
        &bare_err,
        "revert bare dir",
        "a bare directory is not a selector",
    );
    assert_eq!(fixture.read("foo/a.txt"), "a2\n");

    // ./foo/* reverts ONLY foo/a.txt, leaving foo/sub/c.txt and bar/d.txt edited
    let reverted_star = expect_ok_data(
        &render_at(fixture.root(), ["revert", "./foo/*"]),
        "revert ./foo/*",
    );
    assert_eq!(path_set(&reverted_star, "path"), set_of(&["foo/a.txt"]));
    assert_eq!(fixture.read("foo/a.txt"), "a1\n");
    assert_eq!(fixture.read("foo/sub/c.txt"), "c2\n");
    assert_eq!(fixture.read("bar/d.txt"), "d2\n");

    // From foo/, `sd revert .` reverts ONLY foo/sub/c.txt, NOT bar/d.txt
    let foo_cwd = fixture.root().join("foo");
    let reverted_dot = expect_ok_data(&render_at(&foo_cwd, ["revert", "."]), "revert . from foo/");
    assert_eq!(path_set(&reverted_dot, "path"), set_of(&["foo/sub/c.txt"]));
    assert_eq!(fixture.read("foo/sub/c.txt"), "c1\n");
    assert_eq!(fixture.read("bar/d.txt"), "d2\n");

    // bar/... reverts bar/d.txt
    let reverted_bar = expect_ok_data(
        &render_at(fixture.root(), ["revert", "bar/..."]),
        "revert bar/...",
    );
    assert_eq!(path_set(&reverted_bar, "path"), set_of(&["bar/d.txt"]));
    assert_eq!(fixture.read("bar/d.txt"), "d1\n");
}

#[test]
fn tracked_commands_rewind_remove_files_print_filelog_support_star_ellipsis_and_subdir() {
    let fixture = SelectorFixture::new(&[
        ("foo/a.txt", "a1\n"),
        ("foo/sub/c.txt", "c1\n"),
        ("bar/d.txt", "d1\n"),
    ]);
    fixture.commit_files(
        &[
            ("foo/a.txt", "a2\n"),
            ("foo/sub/c.txt", "c2\n"),
            ("bar/d.txt", "d2\n"),
        ],
        "second commit",
    );

    // remove -n ./foo/* selects ONLY foo/a.txt
    let remove_star = expect_ok_data(
        &render_at(fixture.root(), ["remove", "-n", "./foo/*"]),
        "remove -n ./foo/*",
    );
    assert_eq!(path_set(&remove_star, "path"), set_of(&["foo/a.txt"]));

    // remove -n ./foo/... selects foo/a.txt and foo/sub/c.txt
    let remove_tree = expect_ok_data(
        &render_at(fixture.root(), ["remove", "-n", "./foo/..."]),
        "remove -n ./foo/...",
    );
    assert_eq!(
        path_set(&remove_tree, "path"),
        set_of(&["foo/a.txt", "foo/sub/c.txt"])
    );

    // Subdir-relative wildcard for files, print, and filelog
    let foo_cwd = fixture.root().join("foo");
    let files_star = expect_ok_data(
        &render_at(&foo_cwd, ["files", "*.txt"]),
        "files *.txt from foo/",
    );
    assert_eq!(path_set(&files_star, "path"), set_of(&["foo/a.txt"]));

    let print_star = expect_ok_data(
        &render_at(&foo_cwd, ["print", "-q", "*.txt"]),
        "print -q *.txt from foo/",
    );
    assert_eq!(path_set(&print_star, "path"), set_of(&["foo/a.txt"]));

    let filelog_star = expect_ok_data(
        &render_at(&foo_cwd, ["filelog", "*.txt"]),
        "filelog *.txt from foo/",
    );
    assert_eq!(path_set(&filelog_star, "path"), set_of(&["foo/a.txt"]));

    // rewind ./foo/*@HEAD~1 rewinds ONLY foo/a.txt
    expect_ok_data(
        &render_at(fixture.root(), ["rewind", "./foo/*@HEAD~1"]),
        "rewind ./foo/*@HEAD~1",
    );
    assert_eq!(fixture.read("foo/a.txt"), "a1\n");
    assert_eq!(fixture.read("foo/sub/c.txt"), "c2\n");
    assert_eq!(fixture.read("bar/d.txt"), "d2\n");

    // rewind -f ./foo/...@HEAD~1 rewinds foo/sub/c.txt too, leaving bar/d.txt at v2
    expect_ok_data(
        &render_at(fixture.root(), ["rewind", "-f", "./foo/...@HEAD~1"]),
        "rewind -f ./foo/...@HEAD~1",
    );
    assert_eq!(fixture.read("foo/sub/c.txt"), "c1\n");
    assert_eq!(fixture.read("bar/d.txt"), "d2\n");
}

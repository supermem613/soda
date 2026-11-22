use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use git2::{Repository, Signature};
use serde_json::{json, Value};
use soda_rs::render_at;
use uuid::Uuid;

struct TestRepository {
    path: PathBuf,
}

impl TestRepository {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("soda-review-mcp-cli-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).expect("test repository directory should be created");
        let repository =
            Repository::init(&path).expect("test Git repository should be initialized");
        fs::write(path.join("README.md"), b"review mcp cli\n")
            .expect("test repository file should be written");

        let mut index = repository
            .index()
            .expect("test Git index should be readable");
        index
            .add_path(Path::new("README.md"))
            .expect("test repository file should be staged");
        let tree_id = index.write_tree().expect("test Git tree should be written");
        index.write().expect("test Git index should be persisted");
        let tree = repository
            .find_tree(tree_id)
            .expect("test Git tree should be readable");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .expect("test Git signature should be created");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "initial review mcp cli fixture",
                &tree,
                &[],
            )
            .expect("test Git initial commit should be created");

        Self { path }
    }
}

impl Drop for TestRepository {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).expect("test repository should be removed");
    }
}

#[test]
fn review_mcp_cli_initialize_uses_live_stdio() {
    let repository = TestRepository::new();
    let setup = render_at(&repository.path, ["init"]);
    assert_eq!(
        setup.exit_code, 0,
        "Soda workspace setup should succeed: {}",
        setup.stdout
    );

    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": {"name": "soda-review-mcp-cli-test", "version": "1"}
        }
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_sd"))
        .args(["review", "mcp"])
        .current_dir(&repository.path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("sd review mcp should start");
    {
        let mut stdin = child.stdin.take().expect("sd stdin should be available");
        serde_json::to_writer(&mut stdin, &request).expect("initialize request should serialize");
        stdin
            .write_all(b"\n")
            .expect("initialize request delimiter should be written");
    }
    let output = child
        .wait_with_output()
        .expect("sd review mcp should finish");
    let response: Value =
        serde_json::from_slice(&output.stdout).expect("sd stdout should contain JSON");

    assert!(
        response.get("jsonrpc") == Some(&json!("2.0"))
            && response.get("id") == Some(&json!(1))
            && response.get("result").is_some(),
        "sd review mcp must emit a JSON-RPC response"
    );
    assert_eq!(
        response["result"]["protocolVersion"],
        json!("2024-11-05"),
        "sd review mcp must return the requested protocol version"
    );
    assert_eq!(
        response["result"]["serverInfo"]["name"],
        json!("sd-review"),
        "sd review mcp must identify the sd-review server"
    );
    assert!(
        output.status.success(),
        "sd review mcp should exit successfully: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

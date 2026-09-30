use std::fs;
use std::path::Path;
use std::process::Command;

use git2::{Repository, Signature};
use soda_rs::dpk::{self, DpkAction, DpkFileType, DpkManifest, DpkRecord};
use uuid::Uuid;

#[test]
fn tdiff_non_interactive_worktree_uses_live_review_provider() {
    let root = std::env::temp_dir().join(format!("soda-tdiff-live-{}", Uuid::new_v4()));
    let result = (|| {
        fs::create_dir_all(&root).expect("create fixture directory");
        let repository = Repository::init(&root).expect("initialize git repository");
        fs::write(root.join("tracked.txt"), "before\n").expect("write committed content");
        let mut index = repository.index().expect("read index");
        index
            .add_path(Path::new("tracked.txt"))
            .expect("add fixture");
        index.write().expect("persist index");
        let tree = repository
            .find_tree(index.write_tree().expect("write tree"))
            .expect("read tree");
        let signature =
            Signature::now("Review Test", "review@example.invalid").expect("create signature");
        let head = repository
            .commit(Some("HEAD"), &signature, &signature, "before", &tree, &[])
            .expect("commit fixture");
        soda_rs::workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z")
            .expect("initialize soda workspace");
        fs::write(root.join("tracked.txt"), "after\n").expect("write worktree change");
        let output = Command::new(env!("CARGO_BIN_EXE_sd"))
            .arg("tdiff")
            .current_dir(&root)
            .output()
            .expect("run non-interactive tdiff");
        assert!(
            output.status.success(),
            "tdiff failed: {}",
            String::from_utf8_lossy(&output.stdout)
        );
        let text = String::from_utf8(output.stdout).expect("UTF-8 output");
        assert!(text.starts_with(&format!("sd tdiff\nhead {head}\n")));
        assert!(
            text.contains("> M tracked.txt [default]\n"),
            "unexpected live output: {text}"
        );
        assert!(text.contains("-before\n+after\n"));
        assert!(text.ends_with("read-only non-interactive output\n"));

        let preview = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(["tdiff", "-c", &head.to_string()])
            .current_dir(&root)
            .output()
            .expect("run commit preview");
        assert!(preview.status.success(), "commit preview failed");
        let preview_text = String::from_utf8(preview.stdout).expect("UTF-8 preview");
        assert!(preview_text.contains(&format!("> A tracked.txt [{head}]\n")));
        assert!(preview_text.contains("+before\n"));

        let positional = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(["tdiff", &head.to_string()])
            .current_dir(&root)
            .output()
            .expect("run positional commit review");
        assert!(positional.status.success(), "positional commit failed");
        assert!(String::from_utf8(positional.stdout)
            .expect("UTF-8 positional review")
            .contains(&format!("> A tracked.txt [{head}]\n")));

        let archive = DpkManifest::new(
            "soda",
            "review",
            "client",
            1_757_000_000,
            vec!["offline review".to_owned()],
            vec![DpkRecord::new(
                1,
                DpkAction::Edit,
                DpkFileType::Text,
                "//depot/tracked.txt",
                1,
                "tracked.txt",
                Some(b"before\n".to_vec()),
                Some(b"after\n".to_vec()),
                None,
            )],
        );
        dpk::write_archive(&root.join("review.dpk"), &archive).expect("write offline archive");
        let offline = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(["tdiff", "review.dpk"])
            .current_dir(&root)
            .output()
            .expect("run offline DPK review");
        assert!(
            offline.status.success(),
            "offline DPK review failed: {}",
            String::from_utf8_lossy(&offline.stdout)
        );
        let offline_text = String::from_utf8(offline.stdout).expect("UTF-8 offline review");
        assert!(offline_text.contains("> M tracked.txt [default]\n"));
        assert!(offline_text.contains("-before\n+after\n"));

        let history = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(["tdiff", "...", "-m", "1"])
            .current_dir(&root)
            .output()
            .expect("run history review");
        assert!(
            history.status.success(),
            "history review failed: {}",
            String::from_utf8_lossy(&history.stdout)
        );
        let history_text = String::from_utf8(history.stdout).expect("UTF-8 history review");
        assert!(history_text.contains(&format!("source {head} before\n")));

        let stream = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(["tdiff", "-s", "."])
            .current_dir(&root)
            .output()
            .expect("run current stream review");
        assert!(
            stream.status.success(),
            "current stream review failed: {}",
            String::from_utf8_lossy(&stream.stdout)
        );
        assert!(String::from_utf8(stream.stdout)
            .expect("UTF-8 stream review")
            .ends_with("read-only non-interactive output\n"));

        let missing_stream = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(["tdiff", "-s", "not-a-stream"])
            .current_dir(&root)
            .output()
            .expect("reject unknown stream");
        assert!(
            !missing_stream.status.success(),
            "unknown stream must not use the current stream"
        );
    })();
    fs::remove_dir_all(&root).expect("remove fixture directory");
    result
}

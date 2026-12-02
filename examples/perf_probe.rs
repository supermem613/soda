use std::path::Path;
use std::time::{Instant, UNIX_EPOCH};

use git2::build::CheckoutBuilder;
use git2::{AttrCheckFlags, Status, StatusOptions};
use soda_rs::GitRepository;

fn main() {
    let target = std::env::args().nth(1).unwrap_or_else(|| ".".to_owned());
    let root = Path::new(&target);

    if std::env::args().any(|a| a == "--checkout-selection-probe") {
        let native = git2::Repository::discover(root).expect("discover");
        let original = native.index().expect("index");
        let target_ref = native
            .find_reference("refs/remotes/origin/main")
            .expect("origin/main");
        let target_tree = target_ref.peel_to_tree().expect("target tree");

        // Build target_index via scratch + read_tree (same as materialize_checkout_locked)
        let mut target_index = git2::Index::new().unwrap();
        for e in original.iter() {
            target_index.add(&e).unwrap();
        }
        target_index.read_tree(&target_tree).unwrap();
        let total = target_index.len();

        // BEFORE: full batch selection over all entries
        let t_full = Instant::now();
        let mut selected_full = 0usize;
        {
            let mut opts = git2::build::CheckoutBuilder::new();
            opts.force()
                .disable_filters(true)
                .update_index(false)
                .refresh(false)
                .disable_pathspec_match(true)
                .dry_run_with_notifications();
            for e in target_index.iter() {
                if let Ok(p) = std::str::from_utf8(&e.path) {
                    opts.path(p);
                }
            }
            opts.notify_on(git2::CheckoutNotificationType::UPDATED)
                .notify(|_, _, _, _, _| {
                    selected_full += 1;
                    true
                });
            native
                .checkout_index(Some(&mut target_index), Some(&mut opts))
                .expect("full checkout_index dry-run");
        }
        println!(
            "BEFORE full selection (HEAD -> origin/main): {} ms | total={} selected={}",
            t_full.elapsed().as_millis(),
            total,
            selected_full
        );

        // AFTER: skip unchanged stage-0 non-SKIP_WORKTREE regular entries
        let t_changed = Instant::now();
        let mut orig_map = std::collections::HashMap::with_capacity(original.len());
        let mut lower_counts =
            std::collections::HashMap::<String, usize>::with_capacity(original.len());
        for e in original.iter() {
            if let Ok(p) = std::str::from_utf8(&e.path) {
                *lower_counts.entry(p.to_ascii_lowercase()).or_insert(0) += 1;
            }
            if e.flags & 0x3000 == 0
                && e.flags_extended & git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits() == 0
                && matches!(e.mode, 0o100644 | 0o100755)
            {
                orig_map.insert(e.path.clone(), (e.id, e.mode));
            }
        }
        for e in target_index.iter() {
            if let Ok(p) = std::str::from_utf8(&e.path) {
                if !orig_map.contains_key(&e.path) {
                    *lower_counts.entry(p.to_ascii_lowercase()).or_insert(0) += 1;
                }
            }
        }
        let mut changed_index = git2::Index::new().unwrap();
        let mut skipped = 0usize;
        for e in target_index.iter() {
            let p_str = std::str::from_utf8(&e.path).unwrap_or("");
            let is_sd = p_str == ".sd" || p_str.starts_with(".sd/") || p_str.starts_with(".sd\\");
            let collides = lower_counts
                .get(&p_str.to_ascii_lowercase())
                .copied()
                .unwrap_or(2)
                > 1;
            let unchanged = !is_sd
                && !collides
                && matches!(e.mode, 0o100644 | 0o100755)
                && orig_map
                    .get(&e.path)
                    .is_some_and(|&(oid, mode)| oid == e.id && mode == e.mode);
            if unchanged {
                skipped += 1;
            } else {
                changed_index.add(&e).unwrap();
            }
        }
        let mut selected_changed = 0usize;
        {
            let mut opts = git2::build::CheckoutBuilder::new();
            opts.force()
                .disable_filters(true)
                .update_index(false)
                .refresh(false)
                .disable_pathspec_match(true)
                .dry_run_with_notifications();
            for e in changed_index.iter() {
                if let Ok(p) = std::str::from_utf8(&e.path) {
                    opts.path(p);
                }
            }
            opts.notify_on(git2::CheckoutNotificationType::UPDATED)
                .notify(|_, _, _, _, _| {
                    selected_changed += 1;
                    true
                });
            native
                .checkout_index(Some(&mut changed_index), Some(&mut opts))
                .expect("changed checkout_index dry-run");
        }
        println!(
            "AFTER changed-only selection (HEAD -> origin/main): {} ms | total={} skipped={} changed={} selected={}",
            t_changed.elapsed().as_millis(),
            total,
            skipped,
            changed_index.len(),
            selected_changed
        );
        return;
    }

    if std::env::args().any(|a| a == "--pull-e2e-bench") {
        // Usage: perf_probe <sd_exe_path> --pull-e2e-bench
        let sd_exe = root;
        let bench_root = std::env::temp_dir().join("soda-pull-e2e-bench");
        let _ = std::fs::remove_dir_all(&bench_root);
        std::fs::create_dir_all(&bench_root).expect("create bench_root");

        let bare = bench_root.join("origin.git");
        let seed = bench_root.join("seed");
        let work = bench_root.join("work");
        let filter_script = bench_root.join("filter.mjs");

        let filter_log = bench_root.join("filter.log");
        let filter_log_posix = filter_log.to_string_lossy().replace('\\', "/");
        // Self-contained round-trip clean/smudge filter: stored blob is a 78-byte pointer,
        // smudged worktree file is 256 KiB so it mirrors Git LFS pointer/binary behavior.
        std::fs::write(
            &filter_script,
            format!(
                r#"import fs from "node:fs";
import crypto from "node:crypto";
const mode = process.argv[2];
fs.appendFileSync("{filter_log_posix}", `${{Date.now()}} ${{mode}}\n`);
const data = fs.readFileSync(0);
if (mode === "clean") {{
  if (data.subarray(0, 14).toString("utf8") === "BENCH_SMUDGED:") {{
    const nl = data.indexOf(10);
    process.stdout.write(data.subarray(0, nl + 1));
  }} else {{
    const hash = crypto.createHash("sha256").update(data).digest("hex");
    process.stdout.write(`BENCH_SMUDGED:${{hash}}\n`);
  }}
}} else {{
  const nl = data.indexOf(10);
  const header = nl >= 0 ? data.subarray(0, nl + 1) : Buffer.concat([data, Buffer.from("\n")]);
  const buf = Buffer.alloc(256 * 1024, 0x78);
  header.copy(buf, 0);
  process.stdout.write(buf);
}}
"#
            ),
        )
        .expect("write filter script");

        let run_git = |cwd: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(cwd)
                .args(args)
                .output()
                .expect("run git");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        };

        std::fs::create_dir_all(&bare).unwrap();
        run_git(&bare, &["init", "--bare", "-b", "main"]);
        std::fs::create_dir_all(&seed).unwrap();
        run_git(&seed, &["init", "-b", "main"]);
        run_git(&seed, &["config", "user.name", "Bench"]);
        run_git(&seed, &["config", "user.email", "bench@example.com"]);
        let filter_posix = filter_script.to_string_lossy().replace('\\', "/");
        let clean_cmd = format!("node \"{filter_posix}\" clean");
        let smudge_cmd = format!("node \"{filter_posix}\" smudge");
        run_git(&seed, &["config", "filter.bench.clean", &clean_cmd]);
        run_git(&seed, &["config", "filter.bench.smudge", &smudge_cmd]);
        run_git(&seed, &["config", "filter.bench.required", "true"]);

        std::fs::write(seed.join(".gitattributes"), "*.bin filter=bench -text\n").unwrap();
        // 2,000 regular files (4 KiB each) + 40 filtered .bin files (256 KiB each)
        for d in 0..20 {
            let dir = seed.join(format!("pkg_{d:02}"));
            std::fs::create_dir_all(&dir).unwrap();
            for f in 0..100 {
                let content = format!("file {d}_{f}\n").repeat(350);
                std::fs::write(dir.join(format!("f_{f:03}.txt")), content).unwrap();
            }
        }
        let assets = seed.join("assets");
        std::fs::create_dir_all(&assets).unwrap();
        for b in 0..40 {
            let mut buf = vec![b'A' + (b % 26) as u8; 256 * 1024];
            buf[0] = b as u8;
            std::fs::write(assets.join(format!("blob_{b:02}.bin")), &buf).unwrap();
        }
        run_git(&seed, &["add", "."]);
        run_git(&seed, &["commit", "-q", "-m", "base"]);
        let base_oid = run_git(&seed, &["rev-parse", "HEAD"]);

        // Second commit modifies 40 regular files and 4 .bin files;
        // 1,960 regular files and 36 .bin files remain unchanged.
        for f in 0..40 {
            let p = seed.join(format!("pkg_00/f_{f:03}.txt"));
            let content = format!("updated {f}\n").repeat(350);
            std::fs::write(p, content).unwrap();
        }
        for b in 0..4 {
            let mut buf = vec![b'Z' - (b % 26) as u8; 256 * 1024];
            buf[0] = (b + 100) as u8;
            std::fs::write(assets.join(format!("blob_{b:02}.bin")), &buf).unwrap();
        }
        run_git(&seed, &["add", "."]);
        run_git(&seed, &["commit", "-q", "-m", "update"]);
        let bare_url = format!("file:///{}", bare.to_string_lossy().replace('\\', "/"));
        run_git(&seed, &["remote", "add", "origin", &bare_url]);
        run_git(&seed, &["push", "-q", "origin", "main"]);

        // Clone work repo at base commit, configure filter, init sd
        run_git(
            &bench_root,
            &["clone", "-q", &bare_url, work.to_str().unwrap()],
        );
        run_git(&work, &["config", "user.name", "Bench"]);
        run_git(&work, &["config", "user.email", "bench@example.com"]);
        run_git(&work, &["config", "filter.bench.clean", &clean_cmd]);
        run_git(&work, &["config", "filter.bench.smudge", &smudge_cmd]);
        run_git(&work, &["config", "filter.bench.required", "true"]);

        let init_out = std::process::Command::new(sd_exe)
            .current_dir(&work)
            .args(["init", "-z"])
            .output()
            .expect("sd init");
        assert!(
            init_out.status.success(),
            "sd init failed: {}",
            String::from_utf8_lossy(&init_out.stderr)
        );

        let mut samples = Vec::new();
        for run in 1..=3 {
            // Reset worktree to base_oid and skew index mtime to simulate a stale index stat cache.
            run_git(
                &work,
                &[
                    "-c",
                    "core.hooksPath=no-hooks",
                    "reset",
                    "--hard",
                    "-q",
                    &base_oid,
                ],
            );
            {
                let g = git2::Repository::open(&work).unwrap();
                let mut idx = g.index().unwrap();
                let mut entries: Vec<git2::IndexEntry> = idx.iter().collect();
                for e in &mut entries {
                    e.mtime = git2::IndexTime::new(e.mtime.seconds().saturating_sub(3600), 0);
                    idx.add(e).unwrap();
                }
                idx.write().unwrap();
            }

            let _ = std::fs::remove_file(&filter_log);
            let t = Instant::now();
            let out = std::process::Command::new(sd_exe)
                .current_dir(&work)
                .args(["pull", "-z"])
                .output()
                .expect("sd pull");
            let ms = t.elapsed().as_millis();
            let log_text = std::fs::read_to_string(&filter_log).unwrap_or_default();
            let clean_n = log_text.lines().filter(|l| l.ends_with(" clean")).count();
            let smudge_n = log_text.lines().filter(|l| l.ends_with(" smudge")).count();
            assert!(
                out.status.success(),
                "sd pull failed (run {run}): stdout={} stderr={}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            println!("run {run}: sd pull -z = {ms} ms (clean={clean_n}, smudge={smudge_n})");
            samples.push(ms);
        }
        samples.sort();
        println!(
            "median sd pull -z = {} ms (samples={:?})",
            samples[1], samples
        );
        let _ = std::fs::remove_dir_all(&bench_root);
        return;
    }

    if std::env::args().any(|a| a == "--pull-preflight-probe") {
        let repo = GitRepository::discover(root).expect("discover");
        let native = git2::Repository::discover(root).expect("git2 discover");
        let head = repo.head_commit().expect("head");
        let head_tree = native.find_commit(head).unwrap().tree().unwrap();

        let t1 = Instant::now();
        let ws = repo.worktree_status().expect("worktree_status");
        println!(
            "1. worktree_status() (normalized): {} ms | count={}",
            t1.elapsed().as_millis(),
            ws.len()
        );

        let t2 = Instant::now();
        // Get the 279 raw WT_MODIFIED LFS candidates via fast scan (skipping clean entries)
        let index = native.index().expect("index");
        let odb = native.odb().expect("odb");
        let mut cands: Vec<String> = Vec::new();
        for entry in index.iter() {
            if let Ok(rel) = std::str::from_utf8(&entry.path) {
                if let Ok(meta) = std::fs::symlink_metadata(root.join(rel)) {
                    if let Ok((blob_len, _)) = odb.read_header(entry.id) {
                        if meta.len() != blob_len as u64 {
                            cands.push(rel.to_owned());
                        }
                    }
                }
            }
        }
        println!(
            "2a. size-mismatched LFS candidates: {} ms | count={}",
            t2.elapsed().as_millis(),
            cands.len()
        );

        let t2b = Instant::now();
        let mut dopts = git2::DiffOptions::new();
        dopts
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .disable_pathspec_match(true);
        for p in &cands {
            dopts.pathspec(p);
        }
        let d1 = native
            .diff_tree_to_workdir(Some(&head_tree), Some(&mut dopts))
            .expect("diff1");
        println!(
            "2b. diff_tree_to_workdir(with include_untracked, {} paths): {} ms | deltas={}",
            cands.len(),
            t2b.elapsed().as_millis(),
            d1.deltas().len()
        );

        let t2c = Instant::now();
        let mut dopts2 = git2::DiffOptions::new();
        dopts2.include_untracked(false).disable_pathspec_match(true);
        for p in &cands {
            dopts2.pathspec(p);
        }
        let d2 = native
            .diff_tree_to_workdir(Some(&head_tree), Some(&mut dopts2))
            .expect("diff2");
        println!(
            "2c. diff_tree_to_workdir(NO include_untracked, {} paths): {} ms | deltas={}",
            cands.len(),
            t2c.elapsed().as_millis(),
            d2.deltas().len()
        );
        return;
    }

    if std::env::args().any(|a| a == "--fast-scan-probe") {
        use sha1::{Digest, Sha1};
        use std::io::Read;
        let native = git2::Repository::discover(root).expect("git2 discover");
        let t_total = Instant::now();
        let t_idx = Instant::now();
        let disk_index = native.index().expect("index");
        let entries: Vec<git2::IndexEntry> = disk_index.iter().collect();
        println!(
            "load index ({} entries): {} ms",
            entries.len(),
            t_idx.elapsed().as_millis()
        );

        let t_par = Instant::now();
        // Check ODB blob size for entries > 64 KiB (or all entries) so we don't hash 175 MB of smudged LFS binaries!
        let odb = native.odb().expect("odb");
        let t_hdr = Instant::now();
        let blob_sizes: Vec<Option<u64>> = entries
            .iter()
            .map(|e| odb.read_header(e.id).ok().map(|(sz, _)| sz as u64))
            .collect();
        println!(
            "odb.read_header ({} entries): {} ms",
            entries.len(),
            t_hdr.elapsed().as_millis()
        );

        let n_threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .min(8);
        let chunk_size = (entries.len() + n_threads - 1) / n_threads.max(1);
        let mut clean_flags = vec![false; entries.len()];
        let mut matched_count = 0usize;
        let mut read_count = 0usize;
        let mut skipped_size = 0usize;
        let mut total_hashed_bytes = 0u64;
        std::thread::scope(|s| {
            let mut handles = Vec::new();
            for ((e_chunk, sz_chunk), f_chunk) in entries
                .chunks(chunk_size)
                .zip(blob_sizes.chunks(chunk_size))
                .zip(clean_flags.chunks_mut(chunk_size))
            {
                handles.push(s.spawn(move || {
                    let mut buf = vec![0u8; 64 * 1024];
                    let mut local_matched = 0usize;
                    let mut local_reads = 0usize;
                    let mut local_skipped_size = 0usize;
                    let mut local_bytes = 0u64;
                    for ((entry, &blob_sz), is_clean) in
                        e_chunk.iter().zip(sz_chunk.iter()).zip(f_chunk.iter_mut())
                    {
                        if !matches!(entry.mode, 0o100644 | 0o100755)
                            || (entry.flags & 0x3000) != 0
                            || (entry.flags_extended
                                & git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits())
                                != 0
                        {
                            continue;
                        }
                        let Ok(rel) = std::str::from_utf8(&entry.path) else {
                            continue;
                        };
                        let full = root.join(rel);
                        let Ok(meta) = std::fs::symlink_metadata(&full) else {
                            continue;
                        };
                        if !meta.file_type().is_file() {
                            continue;
                        }
                        let len = meta.len();
                        if let Some(expected_sz) = blob_sz {
                            if len != expected_sz {
                                local_skipped_size += 1;
                                continue;
                            }
                        }
                        let Ok(mut file) = std::fs::File::open(&full) else {
                            continue;
                        };
                        local_reads += 1;
                        let mut hasher = Sha1::new();
                        hasher.update(format!("blob {len}\0").as_bytes());
                        let mut read_ok = true;
                        let mut read_total = 0u64;
                        let mut has_cr = false;
                        let mut id_state: u8 = 0; // matches "$Id:" across chunk boundaries
                        let mut has_ident = false;
                        loop {
                            match file.read(&mut buf) {
                                Ok(0) => break,
                                Ok(n) => {
                                    let chunk = &buf[..n];
                                    hasher.update(chunk);
                                    if !has_cr && chunk.contains(&b'\r') {
                                        has_cr = true;
                                    }
                                    if !has_ident {
                                        for &b in chunk {
                                            id_state = match (id_state, b) {
                                                (_, b'$') => 1,
                                                (1, b'I') => 2,
                                                (2, b'd') => 3,
                                                (3, b':') => {
                                                    has_ident = true;
                                                    0
                                                }
                                                _ => 0,
                                            };
                                        }
                                    }
                                    read_total += n as u64;
                                }
                                Err(_) => {
                                    read_ok = false;
                                    break;
                                }
                            }
                        }
                        local_bytes += read_total;
                        if read_ok && read_total == len && !has_cr && !has_ident {
                            let digest = hasher.finalize();
                            if digest.as_slice() == entry.id.as_bytes() {
                                *is_clean = true;
                                local_matched += 1;
                            }
                        }
                    }
                    (local_matched, local_reads, local_skipped_size, local_bytes)
                }));
            }
            for h in handles {
                let (m, r, sk, b) = h.join().unwrap();
                matched_count += m;
                read_count += r;
                skipped_size += sk;
                total_hashed_bytes += b;
            }
        });
        println!(
            "parallel stat+sha1 ({n_threads} threads): {} ms | matched={matched_count}/{} reads={read_count} skipped_size={skipped_size} bytes={:.2} MB",
            t_par.elapsed().as_millis(),
            entries.len(),
            total_hashed_bytes as f64 / (1024.0 * 1024.0),
        );

        let t_build = Instant::now();
        let mut mem_index = git2::Index::new().expect("new mem index");
        for (mut entry, is_clean) in entries.into_iter().zip(clean_flags) {
            if is_clean {
                entry.flags |= git2::IndexEntryFlag::VALID.bits();
            }
            mem_index.add(&entry).expect("add entry");
        }
        println!("build mem_index: {} ms", t_build.elapsed().as_millis());

        let t_st = Instant::now();
        native.set_index(&mut mem_index).expect("set_index");
        let mut opts = StatusOptions::new();
        opts.include_untracked(true)
            .recurse_untracked_dirs(true)
            .renames_head_to_index(true)
            .renames_index_to_workdir(true)
            .no_refresh(true);
        let statuses = native.statuses(Some(&mut opts)).expect("statuses");
        println!(
            "libgit2 statuses(mem_index + VALID + no_refresh): {} ms | count={}",
            t_st.elapsed().as_millis(),
            statuses.len()
        );
        println!(
            "TOTAL fast-scan prototype: {} ms",
            t_total.elapsed().as_millis()
        );
        return;
    }

    let t0 = Instant::now();
    let repo = GitRepository::discover(root).expect("discover");
    println!("discover: {} ms", t0.elapsed().as_millis());

    let tws = Instant::now();
    let ws = repo.worktree_status().expect("worktree_status");
    println!(
        "repo.worktree_status(): {} ms | count={}",
        tws.elapsed().as_millis(),
        ws.len()
    );
    if std::env::args().any(|a| a == "--worktree-only") {
        return;
    }

    let native = git2::Repository::discover(root).expect("git2 discover");

    let index = native.index().expect("index");

    type StatusCase = (&'static str, fn(&mut StatusOptions));
    // Probe 1: Statuses option matrix to see where the 14.2s goes!
    let cases: &[StatusCase] = &[
        ("show=Index only", |o| {
            o.show(git2::StatusShow::Index);
        }),
        ("show=Workdir tracked only (no untracked)", |o| {
            o.show(git2::StatusShow::Workdir).include_untracked(false);
        }),
        ("show=Workdir + untracked (no recurse)", |o| {
            o.show(git2::StatusShow::Workdir)
                .include_untracked(true)
                .recurse_untracked_dirs(false);
        }),
        ("show=Workdir + untracked + recurse", |o| {
            o.show(git2::StatusShow::Workdir)
                .include_untracked(true)
                .recurse_untracked_dirs(true);
        }),
        (
            "show=Workdir + untracked + recurse + exclude_submodules",
            |o| {
                o.show(git2::StatusShow::Workdir)
                    .include_untracked(true)
                    .recurse_untracked_dirs(true)
                    .exclude_submodules(true);
            },
        ),
        (
            "show=IndexAndWorkdir + untracked + recurse (status.rs no wt-renames)",
            |o| {
                o.include_untracked(true)
                    .recurse_untracked_dirs(true)
                    .renames_head_to_index(true);
            },
        ),
    ];
    for (label, configure) in cases {
        let mut opts = StatusOptions::new();
        configure(&mut opts);
        let t = Instant::now();
        let st = native.statuses(Some(&mut opts)).expect("statuses");
        println!(
            "statuses[{label}]: {} ms | count={}",
            t.elapsed().as_millis(),
            st.len()
        );
    }

    // Probe 2: Inspect WHY those 279 LFS files are WT_MODIFIED (index stat vs disk stat)
    let mut opts_wt = StatusOptions::new();
    opts_wt
        .show(git2::StatusShow::Workdir)
        .include_untracked(false);
    let wt_statuses = native.statuses(Some(&mut opts_wt)).expect("wt statuses");
    let mut wt_mod_paths = Vec::new();
    for entry in wt_statuses.iter() {
        if entry.status().contains(Status::WT_MODIFIED) {
            if let Ok(p) = entry.path() {
                wt_mod_paths.push(p.to_owned());
            }
        }
    }
    println!("\nWT_MODIFIED count: {}", wt_mod_paths.len());
    for p in wt_mod_paths.iter().take(5) {
        let ie = index.get_path(Path::new(p), 0).unwrap();
        let dm = std::fs::symlink_metadata(root.join(p)).unwrap();
        let dm_mtime = dm
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| (d.as_secs(), d.subsec_nanos()));
        let dm_ctime = dm
            .created()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| (d.as_secs(), d.subsec_nanos()));
        println!(
            "  MOD {p}\n    idx: ctime={}.{:09} mtime={}.{:09} size={} flags={:#x} ext={:#x} mode={:#o}\n    dsk: ctime={:?} mtime={:?} size={}",
            ie.ctime.seconds(),
            ie.ctime.nanoseconds(),
            ie.mtime.seconds(),
            ie.mtime.nanoseconds(),
            ie.file_size,
            ie.flags,
            ie.flags_extended,
            ie.mode,
            dm_ctime,
            dm_mtime,
            dm.len(),
        );
    }

    // Also inspect 3 CLEAN LFS files from index to compare!
    let mut clean_shown = 0;
    for entry in index.iter() {
        if clean_shown >= 3 {
            break;
        }
        if let Ok(p) = std::str::from_utf8(&entry.path) {
            if !wt_mod_paths.iter().any(|m| m == p)
                && native
                    .get_attr(Path::new(p), "filter", AttrCheckFlags::default())
                    .ok()
                    .flatten()
                    == Some("lfs")
            {
                let dm = std::fs::symlink_metadata(root.join(p)).unwrap();
                let dm_mtime = dm
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| (d.as_secs(), d.subsec_nanos()));
                let dm_ctime = dm
                    .created()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| (d.as_secs(), d.subsec_nanos()));
                println!(
                    "  CLN {p}\n    idx: ctime={}.{:09} mtime={}.{:09} size={} flags={:#x} ext={:#x} mode={:#o}\n    dsk: ctime={:?} mtime={:?} size={}",
                    entry.ctime.seconds(),
                    entry.ctime.nanoseconds(),
                    entry.mtime.seconds(),
                    entry.mtime.nanoseconds(),
                    entry.file_size,
                    entry.flags,
                    entry.flags_extended,
                    entry.mode,
                    dm_ctime,
                    dm_mtime,
                    dm.len(),
                );
                clean_shown += 1;
            }
        }
    }

    // Probe 3: Measure git-lfs filter-process (long-running v2 protocol) on all 279 WT_MODIFIED files
    let total_bytes: u64 = wt_mod_paths
        .iter()
        .filter_map(|p| std::fs::metadata(root.join(p)).ok().map(|m| m.len()))
        .sum();
    println!(
        "\nWT_MODIFIED total size on disk: {} bytes ({:.2} MB)",
        total_bytes,
        total_bytes as f64 / (1024.0 * 1024.0)
    );

    // Probe 4: Simulate materialization_batch_selection dry-run on HEAD tree (0 changed files!)
    if let Ok(head_oid) = repo.head_commit() {
        let head_tree = native.find_commit(head_oid).unwrap().tree().unwrap();
        let mut target_index = git2::Index::new().unwrap();
        target_index.read_tree(&head_tree).unwrap();
        let mut selected = 0usize;
        let mut selected_lfs = 0usize;
        let t_sel = Instant::now();
        let mut options = CheckoutBuilder::new();
        options
            .force()
            .disable_filters(true)
            .update_index(false)
            .refresh(false)
            .disable_pathspec_match(true)
            .dry_run_with_notifications();
        for entry in target_index.iter() {
            if let Ok(p) = std::str::from_utf8(&entry.path) {
                options.path(p);
            }
        }
        options
            .notify_on(git2::CheckoutNotificationType::UPDATED)
            .notify(|_, path, _, _, _| {
                selected += 1;
                if let Some(p) = path {
                    if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                        if matches!(ext, "png" | "jpg" | "webp" | "tgz" | "vsix" | "html") {
                            selected_lfs += 1;
                        }
                    }
                }
                true
            });
        native
            .checkout_index(Some(&mut target_index), Some(&mut options))
            .unwrap();
        drop(options);
        println!(
            "\nmaterialization_batch_selection(HEAD -> HEAD, 0 changed files): {} ms | selected={} selected_lfs_ext={}",
            t_sel.elapsed().as_millis(),
            selected,
            selected_lfs
        );
    }

    // Probe 5: Pure stat walk in Rust over all 15,493 index entries (baseline hardware speed!)
    let t_stat = Instant::now();
    let mut stat_mismatch = 0usize;
    let mut stat_ok = 0usize;
    let mut mtime_diff = 0usize;
    let mut size_diff = 0usize;
    let mut ctime_diff = 0usize;
    for entry in index.iter() {
        if let Ok(p) = std::str::from_utf8(&entry.path) {
            if let Ok(dm) = std::fs::symlink_metadata(root.join(p)) {
                let dm_mtime = dm
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i32)
                    .unwrap_or(0);
                let dm_ctime = dm
                    .created()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i32)
                    .unwrap_or(0);
                let sz_ok = dm.len() as u32 == entry.file_size;
                let mt_ok = dm_mtime == entry.mtime.seconds();
                let ct_ok = dm_ctime == entry.ctime.seconds();
                if !sz_ok {
                    size_diff += 1;
                }
                if !mt_ok {
                    mtime_diff += 1;
                }
                if !ct_ok {
                    ctime_diff += 1;
                }
                if sz_ok && mt_ok {
                    stat_ok += 1;
                } else {
                    stat_mismatch += 1;
                }
            }
        }
    }
    println!(
        "\nrust symlink_metadata(15493 index entries): {} ms | stat_ok={} stat_mismatch={} (size_diff={} mtime_diff={} ctime_diff={})",
        t_stat.elapsed().as_millis(),
        stat_ok,
        stat_mismatch,
        size_diff,
        mtime_diff,
        ctime_diff
    );
}

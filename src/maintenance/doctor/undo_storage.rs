use super::*;

const FORMAT: &str = "undo-format";
const STORAGE: &str = "undo-storage";

/// Reports a workspace in another format. `fix` upgrades an older one.
pub(super) fn undo_format_check(repo_root: &Path, fix: bool) -> Check {
    let _sample = crate::perf::sample("doctor:undo-format");
    let Some(mismatch) = workspace_init::format_mismatch(repo_root) else {
        return Check::ok(FORMAT, "undo format is current");
    };
    let context = match repo_context(repo_root) {
        Ok(context) => context,
        Err(error) => return failed(FORMAT, &error, "inspect the repository", None),
    };
    let paths = &context.workspace;
    if !mismatch.is_old() {
        return failed(
            FORMAT,
            &mismatch.error(),
            mismatch.hint(),
            Some(&paths.meta_path()),
        );
    }
    if !fix {
        let count = match undo::operations_to_convert(paths) {
            Ok(count) => format!("The upgrade converts {count} saved operation(s)."),
            Err(error) => format!("The undo history cannot be read: {error}"),
        };
        return failed(
            FORMAT,
            &format!(
                "{} {count} The other checks run after the upgrade.",
                mismatch.error()
            ),
            "run `sd doctor fix`",
            Some(&paths.meta_path()),
        );
    }
    crate::progress::phase("Upgrading undo data");
    let change = match undo::upgrade_undo_storage(paths, || {
        workspace_init::publish_format_version(paths).map_err(|error| error.to_string())
    }) {
        Ok(change) => change,
        Err(error) => {
            return failed(
                FORMAT,
                &format!("the undo upgrade stopped: {error}. The old data was kept."),
                "resolve the reported problem, then run `sd doctor fix` again",
                Some(&paths.journal_undo_dir()),
            )
        }
    };
    let mut detail = format!(
        "upgraded the undo format to version {} and converted {} saved operation(s)",
        workspace_init::META_VERSION,
        change.converted
    );
    if let Some(kept) = &change.kept {
        detail.push_str(&format!(
            ". The files of operations that could not be converted are in {}",
            kept.display()
        ));
    }
    let mut receipt = fixed_record(
        FORMAT,
        Some(FORMAT),
        &detail,
        "upgraded",
        change.kept.as_deref(),
        "upgraded",
    );
    receipt["converted"] = Value::from(change.converted);
    let mut records = vec![receipt];
    records.extend(dropped_records(FORMAT, &change));
    Check {
        name: FORMAT,
        ok: true,
        detail,
        hint: None,
        records,
    }
}

/// Checks that every saved operation can still be undone. `fix` restores lost refs and moves
/// unreadable operations out of the undo history.
pub(super) fn undo_storage_check(repo_root: &Path, fix: bool) -> Check {
    let _sample = crate::perf::sample("doctor:undo-storage");
    let context = match repo_context(repo_root) {
        Ok(context) if context.workspace.journal_undo_dir().exists() => context,
        _ => return Check::ok(STORAGE, "no undo data; skipped"),
    };
    let paths = &context.workspace;
    let scan = match undo::scan_undo_storage(paths) {
        Ok(scan) => scan,
        Err(error) => return error_check(STORAGE, error),
    };
    let unfinished = match undo::read_restore_record(&paths.journal_undo_history_path()) {
        Ok(record) => record,
        Err(error) => return error_check(STORAGE, error),
    };
    if let Some(record) = unfinished {
        // Only the user can decide to change the files, so `fix` reports this too.
        return failed(
            STORAGE,
            &record.refusal(),
            &format!("run `{}`", record.command()),
            Some(&paths.journal_undo_dir()),
        );
    }
    let refs = scan.missing_refs.len() + scan.unused_refs.len();
    let old_folders = scan.old_folders.len();
    if scan.unreadable.is_empty() && refs == 0 && old_folders == 0 {
        return Check::ok(STORAGE, "undo data is complete");
    }
    let undo_dir = paths.journal_undo_dir();
    if fix {
        let change = match undo::repair_undo_storage(paths) {
            Ok(change) => change,
            Err(error) => return error_check(STORAGE, error),
        };
        let mut records = dropped_records(STORAGE, &change);
        if refs > 0 {
            records.push(fixed_record(
                STORAGE,
                Some("undo-refs"),
                &format!("repaired {refs} Git ref(s) of saved operations"),
                "repaired",
                Some(&undo_dir),
                "repaired",
            ));
        }
        if old_folders > 0 {
            records.push(fixed_record(
                STORAGE,
                Some("undo-old-data"),
                "deleted the undo data that an upgrade already converted",
                "removed",
                Some(&undo_dir),
                "removed",
            ));
        }
        return Check {
            name: STORAGE,
            ok: true,
            detail: "repaired undo data".to_owned(),
            hint: None,
            records,
        };
    }
    let mut records = Vec::new();
    if !scan.unreadable.is_empty() {
        let events = scan
            .unreadable
            .iter()
            .map(|(event, reason)| format!("{event} ({reason})"))
            .collect::<Vec<_>>();
        records.push(record(
            "issue",
            STORAGE,
            false,
            Some("undo-unreadable"),
            &format!("these operations cannot be undone: {}", events.join(", ")),
            "run `sd doctor fix`",
            Some(&undo_dir),
        ));
    }
    if refs > 0 {
        records.push(record(
            "issue",
            STORAGE,
            false,
            Some("undo-refs"),
            &format!(
                "{} saved operation(s) lost their Git ref, and {} Git ref(s) have no operation",
                scan.missing_refs.len(),
                scan.unused_refs.len()
            ),
            "run `sd doctor fix`",
            Some(&undo_dir),
        ));
    }
    if old_folders > 0 {
        records.push(record(
            "issue",
            STORAGE,
            false,
            Some("undo-old-data"),
            "an upgrade converted the old undo data but did not delete it",
            "run `sd doctor fix`",
            Some(&undo_dir),
        ));
    }
    Check {
        name: STORAGE,
        ok: false,
        detail: "undo data needs repair".to_owned(),
        hint: Some("run `sd doctor fix`".to_owned()),
        records,
    }
}

fn dropped_records(name: &'static str, change: &undo::UndoStorageChange) -> Vec<Value> {
    change
        .unreadable
        .iter()
        .map(|(event, reason)| {
            fixed_record(
                name,
                Some("undo-unreadable"),
                &format!("removed operation {event} from undo: {reason}. Its files were kept"),
                "removed from undo",
                change.kept.as_deref(),
                "removed from undo",
            )
        })
        .collect()
}

fn failed(name: &'static str, detail: &str, action: &str, path: Option<&Path>) -> Check {
    Check {
        name,
        ok: false,
        detail: detail.to_owned(),
        hint: Some(action.to_owned()),
        records: vec![record(
            "issue",
            name,
            false,
            Some(name),
            detail,
            action,
            path,
        )],
    }
}

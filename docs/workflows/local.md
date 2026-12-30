# 1. Develop entirely locally

Build a report in two commits while other work continues in your original
checkout. Bring that work into the report twice. At the end, put one commit
on the original branch. Nothing in this guide contacts a remote.

```mermaid
flowchart LR
    A[Local branch] --> B[Start report]
    B --> C[Submit a step]
    C --> D[Refresh onto the latest local branch]
    D -->|More work| C
    D -->|Ready| E[Finish as one local commit]
```

## Start a practice repo

Use an empty directory with Soda 1.33 or later and your commit identity set.
Run these commands in Bash or PowerShell 7. The examples write small text
files, so use a fresh directory rather than a project with files of the same name.

```bash
sd init
echo "Monthly reports" > project.txt
sd submit -d "Start the reports project"
```

If you already have a clean Soda repo with a commit, skip that block. Keep
this terminal open. **Origin** means this checkout, not a remote named `origin`.

## Make the first change

```bash
# Origin
sd sidequest start report
sd sidequest status report
sd sidequest path report
```

Check for `rebase` and `squash`, the defaults for new local sidequests.
Soda saves the modes at start. Older sidequests can still use `merge`.
Open a second terminal in the directory in `data.path` from the last command.
Starting a sidequest does not change your directory or copy pending edits.

```bash
# Sidequest: report
echo "date,total" > columns.txt
sd submit -d "Choose the report columns"
```

## Refresh as the origin changes

Make an independent change in the original terminal. Refresh replays your
report commit on top of it. It does not fetch or change the original branch.

```bash
# Origin
echo "USD" > currency.txt
sd submit -d "Set the reporting currency"
sd sidequest refresh report
```

```bash
# Sidequest: report
echo "2026-12-01,42" > sample.csv
sd submit -d "Add a sample row"
```

```bash
# Origin
echo "UTC" > timezone.txt
sd submit -d "Set the reporting time zone"
sd sidequest refresh report
sd diff -s report -v stat
```

Expect `columns.txt` and `sample.csv` in the diff. The currency and time zone
are already in the origin. Submit your work before each refresh. If replay
stops, [resolve the conflict in the sidequest](./conflicts.md).

## Choose one finish

Close the sidequest terminal. Preview from the origin. `-n` does not land
anything. Check that `stale` is `false` before you proceed.

**One commit (default).**

```bash
# Origin
sd sidequest finish report -n
```

Expect `commitCount: 2` and `landingCommitCount: 1`. The two origin commits
stay separate. If the preview is correct, finish:

```bash
# Origin
sd sidequest finish report -d "Add a monthly report example"
sd history -m 3
```

**Or keep both commits.** Use this preview **instead**:

```bash
# Origin
sd sidequest finish report -F preserve -n
```

Expect `landingCommitCount: 2`. Repeat `-F preserve` to keep the commit IDs
and messages from the last refresh. Do not supply `-d` with `preserve`.

```bash
# Origin
sd sidequest finish report -F preserve
sd history -m 4
```

In either case, the report files are now in the origin and the sidequest
is finished. To publish a feature branch **without** putting the report on
your local `main`, [start on a named stream instead](./publish-later.md).

[All workflows](../../README.md#development-workflows) | [Sidequest settings](../CONFIG.md)

# 2. Work locally, then publish a feature branch

You want to try a CSV export privately and ask for review only when it works.
Start the sidequest from a **named stream**, not `main`. That choice determines
where `finish` puts the result. You can stop after step 2 without publishing.

```mermaid
flowchart LR
    A[Local main] -->|Create stream| B[Local export]
    B -->|Start| C[Sidequest csv]
    C -->|Finish locally| B
    B -->|First push| D[Remote report-export]
```

Use a clean test clone on `main` with a writable remote named `origin`.
Use an unused branch name for `report-export`. **Origin** below means your
original terminal, not the remote server.

## 1. Pick the local destination

```bash
# Origin
sd status
sd stream create export
sd status
sd sidequest start csv
sd sidequest path csv
```

`stream create` also switches to `export`. A detached HEAD is normal on a
named stream. Keep this terminal on `export`. Open a second terminal at the
`data.path` returned by the last command.

```bash
# Sidequest: csv
echo "date,total" > export.csv
sd submit -d "Define the export columns"
echo "2026-12-01,42" >> export.csv
sd submit -d "Include a sample sale"
```

## 2. Review and finish without publishing

Close the second terminal. In the original one, check the diff and preview.
With the default settings, look for `stale: false` and `landingCommitCount: 1`.
If stale, [refresh first](./local.md#refresh-as-the-origin-changes).

```bash
# Origin
sd diff -s csv -v patch
sd sidequest finish csv -n
```

```bash
# Origin
sd sidequest finish csv -d "Add a CSV export example"
sd status
```

`export` now has one new commit. Neither local nor remote `main` moved.
Soda removed the sidequest directory. The named stream remains.

## 3. Publish only when ready

```bash
# Origin
sd push report-export -t main -e none -n
```

This preview **contacts the remote**. Check `pushEndpoint` and `branch`.
The destination must be `report-export`. `-t main` records the intended PR
target, not the branch to update. `-e none` requires a new branch. If it
already exists, stop and choose another name.

```bash
# Origin
sd push report-export -t main -e none
sd status
sd stream switch default
sd status
```

The first status shows `export` bound to `origin/report-export`. The second
shows your original branch. Open a PR on your hosting service if you need one.
The push created a branch, not a PR.

**Common mistake:** switching back to `default` before pushing. Push from
`export` so Soda publishes the feature, not your default stream.

[Continue with review fixes](./remote-review.md) | [All workflows](../../README.md#development-workflows)

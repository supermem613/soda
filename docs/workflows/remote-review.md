# 3. Work on a remote branch from a sidequest

A reviewer wants an explanation of the CSV columns. Push the fix to
`origin/report-export` and bring in a change from `origin/main` without
pushing to `main`.

```mermaid
flowchart LR
    A[Remote main] -->|Explicit target pull| B[Review sidequest]
    C[Remote report-export] -->|Pull| B
    B -->|Push| C
    B -->|Review complete| D[Close locally]
```

Use a test clone with a clean `default` stream, a configured commit name and
email, and permission to push to `report-export`. The PR target here is `main`.
The **stream** `export` remembers the remote branch. The **sidequest**
`csv-review` is a separate directory where you work on that stream.

## 1. Open the branch for review

If you [published from the `export` stream](./publish-later.md), go straight
to [start the sidequest](#start-the-sidequest). That stream already has its
branch and PR target.

In a **fresh clone**, start from `main` before it has diverged from the
review branch. Bind the new stream before pulling. A branch name on a
pull is not a substitute for the binding.

```bash
# Origin
sd stream create export
sd stream bind origin/report-export
sd pull
sd push -t main -n
```

Check the preview. Proceed only if the branch is `report-export` and `commit`
equals `remoteTip`. If they differ, stop and review the difference. The
following push records `main` as the target for this stream. With matching
tips it sends no commits. A binding alone does not supply the PR metadata
that `-e` needs.

```bash
# Origin
sd push -t main
sd stream switch default
```

### Start the sidequest

Now start from the existing binding. `-e` takes the **local stream name**.

```bash
# Origin
sd sidequest start csv-review -e export
sd sidequest path csv-review
```

Open another terminal in `data.path`. Check `remote` and `remoteBranch` in
`sd status` before publishing. Expect `origin` and `report-export`. The
sidequest status should show `prBacked: true`.

```bash
# Sidequest: csv-review
sd status
sd sidequest status csv-review
sd pull
```

## 2. Send the review fix

```bash
# Sidequest: csv-review
echo "total is the sale amount in USD" > columns.txt
sd submit -d "Explain the total column"
sd sync
```

`sync` pulls **and pushes** the review branch. It does not bring in `main`.
If sync stops for conflicts, [resolve them](../CONFLICTS.md) here.
`sd continue` completes the sync, including the push. Do not start a second sync.

## 3. Bring in the PR target

When `main` advances, preview a pull from the target you recorded with
`-t main`. The `remoteBranch` in `sd status` is the **source**, not the target.

```bash
# Sidequest: csv-review
sd pull main -n
```

Check for `upstream: origin/main`. If Soda rejects the target, stop and
check the PR. Do not change the review branch binding. The following pull
updates the review worktree, not your local `main`.

```bash
# Sidequest: csv-review
sd pull main
sd status
```

After a clean merge, or after resolving a conflicted pull and continuing,
test the combined change. A **pull** does not publish. Preview the destination:

```bash
# Sidequest: csv-review
sd push -n
```

Expect `branch: report-export`. If the target already contains your work,
check the PR before pushing. There may be nothing left to review.

```bash
# Sidequest: csv-review
sd push
sd status
```

## 4. Retire the worktree

After review is complete, confirm all work is published and the worktree is
clean. Exit its terminal. From the original checkout:

```bash
# Origin
sd sidequest close csv-review
sd sidequest reclaim csv-review
```

`close` marks the checkout `orphaned`. `reclaim` removes that local checkout
when safe. Neither merges a PR nor deletes the remote branch. Do not use
local `finish` for a published sidequest.

[All workflows](../../README.md#development-workflows) | [Remote bindings](../STREAMS.md#stream-first-command-behavior)

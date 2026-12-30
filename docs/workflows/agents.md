# 5. Delegate a change to an AI agent

Give the agent a directory and a specific task. Keep review and the decision
to accept the change in your original checkout. You can inspect the work
before the agent has committed everything.

```mermaid
flowchart LR
    A[You start a sidequest] --> B[Agent edits there]
    B --> C[You review from the origin]
    C -->|Revise| B
    C -->|Accept| D[Finish locally]
    C -->|Discard| E[Abandon]
```

## 1. Give the agent its own checkout

Start in a clean [practice repo](./local.md#start-a-practice-repo).

```bash
# Origin
sd sidequest start report-help -O writer
sd sidequest list -O writer
sd sidequest path report-help
```

Set the agent's working directory to `data.path` from the last command.
`-O writer` is a label for finding the work, not an access restriction.
Give the agent an instruction like this:

> Work only in this directory. Create `usage.txt` with the report command
> and submit that file locally. Draft `example.txt` with one sample row.
> Leave the draft uncommitted and stop for review. Do not push or finish.

To try the same handoff yourself, run this in a second terminal at that path:

```bash
# Sidequest: report-help
echo "report --monthly" > usage.txt
sd submit -d "Document the monthly report command"
echo "2026-12,42" > example.txt
sd opened
```

## 2. Review what would change

```bash
# Origin
sd status
sd diff -s report-help -v patch
```

The origin is still clean. The agent's `opened` lists only `example.txt`,
but your diff shows **both** `usage.txt` and `example.txt`. It shows the net
change, including pending edits and new nonignored files, not just the last
commit. In `vdiff` or `tdiff`, select **Sidequests** > **Sidequest: report-help**
instead of **Working** for the same read-only review.

Ask for revisions in the same directory. When the draft is ready, have the
agent submit it and stop writing. In this example:

```bash
# Sidequest: report-help
sd submit -d "Show a sample report row"
sd status
```

Close the agent's terminal. Check the final diff again. A clean status in
the **origin** alone does not tell you whether the **agent** finished editing.

```bash
# Origin
sd diff -s report-help -v patch
sd sidequest finish report-help -n
```

## 3. Choose one outcome

**Accept.** If the preview is current and the result passes your checks,
finish from the origin. If stale, [refresh](./local.md#refresh-as-the-origin-changes)
and review again first.

```bash
# Origin
sd sidequest finish report-help -d "Add monthly report usage and example"
sd history -m 1
```

**Or discard.** Only if you no longer need either file, run this **instead**
of finish. The original branch stays at its starting commit.

```bash
# Origin
sd sidequest abandon report-help
sd sidequest list
```

If there are still pending edits, stop and review them rather than forcing
abandon.

[All workflows](../../README.md#development-workflows) | [How review sources work](../DIFF.md)

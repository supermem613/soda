# 6. Recover from rebase conflicts

Reproduce two conflicts in one local refresh. Each stop belongs to a
different commit. Resolve the first, then either finish the second or cancel
the whole replay and try again. The original checkout stays unchanged until
you finish the sidequest.

```mermaid
flowchart LR
    A[Refresh] --> B[Conflicting commit]
    B -->|Resolve and continue| C{Another conflict?}
    C -->|Yes| B
    C -->|No| D[Review and finish]
    B -->|Abort| E[Original sidequest commits]
    E -->|Retry| A
```

## 1. Create two competing edits

Use a fresh [practice repo](./local.md#start-a-practice-repo) with the default
`rebase` mode. These commands replace the contents of two example files.

```bash
# Origin
echo "Draft" > title.txt
echo "Internal" > audience.txt
sd submit -d "Start a draft report"
sd sidequest start revise
sd sidequest path revise
```

Open another terminal at `data.path`. Make **two separate commits**.
Note the `head` in the status summary so you can check it after an abort.

```bash
# Sidequest: revise
echo "Sales report" > title.txt
sd submit -d "Name the report"
echo "Sales leads" > audience.txt
sd submit -d "Choose the audience"
sd status
```

```bash
# Origin
echo "December report" > title.txt
echo "All managers" > audience.txt
sd submit -d "Set the December title and audience"
sd sidequest refresh revise
```

Refresh reports `conflicted` at step 1, on `title.txt`. From now until
replay completes, work in **revise**, not in the terminal that ran refresh.

## 2. Combine the titles

```bash
# Sidequest: revise
sd conflicts -l
echo "December sales report" > title.txt
sd resolve title.txt
sd continue
```

The `echo` stands in for editing the one-line file. In a real file, edit
only the conflicting parts and remove the markers. Bare `resolve` accepts
your edit. The next stop is step 2, on `audience.txt`. This is a different
commit, not a failure to save the title.

## 3. Continue or start over

**To cancel**, run this optional block while paused at step 2:

```bash
# Sidequest: revise
sd abort
sd status
```

The sidequest is back at the `head` you noted, with `Sales report` and
`Sales leads`. The combined title is gone. To retry, run the following
command, then repeat [step 2](#2-combine-the-titles) before proceeding.

```bash
# Origin
sd sidequest refresh revise
```

**To complete step 2 of the replay**, inspect the sides and take the
sidequest's audience:

```bash
# Sidequest: revise
sd conflicts -l
sd resolve audience.txt -i
sd continue
sd status
```

On a **rebase**, `-i` takes the incoming sidequest commit (`Sales leads`).
`-u` takes the current replay result (`All managers` here). These roles
differ from a merge refresh. Check the sides before choosing.

## 4. Check the result before finishing

Once the sidequest is clean, close its terminal. Expect `December sales report`
and `Sales leads` in the diff. If the origin moved again, refresh again.

```bash
# Origin
sd diff -s revise -v patch
sd sidequest finish revise -n
```

```bash
# Origin
sd sidequest finish revise -d "Set the December sales report audience"
sd print title.txt
sd print audience.txt
```

**Common mistake:** editing the next file before its conflict appears.
If `continue` stops to protect extra edits or a recreated file, save those
changes outside the worktree first. Restore the affected paths to the
expected state and retry, or abort the paused replay.

[All workflows](../../README.md#development-workflows) | [Conflict commands and roles](../CONFLICTS.md)

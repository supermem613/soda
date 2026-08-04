# Sidequest target-pull workflow

Use this workflow only when an existing sidequest is bound or published to a
review/PR and must reconcile the PR's target stream. It is not the local
refresh/finish workflow, and it is explicit and separate from ordinary `sd sync`.
The same source/target allowlist is enforced when that named stream is current in
the main worktree; the binding belongs to the stream, not the sidequest checkout.

## Safeguards

Before changing the sidequest, verify all of the following:

- The sidequest is the existing bound sidequest, not a replacement checkout.
- `sd status` identifies the intended sidequest stream and its working tree is
  clean, with no unresolved operation or conflict.
- Read the target from the recorded PR target metadata. `main` is a common
  example, not a universal target; do not infer a target from a directory,
  branch name, or remote.
- Keep the sidequest name, review/PR binding, and existing stream identity. Do
  not create, rename, detach, or replace the sidequest to work around a pull.

Locate and enter the bound sidequest, then confirm its binding before pulling:

```text
sd sidequest list
sd sidequest path <name>
cd <sidequest-path>
sd status
sd sidequest review <name>
```

## Pull the target

Pull the recorded PR target stream into the current bound sidequest with the
canonical target-qualified command:

```text
sd pull <recorded-target>
```

For example, when the recorded target is `main`:

```text
sd pull main
```

This keeps the current sidequest stream and its review binding. It is not an
unrestricted sidequest pull: stop if the recorded target or binding is not
clear. A clean divergence is finalized immediately as a local two-parent merge;
the command must leave no pending merge transaction or transaction-owned files
opened. Continue only when the pull reports conflicts.

When the recorded target is already target-contained, target-contained updates
are allowed only when they are fast-forward. The resulting review can be empty
because the target changes are already contained; treat that empty review as
successful reconciliation rather than creating a replacement sidequest or
review.

## Resolve conflicts

If `sd pull <recorded-target>` reports conflicts, keep the operation in this
sidequest and inspect the recorded chunks:

```text
sd conflicts --chunks
sd resolve <path> [--chunk <id>] --current|--incoming|--base
sd continue
```

Here `current` is the bound sidequest, `incoming` is the recorded PR target, and
`base` is their common ancestor. Resolve every recorded conflict, then run
`sd continue`. If the resolution is not safe, use `sd abort` from the sidequest
instead of publishing an incomplete result. After continuation, verify that the
same sidequest and review binding remain in place:

```text
sd status
sd sidequest review <name>
```

## Publish the bound result

After a clean target pull or a successful conflict continuation, publish the
currently bound stream with the recorded target binding:

```text
sd push
```

When an explicit target must be supplied, the executable syntax is:

```text
sd push <branch> --target <target>
```

Explicit target metadata records target provenance. When explicit target
metadata is unavailable, the repository-default target is the provenance
fallback; do not infer a target from a directory, branch name, or remote. The
argumentless command above publishes the branch whose binding was verified
above.

A successful `sd push` transitions or marks the active sidequest as `published`. A
published sidequest is not locally finished: use `sd sidequest close <name>` or
`sd sidequest abandon <name>`, not local finish. Review the same sidequest after
publication rather than creating a new review binding.

## Ordinary bound sync

```text
sd sync
```

Ordinary `sd sync` pulls and pushes only the stored source branch for its remote
repository. If it reports conflicts, use `sd resolve`, then `sd continue`;
continuation finalizes and publishes the bound source branch, so do not run
`sd sync` again. `sd sync` never pulls or publishes the integration target. The
explicit target-pull workflow above remains separate; use it to reconcile the
recorded PR target while preserving the existing sidequest and review binding.

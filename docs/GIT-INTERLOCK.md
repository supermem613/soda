# Git hook interlock

`soda` uses a managed dispatcher to protect raw Git commit and push without taking over the repository. The model is coexistence, not replacement: `sd` installs managed hooks under `.sd/git-hooks` and points `core.hooksPath` at that directory. Original hook files stay in place. The dispatcher records their directory in `prior.path` and runs those files when a trusted soda Git call allows it.

Adoption is automatic. Establishing verbs (`sd init`, `sd clone`, `sd connect`) and `sd doctor fix` install the managed set. After that, the next `sd` command that builds context re-points `core.hooksPath` if another manager stole the slot. There is no required hooks setup command.

## Managed dispatcher coexistence model

The managed dispatcher is a small bridge between the repo's Git hooks and the `sd`-managed hook set.

- The dispatcher lives in the repo workspace, so the checkout stays a normal Git repository.
- The managed hook set covers `pre-commit`, `reference-transaction`, and `pre-push`.
- `core.hooksPath` points at the managed dispatcher directory. `prior.path` names the previous hooks directory. Original hook files are not copied.
- Trusted Soda commit and push operations execute the original guard hooks from the recorded prior hooks path. `checkout` and `merge` use an empty hooks path because Soda runs `post-checkout` and `post-merge` itself at the verb boundary.

If a linked worktree inherits the main repository's managed hooks as its prior
path, native hook execution validates the main repository's provenance and
selects its original hooks. Invalid provenance and cyclic prior paths fail
explicitly. This does not disable the interlock or authorize raw Git operations.

## Trusted guard execution

The native Rust command path preserves the guard boundary without routing the
operation through the Git CLI:

- `sd submit` runs `pre-commit` before creating the commit object, then runs
  `reference-transaction` with the `prepared` phase and the pending reference
  update before moving `HEAD`. After the `HEAD` reference CAS succeeds, it runs
  the `committed` phase.
- If the prepared guard or the `HEAD` CAS fails, `sd submit` runs the
  `aborted` phase and preserves the original captured failure. A missing
  reference-transaction hook remains a no-op for all three phases.
- A committed-phase failure is post-mutation: the reference update remains
  submitted, the command reports the committed-hook error, and Soda still
  completes pending-state and undo cleanup before returning that error.
- `sd push` runs `pre-push` before contacting the remote. It passes the remote
  name and URL as arguments and sends Git's local-ref, local-object,
  remote-ref, and remote-object records on stdin.
- A missing guard hook is a no-op. A non-zero exit, spawn failure, timeout,
  capture-limit breach, or unsupported executor fails the Soda command before
  the guarded reference or remote mutation.

Guard hooks use the same approved host executor as lifecycle hooks. The
executor is limited to repository hook files and preserves the hook's cwd,
argv, stdin, output capture, and Git-shell resolution on Windows. It is not a
general command runner.

## Lifecycle hooks: invoked in place, not dispatched

`post-merge` and `post-checkout` are treated differently from the three guard hooks, and the difference is deliberate.

- The managed hook set stays exactly `pre-commit`, `reference-transaction`, and `pre-push`. No managed dispatcher is installed for `post-merge` or `post-checkout`.
- The repo's own `post-merge` and `post-checkout` bodies stay at the resolved original hooks path. `sd` reads those files in place.
- `sd` then invokes them itself, once, at the user-facing verb boundary: `post-merge` after `sd pull` or `sd sync` fast-forwards, and `post-checkout` after `sd stream create <name>`, `sd stream switch <name>`, or deletion of the current named stream moves the worktree.

The argument vector contract is parity with Git: `sd` invokes each hook with the same argument vector Git uses, so a hook body that forwards `"$@"` behaves the same either way. `post-merge` receives one argument, the squash flag `"0"`, because `sd` runs it only after a non-squash fast-forward; `post-checkout` receives three, the previous HEAD sha, the new HEAD sha, and `"1"` for a branch checkout.

Installing a managed dispatcher for these two would double-fire them. A managed `post-merge` would run during soda's own reconcile Git call, and then again at the verb boundary. Invoking the original body at the verb boundary, with `checkout`/`merge` on an empty hooks path, is what makes exactly-once possible.

Hook output is captured into the command's JSON envelope as `data.hooks[]` rather than inherited, so stdout stays a single JSON document. A non-zero hook exit is a warning, not a failure: the reconcile or switch already succeeded, so the command still exits 0 and reports the exit code. Pass `-k` to skip the invocation for a single command, or set `lifecycleHooks.enabled` to `false` to disable it for the repo (see [`CONFIG.md`](./CONFIG.md)). `sd journal` records what ran on each event's `lifecycleHooks` field.

The hook boundary has one narrow host-process exception to the Rust
no-child-process rule. The core-owned hook protocol may invoke the repository's
configured guard or lifecycle hook file through Git's `sh.exe` on Windows, or
the hook file directly on other platforms. It preserves the Git
argv/cwd/stdin contract, captures both output streams, and is not a general
command-runner API.

## Inspect

`sd hooks status` and `sd doctor` report live `core.hooksPath` without auto-reconcile, so a stolen slot stays visible.

- `sd hooks status` reports whether the path is managed. Contention uses summary `hooks-path-contention`.
- `sd status` also skips auto-reconcile.

## Provenance sidecar

Install writes a small provenance sidecar in the repo workspace: prior hooks path, generation, and capture time.

- The sidecar is the source of truth for `sd uninit` restore.
- If the live hooks path no longer matches the recorded generation, uninit retains the current config rather than overwriting a newer choice.

The native core accepts both native provenance and the legacy version-1 capture
format. It validates the format-specific restoration token and the recorded
prior and managed paths against the current repository. It preserves valid
legacy metadata bytes and tokens rather than rewriting them. Legacy path
strings retain meaningful spaces.

A record with `repositoryRoot` uses the native format, even if that field is
invalid. Invalid provenance cannot fall back to legacy parsing or to default
Git hooks. Restoration retains the configured managed path. Guard hooks report
an error before the guarded operation; lifecycle hooks report the error in the
hook result.

An existing managed installation with missing original provenance cannot be safely repaired by recapturing the current `core.hooksPath`, which may name the managed dispatcher rather than the original hooks policy. `sd hooks status`, `sd doctor`, and managed-hook installation fail explicitly in this state; that refusal preserves hook-policy files and Git configuration. Policy restoration requires the intact original provenance record. Do not disable hooks, change restoration tokens, guess a default original hooks directory, or blindly run `sd doctor fix`.

## Explicit recovery after a checkout copy

Normal commands reject provenance bound to another repository, even when its
token is valid. To recover an adopted checkout with copied metadata, run:

```text
sd hooks rebind -o <external-backup-file>
```

The command requires valid native or legacy provenance, healthy enabled managed
hooks in the current checkout, and a prior pointer consistent with the captured
record. It validates the old binding before creating a native record for the
current checkout with the next generation. A configured prior directory keeps
its original absolute location. An empty prior setting retains the current
checkout's default Git hook policy.

The backup parent must exist. The destination must be new and outside both
checkouts and the current Git metadata directories. The command saves and syncs
the exact original metadata bytes before atomic replacement. It leaves hook
scripts, `prior.path`, Git config, refs, index, pending state, and product files
unchanged. It does not run hooks or write to the original repository.

Missing, tampered, ambiguous, already-current, or disabled state is refused.
Normal commands keep their strict provenance checks. If replacement fails,
inspect the explicit error and retained backup before any further recovery.

## Doctor and unprotected state

`sd doctor` checks the live Git config against the managed hooks and the repo workspace.

- A stolen `core.hooksPath` (`user-owned-hooks-path`) is contention. Doctor names auto-reconcile on the next sd command. Hint text: soda restores core.hooksPath on the next sd command.
- Missing or stale managed hook files still use `sd doctor fix`.
- If a developer intentionally disables the managed hook set, `sd doctor` reports that separately and points to `sd dev git-interlock enable` instead of claiming the repo is healthy.
- Doctor is a diagnostic pass. It can fix safe drift. A stolen `core.hooksPath` is restored on the next sd command that builds context.

## `sd uninit` restore and retain behavior

`sd uninit` removes the managed hooks and the repo workspace that `sd` created.

- When the provenance record still matches the active managed config, `sd uninit` restores the prior hooks path and removes the managed config.
- If the hooks path has diverged or the repo is using a user-owned hooks path, `sd uninit` retains the current hooks path instead of forcing a restore.
- The command also removes the managed hook files it created, but it does not delete unrelated user hooks or Git config that was not part of the managed set.

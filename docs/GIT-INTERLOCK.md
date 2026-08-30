# Git hook interlock

`soda` uses a managed dispatcher to protect raw Git commit and push without taking over the repository. The model is coexistence, not replacement: `sd` installs managed hooks in the repo workspace and points `core.hooksPath` at that dispatcher. The dispatcher can forward to the repo's prior hooks path when the repo explicitly allows the old hooks to run, so existing Git hooks can still coexist with the guarded `sd` workflow.

## Managed dispatcher coexistence model

The managed dispatcher is a small bridge between the repo's Git hooks and the `sd`-managed hook set.

- The dispatcher lives in the repo workspace, so the checkout stays a normal Git repository.
- The managed hook set covers `pre-commit`, `reference-transaction`, and `pre-push`.
- `core.hooksPath` is pointed at the managed dispatcher directory, but the dispatcher keeps a record of the previous hooks path and can invoke it when that path is explicitly allowed.
- If a repository already had its own hooks path, `sd hooks integrate` can adopt that path instead of blindly overwriting it.

## Lifecycle hooks: captured, not dispatched

`post-merge` and `post-checkout` are treated differently from the three guard hooks, and the difference is deliberate.

- The managed hook set stays exactly `pre-commit`, `reference-transaction`, and `pre-push`. No managed dispatcher is installed for `post-merge` or `post-checkout`.
- The repo's own `post-merge` and `post-checkout` bodies **are** captured into the workspace alongside the guard hooks, so `sd` knows what the repo wants to run.
- `sd` then invokes them itself, once, at the user-facing verb boundary: `post-merge` after `sd pull` or `sd sync` fast-forwards, and `post-checkout` after `sd stream create <name>` or `sd stream switch <name>` moves the worktree.

The argument vector contract is parity with Git: `sd` invokes each hook with the same argument vector Git uses, so a hook body that forwards `"$@"` behaves the same either way. `post-merge` receives one argument, the squash flag `"0"`, because `sd` runs it only after a non-squash fast-forward; `post-checkout` receives three, the previous HEAD sha, the new HEAD sha, and `"1"` for a branch checkout.

Installing a managed dispatcher for these two would double-fire them. `sd` routes its own Git calls with `soda.gitInterlock.allow=true`, and that flag is exactly the condition the dispatcher delegates to the prior hooks path on. A managed `post-merge` would therefore run during `sd`'s own reconcile Git call, and then again at the verb boundary. Capturing the body without installing a dispatcher is what makes exactly-once possible.

Hook output is captured into the command's JSON envelope as `data.hooks[]` rather than inherited, so stdout stays a single JSON document. A non-zero hook exit is a warning, not a failure: the reconcile or switch already succeeded, so the command still exits 0 and reports the exit code. Pass `-k` to skip the invocation for a single command, or set `lifecycleHooks.enabled` to `false` to disable it for the repo (see [`CONFIG.md`](./CONFIG.md)). `sd journal` records what ran on each event's `lifecycleHooks` field.

## Explicit `sd hooks integrate` workflow

The integration workflow is explicit and reversible.

- `sd hooks integrate` runs in preview mode by default. It reports the current hooks configuration, whether the repo is already managed, and whether the managed hooks are installed and healthy.
- `sd hooks integrate -y` installs the managed hooks, writes the managed dispatcher config, and marks the repository as protected.
- `sd hooks status` reports the same state in a compact form so it is easy to see whether the repo is integrated, protected, or needs attention.
- `sd hooks integrate -r` restores the prior hooks path recorded in the provenance sidecar and undoes the managed integration for the current repo state. If no prior path was recorded, the rollback is a no-op.

## Provenance sidecar

The integration writes a small provenance sidecar in the repo workspace to remember the prior hooks path, the generation, and the time of the integration.

- The sidecar is the source of truth for rollback.
- It lets `sd hooks integrate -r` restore the previous state without guessing.
- If the repo's hooks path changed after integration, the rollback is conservative: it keeps the current config rather than overwriting a newer user choice.

## Doctor and unprotected state

`sd doctor` checks the live Git config against the managed hooks and the repo workspace.

- If the repo is unprotected, `sd doctor` reports that state and names auto-reconcile on the next sd command as the fix. `sd hooks integrate` is not required.
- If a developer intentionally disables the managed hook set, `sd doctor` reports that separately and points to the re-enable flow instead of claiming the repo is healthy.
- In other words, doctor is a diagnostic pass. It can fix safe drift. A stolen `core.hooksPath` is reported as contention and restored on the next sd command.

## `sd uninit` restore and retain behavior

`sd uninit` removes the managed hooks and the repo workspace that `sd` created.

- When the provenance record still matches the active managed config, `sd uninit` restores the prior hooks path and removes the managed config.
- If the hooks path has diverged or the repo is using a user-owned hooks path, `sd uninit` retains the current hooks path instead of forcing a restore.
- The command also removes the managed hook files it created, but it does not delete unrelated user hooks or Git config that was not part of the managed integration.

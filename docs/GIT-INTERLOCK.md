# Git hook interlock

`soda` uses a managed dispatcher to protect raw Git commit and push without taking over the repository. The model is coexistence, not replacement: `sd` installs managed hooks in the repo workspace and points `core.hooksPath` at that dispatcher. The dispatcher can forward to the repo's prior hooks path when the repo explicitly allows the old hooks to run, so existing Git hooks can still coexist with the guarded `sd` workflow.

## Managed dispatcher coexistence model

The managed dispatcher is a small bridge between the repo's Git hooks and the `sd`-managed hook set.

- The dispatcher lives in the repo workspace, so the checkout stays a normal Git repository.
- The managed hook set covers `pre-commit`, `reference-transaction`, and `pre-push`.
- `core.hooksPath` is pointed at the managed dispatcher directory, but the dispatcher keeps a record of the previous hooks path and can invoke it when that path is explicitly allowed.
- If a repository already had its own hooks path, `sd hooks integrate` can adopt that path instead of blindly overwriting it.

## Explicit `sd hooks integrate` workflow

The integration workflow is explicit and reversible.

- `sd hooks integrate` runs in preview mode by default. It reports the current hooks configuration, whether the repo is already managed, and whether the managed hooks are installed and healthy.
- `sd hooks integrate --yes` installs the managed hooks, writes the managed dispatcher config, and marks the repository as protected.
- `sd hooks status` reports the same state in a compact form so it is easy to see whether the repo is integrated, protected, or needs attention.
- `sd hooks integrate --rollback` restores the prior hooks path recorded in the provenance sidecar and undoes the managed integration for the current repo state. If no prior path was recorded, the rollback is a no-op.

## Provenance sidecar

The integration writes a small provenance sidecar in the repo workspace to remember the prior hooks path, the generation, and the time of the integration.

- The sidecar is the source of truth for rollback.
- It lets `sd hooks integrate --rollback` restore the previous state without guessing.
- If the repo's hooks path changed after integration, the rollback is conservative: it keeps the current config rather than overwriting a newer user choice.

## Doctor and unprotected state

`sd doctor` checks the live Git config against the managed hooks and the repo workspace.

- If the repo is unprotected, `sd doctor` reports that state and points to `sd hooks integrate` to re-establish the managed path.
- If a developer intentionally disables the managed hook set, `sd doctor` reports that separately and points to the re-enable flow instead of claiming the repo is healthy.
- In other words, doctor is a diagnostic pass. It can fix safe drift, but it does not silently overwrite a user-owned hooks path when the repo is not explicitly re-integrated.

## `sd uninit` restore and retain behavior

`sd uninit` removes the managed hooks and the repo workspace that `sd` created.

- When the provenance record still matches the active managed config, `sd uninit` restores the prior hooks path and removes the managed config.
- If the hooks path has diverged or the repo is using a user-owned hooks path, `sd uninit` retains the current hooks path instead of forcing a restore.
- The command also removes the managed hook files it created, but it does not delete unrelated user hooks or Git config that was not part of the managed integration.

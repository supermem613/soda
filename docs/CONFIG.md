# Configuration

`sd config` manages soda-owned settings in JSON files under the user's profile
and the current repo workspace.

## Scopes

| Scope | File | Purpose |
| --- | --- | --- |
| Profile | `~/.sd/config.json` | User-wide identity and defaults. |
| Workspace | `<repo>/.sd/config.json` | Repo-local identity and soda settings. |

Config files are versioned JSON. If a profile or workspace config is not
compatible, normal commands fail loudly instead of rewriting it in place.
Repair the configuration explicitly before retrying the command.

Effective values resolve in this order:

```text
built-in defaults < profile < workspace < command-line override
```

`grits.enabled` is a profile-only exception. Its built-in default is `false`,
workspace values do not affect it, and workspace `set` or `unset` operations
are rejected.

When soda has no value for `user.name`, `user.email`, or `pack.client`, it can
bootstrap from Git's `user.name`, `user.email`, and legacy `soda.client` keys.
That Git read is compatibility only; once a value exists in soda config, soda
owns the setting.

## Commands

```bash
sd config list -g
sd config get user.name
sd config set user.email me@example.com -p
sd config set pack.client MY-CLIENT
sd config get sidequest.enabled
sd config set sidequest.enabled false
sd config set sidequest.setup off
sd config set sidequest.sparse src,docs
sd config set journal.undo.maxEntries 100
sd config set grits.enabled true -p
sd config unset pack.client
sd config path
sd config migrate -p
sd config migrate -e
sd config repo-defaults set -p https://dev.azure.com/office/ISS/_git/augloop-workflows sidequest.root C:\s
sd config repo-defaults set -p https://dev.azure.com/office/ISS/_git/augloop-workflows sidequest.setup off
sd config repo-defaults set -p https://dev.azure.com/office/ISS/_git/augloop-workflows sidequest.sparse .scopes,.yarn,plugins/.augloop,workflows/odsp-copilot,workflows/copilot-licensing,workflows/sharepoint-knowledge-agent,workflows/odsp-agent-runtime
sd config repo-defaults list -p
sd config repo-defaults apply -n
```

Known keys:

| Key | Meaning |
| --- | --- |
| `user.name` | User name for pack metadata and Git commit identity. |
| `user.email` | User email passed to Git commit creation. |
| `pack.client` | Client name written to the DPK manifest `Client` header. |
| `sidequest.enabled` | Whether sidequest capabilities are available in the repository. Default: `true`. Set to `false` to block creation and state-advancing commands. Read and cleanup commands remain available and report `enabled: false`, so existing sidequests are not stranded. |
| `sidequest.root` | Directory under which `sd sidequest start` places sidequest worktrees (`<sidequest.root>/<name>`). Unset defaults to the global `~/.sd/sidequests` dir; on Windows, an over-budget configured or default root auto-uses `<drive>:\s` when it fits legacy `MAX_PATH`. See [`SIDEQUEST.md`](./SIDEQUEST.md). |
| `sidequest.setup` | Dependency bootstrap mode for `sd sidequest start`: `auto` (default; install when a Node project is detected), `install` (force; fail loud if undetectable), or `off`. Overridden per run by `-s`. See [`SIDEQUEST.md`](./SIDEQUEST.md). |
| `sidequest.sparse` | Comma-separated repo-relative paths used by `sd sidequest start` when `-z` is omitted, for example `src,docs`. Empty segments are rejected before a sidequest is registered. Explicit `-z <paths...>` wins over this config value. See [`SIDEQUEST.md`](./SIDEQUEST.md). |
| `sidequest.finishCheck` | Gate `sd sidequest finish` on a check that must pass before the fold touches the origin: unset/`off` (default; no gate), `auto` (run the detected package-manager test script; skip loudly if none), or an explicit command split on whitespace (for example `npm run ci`). The repository also provides `npm run perf-gate` as an opt-in performance-gate example; it compares the sidequest candidate with its origin tip at the default 1.05 ratio. See [`SIDEQUEST.md`](./SIDEQUEST.md). |
| `journal.undo.maxEntries` | Maximum retained undo operations before oldest-first eviction. Default: `50`. |
| `journal.undo.maxBytes` | Maximum measured bytes across retained undo snapshots before oldest-first eviction. Default: `1073741824` (1 GiB). |
| `journal.undo.minEntries` | Minimum newest undo operations preserved even when count or byte limits are exceeded. Default: `10`. |
| `lifecycleHooks.enabled` | Whether `sd` runs the repo's own lifecycle hooks at a verb boundary: `post-merge` after `sd pull`/`sd sync` fast-forwards and `post-checkout` after `sd stream create <name>`, `sd stream switch <name>`, or deletion of the current named stream moves the worktree. Default: `true`. Set to `false` to disable them for the repo; `-k` skips them for a single command. See [`GIT-INTERLOCK.md`](./GIT-INTERLOCK.md). |
| `grits.enabled` | Whether non-config commands load the optional `@supermem613/grits` package and route git argv through its published `git` PAL. Profile-only. Default: `false`. Workspace values are ignored, and workspace mutations are rejected. Unmapped argv or a PAL error writes `soda: grits: …` to stderr immediately and falls back to a real git subprocess, which still writes `soda: git spawn: git …`. `git config --list` and `git ls-files -s` have no PAL slots; soda reads config files and the worktree index in-process instead. |

For local dogfood, build, install, link, enable, and smoke-test the default
`~/repos/grits` checkout with one command:

```bash
npm run dogfood:grits:on
npm run dogfood:grits:off
```

Pass another grits checkout path after `--` when needed. The setup command uses
a temporary package tarball and does not save grits to soda's package metadata.
The off command disables the profile setting but keeps the local installation
and Soda link available for quick re-enabling.

Every `sd config` command emits the standard JSON envelope. Use `-g`
to see whether a value came from built-in defaults, profile config, workspace
config, or Git bootstrap.

`sd config migrate` copies Git's existing `user.name`, `user.email`, and legacy
`soda.client` values into soda config for the selected scope.
`-p` selects profile config and `-e` selects workspace config.
With neither selector, migration defaults to workspace config.

Rust rejects an `includeIf.hasconfig`-included Git config file when it contains a
`remote.*.url` entry and reports `remote URL entries in hasconfig-included Git config are not supported: <path>`.
This differs from the TypeScript fallback.

## Profile repo defaults

Profile config can define `repoDefaults` templates keyed by repository URI. During
`sd init`, `sd clone`, and `sd connect`, matching defaults are copied into the
new workspace config only when that workspace key is missing.

Use `sd config repo-defaults` to manage these templates without editing
`~/.sd/config.json` directly:

```bash
sd config repo-defaults set -p <match> <key> <value>
sd config repo-defaults list -p
sd config repo-defaults unset -p <match> <key>
sd config repo-defaults remove -p <match>
sd config repo-defaults apply -n
sd config repo-defaults apply
```

`apply` uses the current repo's remote URI, merges every matching profile
template, and writes only missing workspace values. Existing workspace values are
reported as `skip-existing` and are never overwritten. `-n` reports
`would-apply` and `skip-existing` records without writing workspace config.

```json
{
  "version": 1,
  "repoDefaults": [
    {
      "match": "github.com/supermem613/*",
      "values": {
        "sidequest.root": "C:\\s",
        "sidequest.setup": "off"
      }
    },
    {
      "match": "https://github.com/supermem613/soda.git",
      "values": {
        "sidequest.sparse": "src,docs"
      }
    }
  ]
}
```

Matching normalizes HTTPS, SSH, and Azure DevOps Git URLs by stripping protocol
and trailing `.git`. A `*` matches exactly one path segment, so
`github.com/supermem613/*` matches `github.com/supermem613/soda` but not deeper
paths. All matching entries are merged in order, with later entries overriding
earlier entries before missing values are written to the workspace.

Slice 1 allows only `sidequest.root`, `sidequest.setup`, and `sidequest.sparse`.
Command-like settings such as `sidequest.finishCheck` are intentionally not
inherited.

For Augloop, seed profile defaults with the canonical Azure DevOps HTTPS URL:

```bash
sd config repo-defaults set -p https://dev.azure.com/office/ISS/_git/augloop-workflows sidequest.root C:\s
sd config repo-defaults set -p https://dev.azure.com/office/ISS/_git/augloop-workflows sidequest.setup off
sd config repo-defaults set -p https://dev.azure.com/office/ISS/_git/augloop-workflows sidequest.sparse .scopes,.yarn,plugins/.augloop,workflows/odsp-copilot,workflows/copilot-licensing,workflows/sharepoint-knowledge-agent,workflows/odsp-agent-runtime
sd config repo-defaults apply -n
sd config repo-defaults apply
```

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

Native commands also accept the legacy routing-only workspace record
`{"profileDir":"<path>"}`. A read preserves its bytes and applies normal setting
defaults. The record cannot contain unversioned settings. An explicit native
version still uses strict native validation. A native settings update retains
`profileDir` and writes the current config version, so the workspace keeps its
profile route.

### Sidequest config compatibility

Native 1.1.1 reads null optional sidequest values without rewriting them on
read, and omits unset sidequest fields when it writes config. Native 1.1.0 can
write null fields that legacy JavaScript 0.50.7 rejects. Reads alone do not
migrate the config.

For an existing workspace whose configured `sidequest.enabled` value is the
string `false`, an explicit same-value rewrite removes null sidequest fields
while preserving other populated settings. This is not a general migration for
incompatible keys. Obtain authorization before changing a target checkout.
Check that `sd -V` reports native 1.1.1 or later; if `PATH` selects an older
binary, use the newly built native binary explicitly. Then run:

```bash
sd config get sidequest.enabled
```

Only if that confirms the workspace value is already the string `false`, run:

```bash
sd config set sidequest.enabled false
```

The rewrite preserves pending merge transaction state and resolved file bytes.
Retry the original continuation entrypoint only after confirming the pending
transaction origin is `remote-pull`; a `remote-pull` continuation is local-only.

Effective values resolve in this order:

```text
built-in defaults < profile < workspace < command-line override
```

`sd config list` and `sd config get` always return the net resolved
configuration, including built-in defaults and Git bootstrap values, even when
profile or workspace config files do not exist:

- With no scope flag: resolves net config up to workspace inside a repository,
  or up to profile when run outside a repository.
- With `-p`: resolves net config up to profile scope (built-in defaults,
  system/global Git bootstrap, and `~/.sd/config.json`), excluding workspace
  overrides.
- With `-e`: resolves net config up to workspace scope (requires a repository
  worktree).

`update.sourceRoot` is a profile-only exception. Workspace values do not affect
it, and workspace `set` or `unset` operations are rejected. `update.sourceRoot`
is unset by default.

When soda has no value for `user.name`, `user.email`, or `pack.client`, it can
bootstrap from Git's `user.name`, `user.email`, and legacy `soda.client` keys.
That Git read is compatibility only; once a value exists in soda config, soda
owns the setting.

## Commands

```bash
sd config list -s
sd config get user.name
sd config set user.email me@example.com -p
sd config set pack.client MY-CLIENT
sd config set push.blocked true
sd config get sidequest.enabled
sd config set sidequest.enabled false
sd config set sidequest.setup off
sd config set pull.integrationMode merge
sd config set sidequest.integrationMode rebase
sd config set sidequest.finishMode preserve
sd config set sidequest.sparse src,docs
sd config set journal.undo.maxEntries 100
sd config get doctor.indexLockStaleHours
sd config set doctor.indexLockStaleHours 48
sd config set doctor.indexLockStaleHours 48 -p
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
| `push.blocked` | Blocks `sd push`, `sd sync`, and `sd repair -p`, including previews. Default: `false`. The repo value is shared by every linked worktree and sidequest. Pull, local conflict resolution, merge continuation, and local commits remain available. |
| `commit.blocked` | Blocks every new Soda-created commit. Default: `false`. The repo value is shared by every linked worktree and sidequest. Existing commits can still be imported, selected, or published, subject to `push.blocked`. |
| `pull.integrationMode` | How `sd pull` and `sd sync` join new local and remote commits on the default stream: `rebase` (default) replays the local commits on the remote tip, and `merge` adds a two-parent merge commit. `-M <mode>` on either command overrides it once. Named streams do not use it. See [`STREAMS.md`](./STREAMS.md). |
| `sidequest.enabled` | Whether sidequest capabilities are available in the repository. Default: `true`. Set to `false` to block creation and state-advancing commands. Read and cleanup commands remain available and report `enabled: false`, so existing sidequests are not stranded. |
| `sidequest.root` | Directory under which `sd sidequest start` places sidequest worktrees (`<sidequest.root>/<name>`). Default: `~/.sd/sidequests`; on Windows, an over-budget configured or default root auto-uses `<drive>:\s` when it fits legacy `MAX_PATH`. See [`SIDEQUEST.md`](./SIDEQUEST.md). |
| `sidequest.setup` | Dependency bootstrap mode for `sd sidequest start`: `auto` (default; install when a Node project is detected), `install` (force; fail loud if undetectable), or `off`. Overridden per run by `-s`. See [`SIDEQUEST.md`](./SIDEQUEST.md). |
| `sidequest.integrationMode` | New local sidequests save `rebase` (default) or `merge` at start. `sd sidequest start -M <mode>` overrides it once. Rebase refresh replays each local commit. Merge keeps the two-parent finish. Entries without this field use merge. PR-backed starts do not use either mode setting. |
| `sidequest.finishMode` | New local rebase sidequests save `squash` (default, one commit) or `preserve` (keep the rebased commits) at start. Later config changes do not affect that sidequest. Older rebase entries without this field use `preserve`. Override one finish with `-F squash` or `-F preserve`. See [Sidequest finish](./SIDEQUEST.md). |
| `sidequest.sparse` | Comma-separated repo-relative paths used by `sd sidequest start` when `-w` is omitted, for example `src,docs`. Empty segments are rejected before a sidequest is registered. Explicit `-w <path>` values win over this config value. See [`SIDEQUEST.md`](./SIDEQUEST.md). |
| `sidequest.finishCheck` | Configure a check before a sidequest fold: `off` (default), `auto` (detect a managed JavaScript project's test script), or an explicit command such as `cargo xtask ci`. The native core cannot launch finish-check processes and reports an error when a process is required. Run checks manually. See [`SIDEQUEST.md`](./SIDEQUEST.md). |
| `journal.ringMaxBytes` | Local journal ring buffer size cap in bytes. Default: `16777216` (16 MiB). |
| `journal.segmentMaxBytes` | Local journal segment rotation size in bytes. Default: `4194304` (4 MiB). |
| `journal.outputPreviewCapBytes` | Cap in bytes on stdout/stderr preview stored per journal event. Default: `32768` (32 KiB). |
| `journal.undo.maxEntries` | Maximum retained undo operations before oldest-first eviction. Default: `25`. |
| `journal.undo.maxBytes` | Maximum measured bytes across retained undo snapshots before oldest-first eviction. Default: `134217728` (128 MiB). |
| `journal.undo.minEntries` | Minimum newest undo operations preserved even when count or byte limits are exceeded. Default: `10`. |
| `lifecycleHooks.enabled` | Whether `sd` runs the repo's own lifecycle hooks at a verb boundary: `post-merge` after `sd pull`/`sd sync` changes the default stream (fast-forward, merge, or rebase) and `post-checkout` after `sd stream create <name>`, `sd stream switch <name>`, or deletion of the current named stream moves the worktree. Default: `true`. Set to `false` to disable them for the repo; `-k` skips them for a single command. See [`GIT-INTERLOCK.md`](./GIT-INTERLOCK.md). |
| `doctor.indexLockStaleHours` | Minimum last-write age in hours for stale Git index-lock repair and Windows reference-lock recovery. Default: `24`. Accepts positive whole hours representable in seconds. Workspace overrides profile; `unset` restores the inherited value. Reference recovery additionally requires an empty regular file, exclusive access, unchanged file identity and timestamp, and no known live or other-host owner. Anonymous reference locks remain intact on other platforms. Age alone does not prove that an index-lock writer has stopped. A paused writer can resume after index-lock removal. |
| `remote.trace.enabled` | Enable remote transport tracing. Default: `false`. |
| `remote.trace.path` | Output path for remote transport trace logs. Profile-only. Default: `~/.sd/traces`. |
| `update.sourceRoot` | Explicit absolute path to the Soda source checkout used by `sd update` ahead of compile-time build provenance and executable-directory lookup. `sd update` never probes the current working directory. Profile-only. Unset by default. Workspace values are ignored, and workspace mutations are rejected. When set to an invalid or non-Soda path, `sd update` fails loudly instead of falling back. |

Every `sd config` command emits the standard JSON envelope. Use `-s`
to see whether a value came from built-in defaults, profile config, workspace
config, or Git bootstrap.

## Blocking pushes

```bash
sd config set push.blocked true
sd config get push.blocked -s
sd config set push.blocked false
```

The workspace value for `push.blocked` lives in the main repository's
`.sd/config.json`, found through the common Git directory. Reading, listing,
setting, or unsetting this key from a linked worktree uses that same file.
Other workspace keys retain their checkout-local scope. Profile defaults
still apply, and `unset` restores the inherited value.

When blocked, push and sync fail before fetching or reconciling remote work.
Publishing repair also fails before it changes local or remote state.
There is no force or hook-skip bypass. The native transport checks the setting
again before publication. Use `sd pull`, `sd resolve`, `sd continue`, and
`sd submit` for local work. Ordinary `sd repair` without `-p` remains available.

This is an `sd` guard, not remote access control. The existing managed Git
interlock is unchanged.

## Blocking commit creation

```bash
sd config set commit.blocked true
sd config get commit.blocked -s
sd config set commit.blocked false
```

This key uses the main repository's `.sd/config.json` for get, list, set, and
unset from every linked worktree and sidequest. Profile defaults still apply.
An explicit repository `false` overrides an inherited `true`. Unset restores
inheritance and does not necessarily allow commits.

When true, the setting blocks submit, merge continuation, clean remote merges,
named-stream rebases, commit-producing sidequest refresh and finish, and stream
compact execution. The native writers check the effective policy again before
each commit. There is no force or hook-skip bypass. Invalid or unreadable
configuration produces an error instead of allowing creation.

Fetch and import, fast-forward moves to existing commits, previews, no-ops,
pending changelist changes and description rewording, conflict preparation and
resolution, abort and recovery, and configuration changes remain available.
Submit still closes files that already match HEAD and returns its existing
no-new-commit error. Publishing existing commits remains available unless
`push.blocked` also blocks it. The two policies are independent.

Commit-producing workflows check the policy before their protected local
changes. Pull or sync may have already fetched objects and updated
remote-tracking references before refusal. This is an operational Soda guard,
not access control: it does not block raw Git or provide an atomic freeze when
configuration changes during an operation. Earlier commit objects can remain.

`sd config migrate` copies Git's existing `user.name`, `user.email`, and legacy
`soda.client` values into soda config for the selected scope.
`-p` selects profile config and `-e` selects workspace config.
With neither selector, migration defaults to workspace config.

Rust rejects an `includeIf.hasconfig`-included Git config file when it contains a
`remote.*.url` entry and reports `remote URL entries in hasconfig-included Git config are not supported: <path>`.
This differs from the TypeScript fallback.

## Profile repo defaults

Profile config can define `repoDefaults` templates keyed by repository URI. Run
`sd config repo-defaults apply` in a repository to copy the matching defaults into
its workspace config. `sd init`, `sd clone`, and `sd connect` do not copy them.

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

`apply` uses the URL of the `origin` remote, merges every matching profile
template, and writes only missing workspace values as `applied`. Existing workspace values are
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
user name, port, and trailing `.git`, and it ignores case. A `*` matches exactly one path segment, so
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

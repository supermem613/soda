# Configuration, hooks, diagnostics, and maintenance

## Configuration (`sd config`)

Soda stores versioned JSON config in two scopes:

| Scope | Flag | File | Purpose |
| --- | --- | --- | --- |
| Profile | `-p` | `~/.sd/config.json` | User-wide identity, defaults, and repo-defaults |
| Workspace | `-e` | `<repo>/.sd/config.json` | Repo-local identity, policy, and sidequest settings |

Resolution precedence:

```text
built-in defaults < profile < workspace < CLI override
```

When soda has no value for `user.name`, `user.email`, or `pack.client`, it falls
back to Git (`user.name`, `user.email`, `soda.client`) until soda owns a value.

### Config commands

```text
sd config [list] [-p|-e] [-s]           # list net resolved config even without files (-p up to profile, -e up to workspace, no flag works outside repos; -s shows scope & file)
sd config get <key> [-p|-e] [-s]        # read one net resolved key (-p up to profile, -e up to workspace, no flag works outside repos)
sd config set <key> <value> [-p|-e]     # write one key (default scope: workspace)
sd config unset <key> [-p|-e]           # remove one key
sd config path [-p|-e]                  # show config file path(s)
sd config migrate -p|-e                 # migrate compatible Git identity/client config into soda
```

### Ephemeral CLI overrides (`-g`)

Pass one or more `-g <key>=<value>` switches **before** the subcommand to
override configuration for a single invocation without writing to disk. Later
`-g` entries win when the same key is repeated.

```text
sd -g profile.home=/tmp/sd-home status                     # override ~/.sd home directory for one invocation
sd -g user.name="Ada Lovelace" config get user.name -s     # ephemeral override (scope: "cli") reported by -s
sd -g pack.client=CI-RUNNER -g sidequest.setup=off sidequest start fix-1
```

Rules:

- Must appear before the subcommand. `-g` has no other meaning. Use `-s` on
  `sd config get` and `sd config list` to see the source of a value.
- `profile.home=<dir>` sets the profile home directory (`~/.sd`) for that
  invocation (replacing the removed `--home` flag).
- Rejects repository policy locks (`push.blocked`, `commit.blocked`) and
  the profile-only key (`update.sourceRoot`).

### Repo-defaults (`sd config repo-defaults`)

Stored in profile config (`-p` required). Matches repositories by URL/pattern
and supports `sidequest.root`, `sidequest.setup`, and `sidequest.sparse`:

```text
sd config repo-defaults list -p
sd config repo-defaults set -p <match> <key> <value>
sd config repo-defaults unset -p <match> <key>
sd config repo-defaults remove -p <match>
sd config repo-defaults apply [-n]            # copy matching defaults into this workspace
```

`apply` matches the `origin` URL and writes only missing workspace values. `init`,
`clone`, and `connect` do not copy the defaults.

### Configuration keys

| Key | Scope / Default | Meaning |
| --- | --- | --- |
| `user.name` | Git fallback | Author/committer and pack user name |
| `user.email` | Git fallback | Author/committer email |
| `pack.client` | Git fallback | Client name written to DPK `Client` header |
| `push.blocked` | Repo policy / `false` | Blocks `sd push`, `sd sync`, `sd repair -p` (incl. previews) across all worktrees/sidequests |
| `commit.blocked` | Repo policy / `false` | Blocks every new soda-created commit across all worktrees/sidequests |
| `pull.integrationMode` | `rebase` | Diverged `sd pull` or `sd sync` on the default stream: `rebase` or `merge` (overridden by `-M`) |
| `sidequest.enabled` | Repo policy / `true` | Set `false` to block `start`/`finish`/`refresh`/`recover` and sidequest `sync`; read/cleanup remain allowed |
| `sidequest.root` | `~/.sd/sidequests` | Base directory for new sidequest worktrees (Windows auto-uses `<drive>:\s` if over `MAX_PATH`) |
| `sidequest.setup` | `auto` | Dependency bootstrap on start: `auto`, `install`, or `off` (overridden by `-s`) |
| `sidequest.integrationMode` | `rebase` | New local starts save `rebase` (replay on refresh) or `merge` (two-parent finish). Override one start with `-M`. Entries without the field use merge. |
| `sidequest.finishMode` | `squash` | New local rebase starts save `squash` (one commit) or `preserve` (keep each commit). Older rebase entries without the field preserve. Override one finish with `-F squash` or `-F preserve`. |
| `sidequest.sparse` | unset | Comma-separated repo-relative sparse paths for start (overridden by `-w`) |
| `sidequest.finishCheck` | `off` | Pre-fold check: `off`, `auto`, or an explicit command |
| `journal.ringMaxBytes` | `67108864` (64 MiB) | Local journal ring buffer size cap |
| `journal.segmentMaxBytes` | `4194304` (4 MiB) | Local journal segment rotation size |
| `journal.outputPreviewCapBytes` | `32768` (32 KiB) | Cap on stdout/stderr preview stored per journal event |
| `journal.undo.maxEntries` | `50` | Max retained undo operations before oldest-first eviction |
| `journal.undo.maxBytes` | `1073741824` (1 GiB) | Max retained undo snapshot bytes |
| `journal.undo.minEntries` | `10` | Minimum newest undo operations always preserved |
| `lifecycleHooks.enabled` | `true` | Run repo `post-merge` / `post-checkout` hooks at verb boundaries (`-k` skips once) |
| `doctor.indexLockStaleHours` | `24` | Min age in hours before `doctor` removes a Git lock without a live owner. Unset on Windows: 5 minutes, after proof that no process has it open |
| `remote.trace.enabled` | `false` | Enable remote transport tracing |
| `remote.trace.path` | `~/.sd/traces` | Profile-only output path for remote transport trace logs |
| `update.sourceRoot` | Profile-only / unset | Explicit absolute Soda source checkout path for `sd update` outside a checkout (rejected in workspace scope) |

## Managed hooks and raw-Git interlock (`sd hooks`, `sd dev git-interlock`)

Adopted repos install managed hooks under `.sd/git-hooks` so raw `git commit`
and `git push` fail with guidance to use `sd submit` or `sd push`. The next
context-building `sd` command automatically re-points `core.hooksPath` if
another manager stole the slot (`sd status`, `sd doctor`, and `sd hooks status`
never auto-reconcile).

```text
sd hooks status                                 # inspect live managed-hooks state without auto-reconcile
sd hooks rebind -o <external-backup-file>       # back up and rebind valid copied hook provenance after a checkout copy
sd doctor fix                                   # restore missing hook files or rebind after an intact repo move
sd doctor fix -p <hook-dir> -o <backup.zip>     # recover managed hooks using an explicit fresh user-hook baseline
```

Local developer bypass (explicit, reversible, reported by `sd doctor`):

```text
sd dev git-interlock status                     # check bypass state
sd dev git-interlock disable -d "<reason>"      # temporarily disable raw-Git interlock locally
sd dev git-interlock enable                     # re-enable raw-Git interlock
```

## Performance breakdown (`-z`, `sd dev perf`)

`-z` returns a performance report (`schemaVersion` 1) in the top-level `performance`
field of the JSON result, on success and on error. It writes no file. Sticky capture
leaves the result unchanged, writes report files under `<repo>/.sd/perf/`, and prints
each path to stderr. `-z` always returns JSON. Text output, such as `-h` or a piped `sd tdiff`,
moves to `data.text`. An interactive `sd tdiff -z` returns the result when the session ends:

```text
sd status -z            # read .performance in the result (works on any command, with no setup)
sd dev perf on          # sticky: write a report file for every sd command
sd dev perf status      # check sticky capture state
sd dev perf off         # turn sticky capture off
```

`-z` has one meaning on every command and needs no `sd dev perf on`. Use sticky capture
only when you cannot add `-z`, such as for commands that a script or hook runs, or to
catch a command that is slow only sometimes.

Inspect `phases` (`runtime:build-context`, `runtime:command`, `submit:<step>`,
`reconcile:<step>`, `snapshot:<step>`, `git:<verb>`) and `events` in the report. Sort `phases` by `selfMs` to find the slow step. `selfMs` excludes child
phases. `depth` gives the nesting. `count` gives the number of iterations that
one phase sums, such as one per file. `maxMs` is the slowest of these iterations.

Compare the time with `events`, which count files and bytes (`status:tracked-files`,
`git:folders-read`, `moves:edited`, `diff:bytes-read`, `checkout:files`). A long phase with little work waits
for something else, such as a virus scanner. When a status scan takes more than 500 ms,
`status:files-read-again` counts the files with an old size or time in the Git index.

## Maintenance, diagnostics, and surface discovery

```text
sd report create                # create diagnostic zip bundle from journal in system temp
sd report inspect <zip>         # summarize a diagnostic zip bundle as JSON
sd update                       # self-update: sync, build, and install the Rust sd binary
sd update -n                    # preview: checkout path and whether installed sd is current; changes nothing
sd schema                       # emit full machine-readable command & type catalog
sd schema -s                    # compact summary: version, command count, command paths
sd schema <command...>          # emit schema for specific command path(s)
sd help [topic]                         # human-readable help for a command or topic
sd -g <key>=<value> <command...>        # ephemeral config override before command (repeatable; e.g. profile.home=<dir>; rejects push.blocked/commit.blocked and profile-only keys)
```

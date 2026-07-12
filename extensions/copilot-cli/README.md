# soda Copilot CLI extension

Ships the git-safety hook that hard-denies agent-issued raw git writes in
sd-managed repos, so the changelist model stays authoritative even when an
agent reaches for git directly.

## What it does

The Copilot CLI invokes hooks before it runs a tool. This extension registers
one script against two events:

- `preToolUse` — raw `git ...` typed as a shell command.
- `preMcpToolCall` — a parametrized MCP call such as an atrium `run` with
  `tool: "git"`. This path was previously ungated because only `preToolUse`
  was registered, so parametrized git writes bypassed enforcement entirely.

For each call the hook classifies the git subcommand as read-only or mutating,
detects whether the effective repo is sd-managed purely from the filesystem
(no git spawn, no `sd` spawn, so it adds no measurable latency), and denies
mutating git in sd-managed repos. Read-only git, non-git directories, and
plain git repos are always allowed.

The sole bypass is the soda developer marker written by
`sd dev git-interlock disable`; `sd doctor` reports when it is active. There is
no approval cache, no experimental-mode defer, and no allow-all path.

## Files

- `hooks/git-safety.json` — hook config template registering both events. The
  installer resolves its `<EXTENSION_HOOKS_DIR>` placeholder to this repo's
  hooks directory.
- `hooks/git-safety.ps1` — the enforcing implementation (Windows/PowerShell).
- `hooks/git-safety.sh` — bash twin. Currently a Not-Implemented, fail-open
  stub. A full bash port is a tracked gap; on non-Windows hosts this hook does
  not yet block git writes.

## Install

```
node extensions/copilot-cli/scripts/install-local.mjs
```

This installs by redirection, not by copying. The Copilot CLI auto-discovers
hook definition `*.json` files in the shared `~/.copilot/hooks` directory, and a
hook is just a shell command plus a file path, so the installer writes only the
registration (`git-safety.json`) there, with its commands pointing straight at
this repo's `hooks/git-safety.ps1` / `hooks/git-safety.sh`. Editing the script
in the repo goes live on the next hook invocation with no reinstall, because
every invocation reads the repo file fresh. This mirrors the grease/backlog
extension shims: a small pointer lives under `~/.copilot`, the real
implementation stays in `~/repos`. The one tradeoff is that the checkout must
stay put; if it moves, rerun the installer to refresh the baked-in path.

Unrelated hooks already in that directory (for example the eidos `uatu`
session-end hook) are left untouched. Any registration it replaces is renamed to
`<name>.bak-<timestamp>`, never deleted. Legacy-path `git-safety.ps1` /
`git-safety.sh` copies from earlier copy-based installs are refreshed in place
with the current repo content as a compatibility bridge: a session that was
already running cached the old registration pointing at those files, so deleting
them would make its hook fail closed on every command until restart. New sessions
ignore the copies and run the repo script directly. The superseded approval-cache
artifacts from the legacy hook (`git-safety-approve.*`, `git-safety-approvals`)
are retired to timestamped backups so they can no longer grant a bypass. Restart
the Copilot CLI afterward so it reloads the hooks.

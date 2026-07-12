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

- `hooks/git-safety.json` — hook config registering both events.
- `hooks/git-safety.ps1` — the enforcing implementation (Windows/PowerShell).
- `hooks/git-safety.sh` — bash twin. Currently a Not-Implemented, fail-open
  stub. A full bash port is a tracked gap; on non-Windows hosts this hook does
  not yet block git writes.

## Install

```
node extensions/copilot-cli/scripts/install-local.mjs
```

This installs this extension's hook files (`git-safety.json`, `git-safety.ps1`,
`git-safety.sh`) into the shared `~/.copilot/hooks` directory one file at a
time. It prefers a per-file symlink so updates arrive with a normal pull; on
hosts where an unprivileged symlink is refused (typically Windows without
Developer Mode) it copies instead and asks you to rerun the script after a pull
to pick up updates. Unrelated hooks already in that directory (for example the
eidos `uatu` session-end hook) are left untouched. Any file it replaces is
renamed to `<name>.bak-<timestamp>`, never deleted. The superseded approval-cache
artifacts from the legacy hook (`git-safety-approve.*`, `git-safety-approvals`)
are retired to timestamped backups so they can no longer grant a bypass. Restart
the Copilot CLI afterward so it reloads the hooks.

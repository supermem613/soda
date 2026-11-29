# Soda for Obsidian

Soda for Obsidian is a Windows desktop-only plugin that keeps the installed
`sd` command authoritative. It runs only while Obsidian is open. There is no
daemon, so all activity stops when Obsidian closes.

## Build and install

On Windows, build and install the plugin in one step:

```powershell
.\install-plugin.ps1 -VaultPath C:\path\to\vault
```

The script installs package dependencies without creating a package lock,
builds `main.js`, and delegates vault validation and file copying to the Node
installer. You can also build with `node esbuild.mjs` or run
`node extensions/obsidian/scripts/install-local.mjs --vault <path>` after a
build.

Set `sdPath` to `sd` or to the full executable path. A full path is required
when the Obsidian host does not inherit the terminal `PATH`. Set
`submitDescription` to the non-empty text used for submits.

Automatic sync runs every 5 minutes by default. Each automatic run first
submits pending default-changelist work, then syncs. Configure the cadence with
`syncIntervalMinutes`; set it to `0` to disable automatic sync. The plugin
stores the last successful sync timestamp in machine-local storage (outside
tracked `data.json`), catches up overdue work when Obsidian reopens, and
schedules the next run only after the current run finishes. The status bar
shows one live countdown, for example `Soda · sync in 4m`, or
`Soda · syncing...` while a run is in progress.

## Commands and status

- `soda-obsidian:submit-now` (`Submit now`) reads status and submits the default
  changelist when work exists. It shows a start notice immediately and a final
  result notice when the command finishes.
- `soda-obsidian:sync-now` (`Sync now`) reads status and syncs through the same
  serialized coordinator, with the same immediate and final feedback.
- `soda-obsidian:run-diagnostics` (`Run diagnostics`) reports the resolved
  executable, CLI version, capability verdict, status summary, every `sd` call,
  and its measured duration. This is the full diagnostics report; durations are
  observations, not thresholds.

Double-click an active sync countdown to pause automatic sync, or right-click
the status bar item to open a context menu with `Submit and sync now`, `Submit
now`, and `Pause sync` (only when automatic sync is active), `Resume sync`, or
`Retry sync`. Both `Submit and sync now` and `Submit now` bypass an active
pause: a user pause stays paused after a forced run, while a failure pause
clears and resumes automatic sync on a successful forced run. `Retry sync`
clears the failure pause and immediately starts a submit-and-sync run. A user
pause shows `sync paused` with a compact `Resume` action; a normal countdown
has no Resume action. Setup, version, conflict, and blocked failures instead
show `sync blocked · <reason>` with a `Retry` action. Hover the blocked status
or its action for the full failure text. A classified failure emits one Notice
when the automation transitions to blocked, while the visible status remains
compact, for example `Soda · sync blocked · <reason>`.

Development dependencies:

- Package `esbuild` bundles the plugin into the JavaScript file Obsidian loads.
- Package `obsidian` provides the plugin API and TypeScript declarations.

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
installer. You can also build with `node esbuild.mjs`, install from the
repository root with `npm run obsidian:install -- --vault <path>`, or run
`node extensions/obsidian/scripts/install-local.mjs --vault <path>` after a
build.

Set `sdPath` to `sd` or to the full executable path. A full path is required
when the Obsidian host does not inherit the terminal `PATH`. Set
`submitDescription` to the non-empty text used for submits. Observe-only mode
is controlled by `observeOnly` and defaults to true, so initial dogfood runs
report intended actions without changing the vault.

## Commands and status

- `soda-obsidian:submit-now` (`Submit now`) reads status and submits the default
  changelist when work exists.
- `soda-obsidian:sync-now` (`Sync now`) reads status and syncs through the same
  serialized coordinator.
- `soda-obsidian:run-diagnostics` (`Run diagnostics`) reports the resolved
  executable, CLI version, capability verdict, status summary, and measured
  duration of each `sd` call. Durations are observations, not thresholds.

Setup, version, conflict, and blocked failures pause the affected automation
and show the reason in the status surface. Use its Resume action after fixing
the cause. The status also shows the last outcome and successful submit and
sync times.

Development dependencies:

- Package `esbuild` bundles the plugin into the JavaScript file Obsidian loads.
- Package `obsidian` provides the plugin API and TypeScript declarations.
- Root `obsidian` lets the repository TypeScript installation check this
  package without a package-local install.

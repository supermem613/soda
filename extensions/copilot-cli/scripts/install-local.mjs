import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

// Installs the soda Copilot CLI git-safety hook by REDIRECTION, not by copying.
//
// The Copilot CLI auto-discovers hook definitions dropped as *.json files in
// the shared ~/.copilot/hooks directory. Unlike JS extensions, a hook is just
// a shell command plus a file path, so nothing has to be copied: the command
// can point straight at the enforcing script inside this repo checkout. This
// installer therefore writes ONLY the registration (git-safety.json) into
// ~/.copilot/hooks, with its commands pointing at this repo's
// hooks/git-safety.{ps1,sh}. Editing the script in the repo then goes live on
// the next hook invocation with no reinstall, because every invocation reads
// the repo file fresh. This mirrors the grease/backlog extension shims: a small
// pointer lives under ~/.copilot, the real implementation stays in ~/repos.
//
// The repo must stay at its current path. If the checkout moves, rerun this
// script so the baked-in path is refreshed.
//
// ~/.copilot/hooks is a SHARED namespace: other tools (for example the eidos
// uatu session-end hook) drop their own hook files there. This installer only
// writes and retires files this extension owns and never touches anything else.
//
// Earlier installs COPIED git-safety.ps1/.sh into ~/.copilot/hooks. Those stale
// copies are retired to timestamped backups so they can never shadow the repo
// script. The legacy dotfiles hook shipped an approval-cache mechanism this
// extension deliberately drops; its leftover files are retired the same way.

const extensionRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const hooksSource = path.join(extensionRoot, "hooks");
const copilotDir = path.join(os.homedir(), ".copilot");
const hooksDir = path.join(copilotDir, "hooks");

// The registration template placeholder the installer resolves to this repo's
// hooks directory. Forward slashes work for both PowerShell -File and bash on
// every host, so the baked path uses them even on Windows.
const HOOKS_DIR_TOKEN = "<EXTENSION_HOOKS_DIR>";
const hooksSourceForward = hooksSource.split(path.sep).join("/");

// Stale artifacts to retire from ~/.copilot/hooks: the removed approval-cache
// mechanism. Never keep, never silently delete: rename to a timestamped backup.
const RETIRE = [
  "git-safety-approve.ps1",
  "git-safety-approve.sh",
  "git-safety-approvals",
];

// Scripts to refresh in place at the legacy ~/.copilot/hooks path. The redirect
// registration points NEW sessions at the repo script, but a session that was
// already running cached an older registration that pointed here. Deleting these
// out from under such a session makes its hook command target a missing file and
// fail closed on every tool call. So instead of retiring them, overwrite them
// with the current repo content: a harmless compatibility bridge that keeps
// already-running sessions working until they restart, after which nothing reads
// them. New sessions always run the repo script directly via the redirect.
const COMPAT_SCRIPTS = ["git-safety.ps1", "git-safety.sh"];

const templatePath = path.join(hooksSource, "git-safety.json");
if (!fs.existsSync(templatePath)) {
  throw new Error(`registration template not found at ${templatePath}`);
}

fs.mkdirSync(hooksDir, { recursive: true });

const ts = timestamp();
const notes = [];

// Build the resolved registration and fail loudly if it is not valid JSON.
const template = fs.readFileSync(templatePath, "utf8");
const registration = template.split(HOOKS_DIR_TOKEN).join(hooksSourceForward);
JSON.parse(registration);

const destRegistration = path.join(hooksDir, "git-safety.json");
const existingRegistration = lstatOrNull(destRegistration);
if (existingRegistration) {
  const backup = `${destRegistration}.bak-${ts}`;
  fs.renameSync(destRegistration, backup);
  notes.push(`backed up existing git-safety.json -> ${path.basename(backup)}`);
}
fs.writeFileSync(destRegistration, registration);

// Refresh the legacy-path scripts in place so already-running sessions keep
// working (see COMPAT_SCRIPTS note). New sessions ignore these and run the repo
// script via the redirect.
for (const name of COMPAT_SCRIPTS) {
  const src = path.join(hooksSource, name);
  if (!fs.existsSync(src)) {
    continue;
  }
  const dest = path.join(hooksDir, name);
  fs.copyFileSync(src, dest);
  notes.push(`refreshed compat copy: ${name}`);
}

// Retire superseded approval-cache artifacts.
for (const name of RETIRE) {
  const p = path.join(hooksDir, name);
  if (lstatOrNull(p)) {
    const backup = `${p}.bak-${ts}`;
    fs.renameSync(p, backup);
    notes.push(`retired ${name} -> ${path.basename(backup)}`);
  }
}

console.log(`Installed git-safety registration into ${hooksDir}`);
console.log(`  redirected to repo hooks: ${hooksSourceForward}`);
for (const n of notes) {
  console.log(`  ${n}`);
}
console.log("The hook now runs the repo script directly. Edits to it go live with no reinstall.");
console.log("Legacy-path scripts were refreshed as a compat bridge for already-running sessions.");
console.log("If this checkout moves, rerun this script to refresh the baked path.");
console.log("Unrelated hooks in this directory were left untouched.");
console.log("Restart the Copilot CLI so it reloads the hooks.");

function lstatOrNull(p) {
  try {
    return fs.lstatSync(p);
  } catch {
    return null;
  }
}

function timestamp() {
  return new Date().toISOString().replace(/[:.]/g, "-");
}

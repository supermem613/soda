import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

// Installs the soda Copilot CLI git-safety hook into the user's shared
// ~/.copilot/hooks directory one file at a time. The CLI then loads
// git-safety.json (both the preToolUse and preMcpToolCall events) plus
// git-safety.ps1/.sh from this extension.
//
// ~/.copilot/hooks is a SHARED namespace: other tools (for example the eidos
// uatu session-end hook) drop their own hook files there. Linking the whole
// directory would shadow those unrelated hooks, so this installer links only
// the files this extension owns and never touches anything else.
//
// Link strategy per file: try a symlink so a later `git pull` updates the live
// hook with no reinstall. On hosts where an unprivileged symlink is refused
// (typically Windows without Developer Mode) it falls back to a plain copy and
// tells the user that updates then require rerunning this script.
//
// The legacy dotfiles hook shipped an approval-cache mechanism this extension
// deliberately drops. Its leftover files are retired to a timestamped backup so
// they stop granting a bypass, and are never silently deleted.

const extensionRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const hooksSource = path.join(extensionRoot, "hooks");
const copilotDir = path.join(os.homedir(), ".copilot");
const hooksDir = path.join(copilotDir, "hooks");

// Files the removed approval-cache mechanism left behind. Retire, never keep.
const RETIRE = ["git-safety-approve.ps1", "git-safety-approve.sh", "git-safety-approvals"];

if (!fs.existsSync(hooksSource)) {
  throw new Error(`hooks source not found at ${hooksSource}`);
}

fs.mkdirSync(hooksDir, { recursive: true });

const ts = timestamp();
const ownedFiles = fs
  .readdirSync(hooksSource, { withFileTypes: true })
  .filter((d) => d.isFile())
  .map((d) => d.name);

let linked = 0;
let copied = 0;
const notes = [];

for (const name of ownedFiles) {
  const src = path.join(hooksSource, name);
  const dest = path.join(hooksDir, name);
  const existing = lstatOrNull(dest);

  if (existing && existing.isSymbolicLink() && sameTarget(dest, src)) {
    notes.push(`already linked: ${name}`);
    continue;
  }
  if (existing) {
    const backup = `${dest}.bak-${ts}`;
    fs.renameSync(dest, backup);
    notes.push(`backed up existing ${name} -> ${path.basename(backup)}`);
  }

  if (trySymlink(src, dest)) {
    linked += 1;
  } else {
    fs.copyFileSync(src, dest);
    copied += 1;
  }
}

// Retire superseded approval-cache artifacts (files or dirs).
for (const name of RETIRE) {
  const p = path.join(hooksDir, name);
  if (lstatOrNull(p)) {
    const backup = `${p}.bak-${ts}`;
    fs.renameSync(p, backup);
    notes.push(`retired ${name} -> ${path.basename(backup)}`);
  }
}

console.log(`Installed git-safety hook files into ${hooksDir}`);
console.log(`  linked: ${linked}, copied: ${copied}`);
for (const n of notes) {
  console.log(`  ${n}`);
}
if (copied > 0) {
  console.log("Symlinks were unavailable, so files were copied. Rerun this script after a git pull to pick up hook updates.");
}
console.log("Unrelated hooks in this directory were left untouched.");
console.log("Restart the Copilot CLI so it reloads the hooks.");

function trySymlink(src, dest) {
  try {
    fs.symlinkSync(src, dest, "file");
    return true;
  } catch {
    return false;
  }
}

function lstatOrNull(p) {
  try {
    return fs.lstatSync(p);
  } catch {
    return null;
  }
}

function sameTarget(linkPath, expected) {
  try {
    return path.resolve(fs.realpathSync(linkPath)) === path.resolve(expected);
  } catch {
    return false;
  }
}

function timestamp() {
  return new Date().toISOString().replace(/[:.]/g, "-");
}

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

// Installs the soda Copilot CLI git-safety hook by pointing the user's
// ~/.copilot/hooks directory at this extension's hooks/ directory with a
// filesystem link. After install, the CLI loads git-safety.json (both the
// preToolUse and preMcpToolCall events) plus git-safety.ps1/.sh from the repo,
// so updates flow with a `git pull` instead of a manual copy.
//
// A directory junction (Windows) or directory symlink (other hosts) is used so
// no elevation is required. Any pre-existing ~/.copilot/hooks that is not
// already this link is renamed to hooks.bak-<timestamp> and reported, never
// deleted, so unrelated user hooks are preserved for manual migration.

const extensionRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const hooksSource = path.join(extensionRoot, "hooks");
const copilotDir = path.join(os.homedir(), ".copilot");
const target = path.join(copilotDir, "hooks");
const linkType = process.platform === "win32" ? "junction" : "dir";

if (!fs.existsSync(hooksSource)) {
  throw new Error(`hooks source not found at ${hooksSource}`);
}

fs.mkdirSync(copilotDir, { recursive: true });

const existing = lstatOrNull(target);
if (existing) {
  if (existing.isSymbolicLink() && sameTarget(target, hooksSource)) {
    console.log(`Already linked: ${target} -> ${hooksSource}`);
    process.exit(0);
  }
  const backup = `${target}.bak-${timestamp()}`;
  fs.renameSync(target, backup);
  console.warn(`Existing ${target} moved to ${backup}. Migrate any unrelated hooks manually.`);
}

fs.symlinkSync(hooksSource, target, linkType);
console.log(`Linked ${target} -> ${hooksSource}`);
console.log("Restart the Copilot CLI so it reloads hooks from the new location.");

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

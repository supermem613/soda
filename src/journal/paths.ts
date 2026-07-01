import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";

const MIGRATABLE_ROOTS = ["records", "snapshots", "imports", "undo"] as const;

/**
 * The journal log lives under the per-repo soda workspace (`<repo>/.sd/journal`).
 * `.sd/` is already excluded from the target git repo, so the recorder keeps soda's
 * zero-footprint contract. Shared by the capture path (writer) and the
 * `sd journal` read verbs so they never disagree on the location.
 */
export function journalDir(workspaceDir: string): string {
  const journalRoot = path.join(workspaceDir, "journal");
  ensureJournalStorage(workspaceDir, journalRoot);
  return journalRoot;
}

function ensureJournalStorage(workspaceDir: string, journalRoot: string): void {
  if (fs.existsSync(journalRoot)) {
    return;
  }
  fs.mkdirSync(journalRoot, { recursive: true });

  const legacyRoot = path.join(workspaceDir, "blackbox");
  if (!fs.existsSync(legacyRoot)) {
    return;
  }

  for (const rel of MIGRATABLE_ROOTS) {
    const source = path.join(legacyRoot, rel);
    if (!fs.existsSync(source)) {
      continue;
    }
    copyPath(source, path.join(journalRoot, rel));
  }

  verifyMigratedFiles(legacyRoot, journalRoot);
}

function copyPath(source: string, dest: string): void {
  const stat = fs.statSync(source);
  if (stat.isDirectory()) {
    fs.mkdirSync(dest, { recursive: true });
    for (const entry of fs.readdirSync(source)) {
      copyPath(path.join(source, entry), path.join(dest, entry));
    }
    return;
  }
  fs.mkdirSync(path.dirname(dest), { recursive: true });
  fs.copyFileSync(source, dest);
}

function verifyMigratedFiles(legacyRoot: string, journalRoot: string): void {
  const sourceFiles: string[] = [];
  for (const rel of MIGRATABLE_ROOTS) {
    collectFiles(path.join(legacyRoot, rel), rel, sourceFiles);
  }
  for (const rel of sourceFiles) {
    const sourcePath = path.join(legacyRoot, rel);
    const destPath = path.join(journalRoot, rel);
    if (!fs.existsSync(destPath)) {
      throw new Error(`soda: failed to migrate journal storage from ${sourcePath} to ${destPath}.`);
    }
    if (hashFile(sourcePath) !== hashFile(destPath)) {
      throw new Error(`soda: journal storage copy verification failed for ${rel}.`);
    }
  }
}

function collectFiles(root: string, prefix: string, out: string[]): void {
  if (!fs.existsSync(root)) {
    return;
  }
  const stat = fs.statSync(root);
  if (stat.isDirectory()) {
    for (const entry of fs.readdirSync(root)) {
      collectFiles(path.join(root, entry), path.join(prefix, entry), out);
    }
    return;
  }
  out.push(path.normalize(prefix));
}

function hashFile(file: string): string {
  return crypto.createHash("sha256").update(fs.readFileSync(file)).digest("hex");
}

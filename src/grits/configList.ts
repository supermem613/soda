import path from "node:path";
import { parseGitConfigIni } from "../git/configCache.js";
import { resolveGitDir } from "../git/head.js";
import { fs } from "../platform/hostFs.js";
import type { ProcResult } from "../platform/proc.js";

function isNullConfigPath(p: string | undefined): boolean {
  if (p === undefined || p === "") {
    return false;
  }
  const norm = p.replace(/\\/g, "/").toLowerCase();
  return norm === "nul" || norm === "/dev/null" || norm === "null";
}

function addFile(chunks: string[], origin: string, filePath: string): void {
  if (isNullConfigPath(filePath) || !fs.existsSync(filePath)) {
    return;
  }
  let text: string;
  try {
    text = fs.readFileSync(filePath, "utf8");
  } catch {
    return;
  }
  for (const [key, value] of parseGitConfigIni(text)) {
    chunks.push(origin);
    chunks.push(`${key}\n${value}`);
  }
}

function localConfigPath(repoRoot: string): string | null {
  try {
    const gitDir = resolveGitDir(repoRoot);
    const commonDirFile = path.join(gitDir, "commondir");
    if (fs.existsSync(commonDirFile)) {
      const commonDir = fs.readFileSync(commonDirFile, "utf8").trim();
      const commonGitDir = path.isAbsolute(commonDir) ? commonDir : path.resolve(gitDir, commonDir);
      return path.join(commonGitDir, "config");
    }
    return path.join(gitDir, "config");
  } catch {
    return null;
  }
}

function encodeList(chunks: string[]): ProcResult {
  const body = chunks.length === 0 ? "" : `${chunks.join("\0")}\0`;
  return { status: 0, stdout: Buffer.from(body, "utf8"), stderr: "" };
}

/**
 * Grits has no config --list PAL slot. While grits is on, soda reads the same
 * INI files git would and emits --list -z bytes so that path does not spawn git.
 */
export function gitConfigListFromFiles(repoRoot: string, localOnly: boolean): ProcResult {
  const chunks: string[] = [];
  const local = localConfigPath(repoRoot);
  if (localOnly) {
    if (local) {
      let text = "";
      try {
        text = fs.readFileSync(local, "utf8");
      } catch {
        return encodeList([]);
      }
      for (const [key, value] of parseGitConfigIni(text)) {
        chunks.push(`${key}\n${value}`);
      }
    }
    return encodeList(chunks);
  }

  const system = process.env.GIT_CONFIG_SYSTEM;
  if (system) {
    addFile(chunks, `file:${system}`, system);
  }
  const globalOverride = process.env.GIT_CONFIG_GLOBAL;
  if (globalOverride) {
    addFile(chunks, `file:${globalOverride}`, globalOverride);
  } else {
    const home = process.env.HOME || process.env.USERPROFILE;
    if (home) {
      addFile(chunks, `file:${path.join(home, ".gitconfig")}`, path.join(home, ".gitconfig"));
      addFile(
        chunks,
        `file:${path.join(home, ".config", "git", "config")}`,
        path.join(home, ".config", "git", "config"),
      );
    }
  }
  if (local) {
    addFile(chunks, `file:${local}`, local);
  }
  return encodeList(chunks);
}

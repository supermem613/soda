import type { GitResult } from "../git/plumbing.js";
import { pal } from "../git/pal.js";
import type { VdiffRecord } from "./html.js";

export interface BlameRecord {
  line: number;
  commit: string;
  author: string;
  email: string;
  date: string;
  summary: string;
  synthetic: boolean;
  allZero: boolean;
  commitToCl: string;
}

export interface BlamePorcelainCall {
  cwd: string;
  content: string;
  repoRelPath: string;
  env?: NodeJS.ProcessEnv;
}

export type BlameRunner = (call: BlamePorcelainCall) => GitResult;

export interface BlameRenderedContentOpts {
  cwd: string;
  repoRelPath: string;
  runner?: BlameRunner;
  env?: NodeJS.ProcessEnv;
}

const ALL_ZERO_COMMIT = "0000000000000000000000000000000000000000";

function parseEmail(raw: string): string {
  const trimmed = raw.trim();
  if (trimmed.startsWith("<") && trimmed.endsWith(">")) {
    return trimmed.slice(1, -1);
  }
  return trimmed;
}

function finalizeRecord(record: BlameRecord): BlameRecord {
  const synthetic = record.commit === ALL_ZERO_COMMIT;
  return {
    ...record,
    synthetic,
    allZero: synthetic,
    commitToCl: record.commitToCl || record.commit,
  };
}

export function parsePorcelainBlame(output: string): BlameRecord[] {
  const records: BlameRecord[] = [];
  const lines = output.split(/\r?\n/);
  let current: BlameRecord | null = null;

  for (const line of lines) {
    if (!line) {
      continue;
    }

    const headerMatch = line.match(/^([0-9a-f]{40,64})\s+(\d+)\s+(\d+)(?:\s+(\d+))?$/);
    if (headerMatch) {
      if (current) {
        records.push(finalizeRecord(current));
      }
      current = {
        line: Number(headerMatch[3]),
        commit: headerMatch[1],
        author: "",
        email: "",
        date: "",
        summary: "",
        synthetic: false,
        allZero: false,
        commitToCl: headerMatch[1],
      };
      continue;
    }

    if (!current) {
      continue;
    }

    if (line.startsWith("author ")) {
      current.author = line.slice("author ".length).trim();
    } else if (line.startsWith("author-mail ")) {
      current.email = parseEmail(line.slice("author-mail ".length));
    } else if (line.startsWith("author-time ")) {
      current.date = line.slice("author-time ".length).trim();
    } else if (line.startsWith("summary ")) {
      current.summary = line.slice("summary ".length).trim();
    }
  }

  if (current) {
    records.push(finalizeRecord(current));
  }

  return records;
}

function defaultRunner(call: BlamePorcelainCall): GitResult {
  return pal.blame.porcelain(call);
}

export function selectBlameContent(record: VdiffRecord, side: string): string | undefined {
  const normalizedSide = side.trim().toLowerCase();
  if (normalizedSide === "target") {
    return typeof record.newContent === "string" ? record.newContent : undefined;
  }
  if (normalizedSide === "old" || normalizedSide === "base") {
    return typeof record.oldContent === "string" ? record.oldContent : undefined;
  }
  if (normalizedSide === "new" || normalizedSide === "current" || normalizedSide === "worktree") {
    return typeof record.newContent === "string" ? record.newContent : undefined;
  }
  return undefined;
}

export function blameRenderedContent(content: string, opts: BlameRenderedContentOpts): BlameRecord[] {
  const runner = opts.runner ?? defaultRunner;
  const result = runner({
    cwd: opts.cwd,
    content,
    repoRelPath: opts.repoRelPath,
    env: opts.env,
  });
  if (result.status !== 0) {
    const detail = result.stderr || result.stdout || "unknown git blame error";
    throw new Error(`git blame failed: ${detail}`);
  }
  return parsePorcelainBlame(result.stdout);
}

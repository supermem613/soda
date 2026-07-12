/**
 * Structured per-line blame parsing, shared by the vdiff blame gutter and the
 * `sd annotate` verb. PAL runs `git blame --line-porcelain` at the git boundary;
 * this module turns that porcelain into records so no command re-parses blame.
 */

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

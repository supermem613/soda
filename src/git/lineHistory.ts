export interface FileLineHistoryRevision {
  cl: string;
  parents: string[];
  date: string;
  description: string;
  diff: string;
}

function normalizeDiff(raw: string): string {
  const withoutFraming = raw.replace(/^\n+/, "");
  if (withoutFraming.length === 0) {
    return "";
  }
  return withoutFraming.endsWith("\n") ? withoutFraming : `${withoutFraming}\n`;
}

export function parseFileLineHistory(stdout: string): FileLineHistoryRevision[] {
  if (stdout.length === 0) {
    return [];
  }

  const fields = stdout.replace(/\r\n/g, "\n").split("\0");
  if (fields[0] !== "" || (fields.length - 1) % 5 !== 0) {
    throw new Error("line history output has invalid record framing");
  }

  const revisions: FileLineHistoryRevision[] = [];
  for (let i = 1; i < fields.length; i += 5) {
    const cl = fields[i];
    const parentsText = fields[i + 1];
    const date = fields[i + 2];
    const description = fields[i + 3];
    const diff = fields[i + 4];
    if (!/^[0-9a-f]{40,64}$/i.test(cl) || !date) {
      throw new Error("line history output has invalid commit metadata");
    }
    const parents = parentsText.length === 0 ? [] : parentsText.split(" ");
    if (parents.some((parent) => !/^[0-9a-f]{40,64}$/i.test(parent))) {
      throw new Error("line history output has invalid parent metadata");
    }
    revisions.push({
      cl,
      parents,
      date,
      description,
      diff: normalizeDiff(diff),
    });
  }
  return revisions;
}

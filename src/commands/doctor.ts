import { ResultSet } from "../domain/ResultSet.js";
import { formatResult } from "../formatters/index.js";

// CheckResult shape is the convention across rotunda/reflux/kash/sp-tools.
// Keep it stable: JSON consumers depend on it.
export interface CheckResult {
  name: string;
  ok: boolean;
  detail: string;
  hint?: string;
}

function checkNode(): CheckResult {
  const major = parseInt(process.versions.node.split(".")[0], 10);
  if (major < 22) {
    return {
      name: "node",
      ok: false,
      detail: `Node ${process.versions.node} (need >=22)`,
      hint: "Install Node 22 or later from https://nodejs.org",
    };
  }
  return { name: "node", ok: true, detail: `Node ${process.versions.node}` };
}

export async function runChecks(): Promise<CheckResult[]> {
  return [
    checkNode(),
    // Add more checks here. Pattern: each check is a pure function returning
    // CheckResult. Failures should always carry a `hint` with remediation.
  ];
}

export async function doctorCommand(): Promise<void> {
  const results = await runChecks();
  const allOk = results.every((r) => r.ok);

  // JSON-only, on the shared { ok, command, data } envelope. One record per
  // check so a generic agent consumer parses doctor like any other command.
  const rs = new ResultSet("doctor");
  for (const r of results) {
    const fields = [
      { tag: "name", value: r.name },
      { tag: "ok", value: r.ok },
      { tag: "detail", value: r.detail },
    ];
    if (r.hint) {
      fields.push({ tag: "hint", value: r.hint });
    }
    rs.addRecord(fields);
  }
  process.stdout.write(formatResult(rs));
  process.exitCode = allOk ? 0 : 1;
}

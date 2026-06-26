import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { TestRepo } from "../harness.js";

const DIST_CLI = path.resolve("dist/cli.js");
const skipDist = fs.existsSync(DIST_CLI) ? false : "dist not built; run npm run build";

interface DoctorRecord {
  name: string;
  ok: boolean;
  detail: string;
  hint?: string;
}

function doctorData(stdout: string): DoctorRecord[] {
  return (JSON.parse(stdout) as { data: DoctorRecord[] }).data;
}

function mkRoot(): string {
  return fs.mkdtempSync(path.join(os.tmpdir(), "sd-doctorfix-"));
}

function blackboxCommands(repo: TestRepo): string[] {
  const dir = path.join(repo.workspaceRepoDir(), "blackbox");
  let names: string[] = [];
  try {
    names = fs.readdirSync(dir).filter((n) => n.endsWith(".ndjson"));
  } catch {
    return [];
  }
  return names
    .flatMap((n) => fs.readFileSync(path.join(dir, n), "utf8").split(/\r?\n/))
    .filter(Boolean)
    .flatMap((line) => {
      try {
        const rec = JSON.parse(line) as { type?: string; command?: string };
        return rec.type === "begin" && rec.command ? [rec.command] : [];
      } catch {
        return [];
      }
    });
}

describe("sd doctor --fix sidequest root reclaim", () => {
  it("flags a stray sidequest-root dir on read, then reclaims it under --fix", { skip: skipDist }, () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      assert.equal(r.runSd(["config", "set", "sidequest.root", root]).status, 0, "config set sidequest.root");

      // A directory under the root not backed by any live sidequest: a husk a
      // crashed or pinned finish left behind.
      const stray = path.join(root, "strayquest");
      fs.mkdirSync(stray, { recursive: true });
      fs.writeFileSync(path.join(stray, "leftover.txt"), "junk\n");

      // Read path: report it but never mutate, and never record to the blackbox.
      const read = r.runSd(["doctor"]);
      const sidequestCheck = doctorData(read.stdout).find((d) => d.name === "sidequest-root");
      assert.ok(sidequestCheck, "doctor includes a sidequest-root check");
      assert.equal(sidequestCheck!.ok, false, "the stray dir is reported as reclaimable");
      assert.ok(fs.existsSync(stray), "plain doctor does not remove the stray dir");
      assert.equal(blackboxCommands(r).includes("doctor"), false, "plain doctor stays blackbox-exempt");

      // Fix path: reclaim the stray dir and record the mutation to the blackbox.
      const fix = r.runSd(["doctor", "--fix"]);
      const fixedCheck = doctorData(fix.stdout).find((d) => d.name === "sidequest-root");
      assert.ok(fixedCheck, "doctor --fix includes a sidequest-root check");
      assert.equal(fixedCheck!.ok, true, "after --fix the root is clean");
      assert.ok(!fs.existsSync(stray), "doctor --fix removed the stray dir");
      assert.ok(blackboxCommands(r).includes("doctor"), "doctor --fix is captured by the blackbox");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});

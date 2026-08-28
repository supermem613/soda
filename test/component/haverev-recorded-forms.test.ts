// MemoryPal scenario: have-revision forms after open and after pack/apply.
// Object-type guards live in materialize-blob-id-guard component tests.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

import { TestRepo } from "./harness.js";
import { changeArchivePath } from "../support/archivePath.js";

function pendingHaveRevs(r: TestRepo): Array<{ path: string; haveRev: string }> {
  const pending = r.readPending();
  const out: Array<{ path: string; haveRev: string }> = [];
  for (const cl of Object.values(pending.changelists)) {
    for (const f of cl.files ?? []) {
      const pth = String(f.depotPath ?? f.workspacePath ?? "");
      out.push({ path: pth, haveRev: String(f.haveRev ?? "") });
    }
  }
  return out;
}

function assertHaveRevForms(rows: Array<{ path: string; haveRev: string }>, context: string): void {
  assert.ok(rows.length > 0, `${context}: expected opened files`);
  for (const row of rows) {
    if (row.haveRev === "0" || row.haveRev.toLowerCase() === "head") {
      continue;
    }
    assert.match(
      row.haveRev,
      /^[0-9a-f]{40}$|^[0-9a-f]{64}$/,
      `${context}: have-revision for ${row.path} must be 0, head, or object id, got ${row.haveRev}`,
    );
  }
}

describe("have-revision forms under MemoryPal", () => {
  it("records sentinel or object-id have-revisions on open and after pack/apply", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"], ["doomed.txt", "d1\n", "second"]] });
    try {
      assert.equal((await r.open("edit", ["a.txt"], { content: "v2\n" })).status, 0);
      assert.equal((await r.open("add", ["added.txt"], { content: "new\n" })).status, 0);
      assert.equal((await r.open("delete", ["doomed.txt"])).status, 0);
      const assigned = pendingHaveRevs(r);
      assert.equal(assigned.length, 3, "edit, add, and delete should be open");
      assertHaveRevForms(assigned, "after open");

      const dpk = changeArchivePath(r);
      const pk = await r.runSd(["pack", "default", "-o", dpk]);
      assert.equal(pk.status, 0, pk.stderr || pk.stdout);
      assert.equal((await r.runSd(["revert", "-a"])).status, 0);
      const ap = await r.runSd(["apply", dpk]);
      assert.equal(ap.status, 0, ap.stderr || ap.stdout);
      const cl = /* SAFETY: asserted as string. */ JSON.parse(ap.stdout).data[0].cl as string;
      assert.ok(isRuntimeString(cl) && cl.length > 0);
      const applied = pendingHaveRevs(r);
      assert.ok(applied.length >= 3, "applied pack should reopen at least three files");
      assertHaveRevForms(applied, "after apply");
    } finally {
      r.destroy();
    }
  });
});

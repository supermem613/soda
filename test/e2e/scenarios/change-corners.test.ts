// E2E scenarios for `sd change -d <cl>` (delete) and related form flows.
// `-d` matches canonical Source Depot semantics: it deletes the named CL.
// To set a description non-interactively, callers pipe a form to `sd change -i`.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("change / -d delete", () => {
  it("deletes an empty pending CL and prints 'Change <cl> deleted.'", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = r.newCl("to-delete");
      const before = r.runSd(["pending"]);
      assert.match(before.stdout, new RegExp(cl), "CL should exist before delete");

      const del = r.runSd(["change", "-d", cl]);
      assert.equal(del.status, 0, del.stderr);
      assert.match(del.stdout, new RegExp(`Change\\s+${cl}\\s+deleted\\.`));

      const after = r.runSd(["pending"]);
      assert.doesNotMatch(after.stdout, new RegExp(cl), "CL should be gone after delete");
    } finally {
      r.destroy();
    }
  });

  it("refuses to delete a CL that still has opened files", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = r.newCl("has-files");
      r.runSd(["edit", "-c", cl, "a.txt"]);

      const del = r.runSd(["change", "-d", cl]);
      assert.notEqual(del.status, 0, "delete with opened files must fail");
      assert.match(del.stderr + del.stdout, /has\s+\d+\s+opened\s+file/i);

      // CL must still be present.
      assert.match(r.runSd(["pending"]).stdout, new RegExp(cl));
    } finally {
      r.destroy();
    }
  });

  it("refuses to delete a CL that has a shelf attached", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = r.newCl("shelved");
      r.runSd(["edit", "-c", cl, "a.txt"]);
      r.writeFile("a.txt", "shelved-content\n");
      const sh = r.runSd(["shelve", "-c", cl]);
      assert.equal(sh.status, 0, sh.stderr);
      // Revert opened files so the only thing keeping the CL alive is the shelf.
      r.runSd(["revert", "-c", cl, "a.txt"]);

      const del = r.runSd(["change", "-d", cl]);
      assert.notEqual(del.status, 0, "delete with shelf must fail");
      assert.match(del.stderr + del.stdout, /shelved/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses to delete the default CL", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const del = r.runSd(["change", "-d", "default"]);
      assert.notEqual(del.status, 0, "deleting default CL must fail");
      assert.match(del.stderr + del.stdout, /default\s+change\s+can'?t\s+be\s+deleted/i);
    } finally {
      r.destroy();
    }
  });

  it("reports a clear error when the CL is unknown", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const del = r.runSd(["change", "-d", "ffff.99"]);
      assert.notEqual(del.status, 0);
      assert.match(del.stderr + del.stdout, /Change\s+ffff\.99\s+unknown/);
    } finally {
      r.destroy();
    }
  });
});

describe("change / -i form input (description set)", () => {
  it("creates a numbered CL when form has 'Change: new'", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const form = "Change: new\nDescription:\n\tfeature work\n";
      const out = r.runSd(["change", "-i"], { input: form });
      assert.equal(out.status, 0, out.stderr);
      const m = out.stdout.match(/Change\s+(\S+)\s+created/);
      assert.ok(m, `expected CL-created line: ${out.stdout}`);
      assert.match(r.runSd(["pending"]).stdout, /feature work/);
    } finally {
      r.destroy();
    }
  });

  it("updates an existing CL's description when form names it", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = r.newCl("orig desc");
      const form = `Change: ${cl}\nDescription:\n\tupdated desc\n`;
      const out = r.runSd(["change", "-i"], { input: form });
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, new RegExp(`Change\\s+${cl}\\s+updated`));
      assert.match(r.runSd(["pending"]).stdout, /updated desc/);
      assert.doesNotMatch(r.runSd(["pending"]).stdout, /orig desc/);
    } finally {
      r.destroy();
    }
  });

  it("rejects an invalid form on stdin", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["change", "-i"], { input: "no Change: header here\n" });
      assert.notEqual(out.status, 0);
      assert.match(out.stderr + out.stdout, /invalid changelist form/i);
    } finally {
      r.destroy();
    }
  });
});

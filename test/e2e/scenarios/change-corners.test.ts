// E2E scenarios for `sd change` — create a named pending CL and `-d` delete.
// `-d` matches canonical Source Depot semantics: it deletes the named CL.
// Pending CLs carry no description; the name is the CL's identity, and a
// commit message is set at submit time (`sd submit -d`).

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

type JsonRecord = Record<string, unknown>;

function parseJson(stdout: string): { ok: boolean; command: string; data?: JsonRecord[]; error?: string } {
  return JSON.parse(stdout) as { ok: boolean; command: string; data?: JsonRecord[]; error?: string };
}

function successData(stdout: string, command: string): JsonRecord[] {
  const json = parseJson(stdout);
  assert.equal(json.ok, true);
  assert.equal(json.command, command);
  assert.ok(Array.isArray(json.data));
  return json.data;
}

function errorMessage(stdout: string, command: string): string {
  const json = parseJson(stdout);
  assert.equal(json.ok, false);
  assert.equal(json.command, command);
  assert.equal(typeof json.error, "string");
  return json.error as string;
}

function hasChangelist(stdout: string, cl: string): boolean {
  const json = parseJson(stdout);
  assert.equal(json.ok, true);
  assert.equal(json.command, "opened");
  const data = json.data as unknown as { changelists?: Array<{ cl: string }> };
  return (data.changelists ?? []).some((record) => record.cl === cl);
}

describe("change / -d delete", () => {
  it("deletes an empty pending CL and prints 'Change <cl> deleted.'", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = r.newCl("to-delete");
      const before = r.runSd(["opened"]);
      assert.equal(hasChangelist(before.stdout, cl), true, "CL should exist before delete");

      const del = r.runSd(["change", "-d", cl]);
      assert.equal(del.status, 0, del.stderr);
      assert.ok(successData(del.stdout, "change").some((record) => record.cl === cl && record.action === "deleted"));

      const after = r.runSd(["opened"]);
      assert.equal(hasChangelist(after.stdout, cl), false, "CL should be gone after delete");
    } finally {
      r.destroy();
    }
  });

  it("refuses to delete a CL that still has opened files", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = r.newCl("has-files");
      r.open("edit", ["a.txt"], { cl });

      const del = r.runSd(["change", "-d", cl]);
      assert.notEqual(del.status, 0, "delete with opened files must fail");
      assert.match(errorMessage(del.stdout, "change"), /has\s+\d+\s+opened\s+file/i);

      // CL must still be present.
      assert.equal(hasChangelist(r.runSd(["opened"]).stdout, cl), true);
    } finally {
      r.destroy();
    }
  });

  it("refuses to delete a CL that has a shelf attached", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = r.newCl("shelved");
      r.open("edit", ["a.txt"], { cl, content: "shelved-content\n" });
      const sh = r.runSd(["shelve", "-c", cl]);
      assert.equal(sh.status, 0, sh.stderr);
      // Revert opened files so the only thing keeping the CL alive is the shelf.
      r.runSd(["revert", "-c", cl, "a.txt"]);

      const del = r.runSd(["change", "-d", cl]);
      assert.notEqual(del.status, 0, "delete with shelf must fail");
      assert.match(errorMessage(del.stdout, "change"), /shelved/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses to delete the default CL", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const del = r.runSd(["change", "-d", "default"]);
      assert.notEqual(del.status, 0, "deleting default CL must fail");
      assert.match(errorMessage(del.stdout, "change"), /default\s+change\s+can'?t\s+be\s+deleted/i);
    } finally {
      r.destroy();
    }
  });

  it("reports a clear error when the CL is unknown", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const del = r.runSd(["change", "-d", "ffff.99"]);
      assert.notEqual(del.status, 0);
      assert.match(errorMessage(del.stdout, "change"), /Change\s+ffff\.99\s+unknown/);
    } finally {
      r.destroy();
    }
  });
});

describe("change / named CL create (sd change <name>)", () => {
  it("creates a named pending CL and reports it created", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["change", "fix-auth"]);
      assert.equal(out.status, 0, out.stderr);
      assert.ok(successData(out.stdout, "change").some((record) => record.cl === "fix-auth" && record.action === "created"));
      assert.equal(hasChangelist(r.runSd(["opened"]).stdout, "fix-auth"), true);
    } finally {
      r.destroy();
    }
  });

  it("is idempotent: re-creating an existing named CL reports it exists", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      assert.equal(r.runSd(["change", "step-1"]).status, 0);
      const again = r.runSd(["change", "step-1"]);
      assert.equal(again.status, 0, again.stderr);
      assert.ok(successData(again.stdout, "change").some((record) => record.cl === "step-1" && record.action === "exists"));
      const data = parseJson(r.runSd(["opened"]).stdout).data as unknown as { changelists?: Array<{ cl: string }> };
      const count = (data.changelists ?? []).filter((record) => record.cl === "step-1").length;
      assert.equal(count, 1, `expected step-1 listed once, saw ${count}`);
    } finally {
      r.destroy();
    }
  });

  it("rejects an invalid changelist name", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["change", "../evil"]);
      assert.notEqual(out.status, 0);
      assert.match(errorMessage(out.stdout, "change"), /not a valid pending changelist name/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses a commit-sha-shaped CL name (lowercase, uppercase, mixed) and mints nothing", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const shas = [
        "a".repeat(40),
        "A".repeat(40),
        "AbCdEf0123456789aBcDeF0123456789AbCdEf01",
        "f".repeat(64),
      ];
      for (const sha of shas) {
        const out = r.runSd(["change", sha]);
        assert.notEqual(out.status, 0, `sd change ${sha} must be rejected`);
        assert.match(errorMessage(out.stdout, "change"), /not a valid pending changelist name/i);
        assert.equal(hasChangelist(r.runSd(["opened"]).stdout, sha), false, `sha-shaped CL ${sha} must not be created`);
      }
      // Positive control: a legitimate name still creates after the rejections.
      const ok = r.runSd(["change", "fix-auth"]);
      assert.equal(ok.status, 0, ok.stderr);
      assert.equal(hasChangelist(r.runSd(["opened"]).stdout, "fix-auth"), true);
    } finally {
      r.destroy();
    }
  });

  it("a named CL accepts files and submits as a git commit", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      assert.equal(r.runSd(["change", "feature-x"]).status, 0);
      r.open("edit", ["a.txt"], { cl: "feature-x", content: "a2\n" });
      const submit = r.runSd(["submit", "-c", "feature-x"]);
      assert.equal(submit.status, 0, submit.stderr);
      const submitted = successData(submit.stdout, "submit")[0];
      assert.ok(typeof submitted.submittedChange === "string");
      assert.match(submitted.submittedChange, /^[0-9a-f]{7,}$/i);
    } finally {
      r.destroy();
    }
  });
});

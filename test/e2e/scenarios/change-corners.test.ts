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

describe("submit / description requirements", () => {
  it("refuses the default changelist without a real description", { skip: skipAll }, async () => {
    for (const args of [
      ["submit", "-c", "default"],
      ["submit", "-d", "default"],
      ["submit", "-c", "default", "-d", "default"],
    ]) {
      const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      try {
        await r.open("edit", ["a.txt"], { content: "a2\n" });

        const submit = await r.runSd(args);
        assert.notEqual(submit.status, 0, `${args.join(" ")} must fail`);
        assert.match(errorMessage(submit.stdout, "submit"), /description/i);
      } finally {
        r.destroy();
      }
    }
  });
});

describe("change / -d delete", () => {
  it("deletes an empty pending CL and prints 'Change <cl> deleted.'", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = await r.newCl("to-delete");
      const before = await r.runSd(["opened"]);
      assert.equal(hasChangelist(before.stdout, cl), true, "CL should exist before delete");

      const del = await r.runSd(["change", "-d", cl]);
      assert.equal(del.status, 0, del.stderr);
      assert.ok(successData(del.stdout, "change").some((record) => record.cl === cl && record.action === "deleted"));

      const after = await r.runSd(["opened"]);
      assert.equal(hasChangelist(after.stdout, cl), false, "CL should be gone after delete");
    } finally {
      r.destroy();
    }
  });

  it("refuses to delete a CL that still has opened files", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = await r.newCl("has-files");
      await r.open("edit", ["a.txt"], { cl });

      const del = await r.runSd(["change", "-d", cl]);
      assert.notEqual(del.status, 0, "delete with opened files must fail");
      assert.match(errorMessage(del.stdout, "change"), /has\s+\d+\s+opened\s+file/i);

      // CL must still be present.
      assert.equal(hasChangelist((await r.runSd(["opened"])).stdout, cl), true);
    } finally {
      r.destroy();
    }
  });

  it("refuses to delete a CL that has a shelf attached", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = await r.newCl("shelved");
      await r.open("edit", ["a.txt"], { cl, content: "shelved-content\n" });
      const sh = await r.runSd(["shelf", "save", cl]);
      assert.equal(sh.status, 0, sh.stderr);
      // Revert opened files so the only thing keeping the CL alive is the shelf.
      await r.runSd(["revert", "-c", cl, "a.txt"]);

      const del = await r.runSd(["change", "-d", cl]);
      assert.notEqual(del.status, 0, "delete with shelf must fail");
      assert.match(errorMessage(del.stdout, "change"), /shelved/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses to delete the default CL", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const del = await r.runSd(["change", "-d", "default"]);
      assert.notEqual(del.status, 0, "deleting default CL must fail");
      assert.match(errorMessage(del.stdout, "change"), /default\s+change\s+can'?t\s+be\s+deleted/i);
    } finally {
      r.destroy();
    }
  });

  it("reports a clear error when the CL is unknown", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const del = await r.runSd(["change", "-d", "ffff.99"]);
      assert.notEqual(del.status, 0);
      assert.match(errorMessage(del.stdout, "change"), /Change\s+ffff\.99\s+unknown/);
    } finally {
      r.destroy();
    }
  });
});

describe("change / named CL create (sd change <name>)", () => {
  it("creates a named pending CL and reports it created", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSd(["change", "fix-auth"]);
      assert.equal(out.status, 0, out.stderr);
      assert.ok(successData(out.stdout, "change").some((record) => record.cl === "fix-auth" && record.action === "created"));
      assert.equal(hasChangelist((await r.runSd(["opened"])).stdout, "fix-auth"), true);
    } finally {
      r.destroy();
    }
  });

  it("is idempotent: re-creating an existing named CL reports it exists", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      assert.equal((await r.runSd(["change", "step-1"])).status, 0);
      const again = await r.runSd(["change", "step-1"]);
      assert.equal(again.status, 0, again.stderr);
      assert.ok(successData(again.stdout, "change").some((record) => record.cl === "step-1" && record.action === "exists"));
      const data = parseJson((await r.runSd(["opened"])).stdout).data as unknown as { changelists?: Array<{ cl: string }> };
      const count = (data.changelists ?? []).filter((record) => record.cl === "step-1").length;
      assert.equal(count, 1, `expected step-1 listed once, saw ${count}`);
    } finally {
      r.destroy();
    }
  });

  it("rejects an invalid changelist name", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSd(["change", "../evil"]);
      assert.notEqual(out.status, 0);
      assert.match(errorMessage(out.stdout, "change"), /not a valid pending changelist name/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses a commit-sha-shaped CL name (lowercase, uppercase, mixed) and mints nothing", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const shas = [
        "a".repeat(40),
        "A".repeat(40),
        "AbCdEf0123456789aBcDeF0123456789AbCdEf01",
        "f".repeat(64),
      ];
      for (const sha of shas) {
        const out = await r.runSd(["change", sha]);
        assert.notEqual(out.status, 0, `sd change ${sha} must be rejected`);
        assert.match(errorMessage(out.stdout, "change"), /not a valid pending changelist name/i);
        assert.equal(hasChangelist((await r.runSd(["opened"])).stdout, sha), false, `sha-shaped CL ${sha} must not be created`);
      }
      // Positive control: a legitimate name still creates after the rejections.
      const ok = await r.runSd(["change", "fix-auth"]);
      assert.equal(ok.status, 0, ok.stderr);
      assert.equal(hasChangelist((await r.runSd(["opened"])).stdout, "fix-auth"), true);
    } finally {
      r.destroy();
    }
  });

  it("a named CL accepts files and submits as a git commit", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      assert.equal((await r.runSd(["change", "feature-x"])).status, 0);
      await r.open("edit", ["a.txt"], { cl: "feature-x", content: "a2\n" });
      const submit = await r.runSd(["submit", "-c", "feature-x"]);
      assert.equal(submit.status, 0, submit.stderr);
      const submitted = successData(submit.stdout, "submit")[0];
      assert.ok(typeof submitted.submittedChange === "string");
      assert.match(submitted.submittedChange, /^[0-9a-f]{7,}$/i);
    } finally {
      r.destroy();
    }
  });
});

describe("change / create-and-reopen workflow", () => {
  it("creates a named CL and moves a file off the default CL", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = "feature-x";
      const created = await r.runSd(["change", cl]);
      assert.equal(created.status, 0, created.stderr);
      assert.ok(successData(created.stdout, "change").some((record) => record.cl === cl && record.action === "created"));

      await r.open("edit", ["a.txt"], { cl, content: "a2\n" });

      const opened = await r.runSd(["opened"]);
      assert.equal(opened.status, 0, opened.stderr);
      const payload = JSON.parse(opened.stdout) as { data: { changelists?: Array<{ cl: string; files?: Array<{ path: string }> }> } };
      const clFiles = (payload.data.changelists ?? []).find((record) => record.cl === cl)?.files ?? [];
      const defaultFiles = (payload.data.changelists ?? []).find((record) => record.cl === "default")?.files ?? [];
      assert.ok(clFiles.some((file) => file.path === "a.txt"));
      assert.equal(defaultFiles.some((file) => file.path === "a.txt"), false);
    } finally {
      r.destroy();
    }
  });

  it("refuses to delete a named CL while it still owns an opened file", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = "feature-x";
      assert.equal((await r.runSd(["change", cl])).status, 0);
      await r.open("edit", ["a.txt"], { cl, content: "a2\n" });

      const del = await r.runSd(["change", "-d", cl]);
      assert.notEqual(del.status, 0, "delete with opened files must fail");
      assert.match(errorMessage(del.stdout, "change"), /has\s+\d+\s+opened\s+file/i);
    } finally {
      r.destroy();
    }
  });
});

describe("change / submit protection", () => {
  it("reports submit-blocked in opened/status and rejects submit while blocked", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = "feature-x";
      assert.equal((await r.runSd(["change", cl])).status, 0);
      await r.open("edit", ["a.txt"], { cl, content: "a2\n" });

      const blocked = await r.runSd(["change", "--block-submit", cl, "-m", "protect"]);
      assert.equal(blocked.status, 0, blocked.stderr);

      const opened = await r.runSd(["opened"]);
      assert.equal(opened.status, 0, opened.stderr);
      const openedPayload = JSON.parse(opened.stdout) as {
        data: { changelists?: Array<{ cl: string; blockedOperations?: string[] }> };
      };
      const openedCl = (openedPayload.data.changelists ?? []).find((record) => record.cl === cl);
      assert.ok(openedCl, `expected ${cl} in opened output`);
      assert.ok(Array.isArray(openedCl!.blockedOperations), "opened should expose blocked operations");
      assert.ok(openedCl!.blockedOperations!.includes("submit"), "opened should advertise submit blocking");

      const status = await r.runSd(["status"]);
      assert.equal(status.status, 0, status.stderr);
      const statusPayload = JSON.parse(status.stdout) as {
        data: { summary?: { blockedSubmit?: string[] } };
      };
      const blockedSubmit = statusPayload.data.summary?.blockedSubmit;
      assert.ok(Array.isArray(blockedSubmit), "status summary should expose blockedSubmit");
      assert.ok(blockedSubmit!.includes(cl), "status summary should list the blocked CL");

      const submit = await r.runSd(["submit", "-c", cl, "-d", "blocked submit"]);
      assert.notEqual(submit.status, 0, "submit must fail while the CL is blocked");
      assert.match(errorMessage(submit.stdout, "submit"), /blocked|protect/i);
    } finally {
      r.destroy();
    }
  });

  it("unblocks a changelist with --allow-submit so submit can proceed", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = "feature-x";
      assert.equal((await r.runSd(["change", cl])).status, 0);
      await r.open("edit", ["a.txt"], { cl, content: "a2\n" });

      assert.equal((await r.runSd(["change", "--block-submit", cl, "-m", "protect"])).status, 0);
      const unblocked = await r.runSd(["change", "--allow-submit", cl]);
      assert.equal(unblocked.status, 0, unblocked.stderr);
      assert.ok(successData(unblocked.stdout, "change").some((record) => record.cl === cl && record.action === "allow-submit"));

      const submit = await r.runSd(["submit", "-c", cl, "-d", "allow submit"]);
      assert.equal(submit.status, 0, submit.stderr);
      const submitted = successData(submit.stdout, "submit")[0];
      assert.ok(typeof submitted.submittedChange === "string");
      assert.match(submitted.submittedChange, /^[0-9a-f]{7,}$/i);
    } finally {
      r.destroy();
    }
  });
});

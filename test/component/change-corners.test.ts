// Component scenarios for `sd change` — create a named pending CL and `-d` delete.
// `-d` deletes the named CL.
// Pending CLs carry no description; the name is the CL's identity, and a
// commit message is set at submit time (`sd submit -d`).

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isRuntimeString, runtimeTypeName } from "../../src/domain/runtime-type.js";
import { fs, getHostFs } from "../../src/platform/hostFs.js";
import { createPerfSink } from "../../src/platform/perf.js";
import { writeJsonAtomic } from "../../src/workspace/pending.js";

type JsonRecord = JsonObject;

function parseJson(stdout: string): { ok: boolean; command: string; data?: JsonRecord[]; error?: string } {
  return /* SAFETY: asserted as { ok: boolean; command: string; data?: JsonRecord[]; error?: string }. */ JSON.parse(stdout) as { ok: boolean; command: string; data?: JsonRecord[]; error?: string };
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
  assert.equal(runtimeTypeName(json.error), "string");
  return /* SAFETY: asserted as string. */ json.error as string;
}

function hasChangelist(stdout: string, cl: string): boolean {
  const json = parseJson(stdout);
  assert.equal(json.ok, true);
  assert.equal(json.command, "opened");
  const data = /* SAFETY: asserted as { changelists?: Array<{ cl: string }> }. */ json.data as { changelists?: Array<{ cl: string }> };
  return (data.changelists ?? []).some((record) => record.cl === cl);
}

function hasPendingChangelist(repo: TestRepo, cl: string): boolean {
  return Object.hasOwn(repo.readPending().changelists, cl);
}

describe("submit / description requirements", () => {
  it("refuses the default changelist without a real description", async () => {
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
  it("deletes an empty pending CL and prints 'Change <cl> deleted.'", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = await r.newCl("to-delete");
      assert.equal(hasPendingChangelist(r, cl), true, "CL should exist before delete");

      const del = await r.runSd(["change", "delete", cl]);
      assert.equal(del.status, 0, del.stderr);
      assert.ok(successData(del.stdout, "change").some((record) => record.cl === cl && record.action === "deleted"));

      const after = await r.runSd(["opened"]);
      assert.equal(hasChangelist(after.stdout, cl), false, "CL should be gone after delete");
    } finally {
      r.destroy();
    }
  });

  it("refuses to delete a CL that still has opened files", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = await r.newCl("has-files");
      await r.open("edit", ["a.txt"], { cl });

      const del = await r.runSd(["change", "delete", cl]);
      assert.notEqual(del.status, 0, "delete with opened files must fail");
      assert.match(errorMessage(del.stdout, "change"), /has\s+\d+\s+opened\s+file/i);

      // CL must still be present.
      assert.equal(hasChangelist((await r.runSd(["opened"])).stdout, cl), true);
    } finally {
      r.destroy();
    }
  });

  it("retains ownership assigned before the deletion obtains its pending lock", async (t) => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "a2\n" });
      const opened = r.readPending().changelists.default.files[0];
      assert.ok(opened);
      const work = r.readFile("a.txt");
      assert.equal((await r.runSd(["revert", "-c", "default", "a.txt"])).status, 0);
      const cl = await r.newCl("to-delete");
      const next = structuredClone(r.readPending());
      next.changelists.default.files = [];
      next.changelists[cl].files = [opened];
      const pendingFile = r.workspacePendingPath();
      const lockFile = path.join(r.workspaceWorktreeDir(), ".lock.lock");
      const head = r.runGit(["rev-parse", "HEAD"]).stdout;
      const index = r.runGit(["ls-files", "--stage"]).stdout;
      const perf = createPerfSink({ enabled: true });
      assert.ok(perf);
      let inCommand = false;
      const startSpan = perf.startSpan.bind(perf);
      t.mock.method(perf, "startSpan", <TUnparsed>(name: string, payload?: TUnparsed): void => {
        if (name === "runtime:command") {
          inCommand = true;
        }
        startSpan(name, payload);
      });
      const backend = getHostFs();
      const mkdir = backend.mkdir.bind(backend);
      let publishedPending: Buffer | undefined;
      t.mock.method(backend, "mkdir", (...args: Parameters<typeof mkdir>): void => {
        if (inCommand && publishedPending === undefined && String(args[0]) === lockFile) {
          // Model an assignment that finishes before deletion acquires the pending lock.
          r.writeFile("a.txt", work);
          writeJsonAtomic(pendingFile, next);
          publishedPending = fs.readFileSync(pendingFile);
        }
        mkdir(...args);
      });

      const result = await r.runCliHarness(["change", "delete", cl], { cliOverrides: { perf } });
      assert.ok(publishedPending, JSON.stringify({ inCommand, result }));
      assert.deepEqual({
        status: result.status,
        error: parseJson(result.stdout).error,
        pending: fs.readFileSync(pendingFile),
        work: r.readFile("a.txt"),
        head: r.runGit(["rev-parse", "HEAD"]).stdout,
        index: r.runGit(["ls-files", "--stage"]).stdout,
      }, {
        status: 1,
        error: `Change ${cl} has 1 opened file(s) associated with it and can't be deleted.`,
        pending: publishedPending,
        work,
        head,
        index,
      });
    } finally {
      r.destroy();
    }
  });

  it("refuses to delete a CL that has a shelf attached", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = await r.newCl("shelved");
      await r.open("edit", ["a.txt"], { cl, content: "shelved-content\n" });
      const sh = await r.runSd(["shelf", "save", cl]);
      assert.equal(sh.status, 0, sh.stderr);
      // Revert opened files so the only thing keeping the CL alive is the shelf.
      await r.runSd(["revert", "-c", cl, "a.txt"]);

      const del = await r.runSd(["change", "delete", cl]);
      assert.notEqual(del.status, 0, "delete with shelf must fail");
      assert.match(errorMessage(del.stdout, "change"), /shelved/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses to delete the default CL", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const del = await r.runSd(["change", "delete", "default"]);
      assert.notEqual(del.status, 0, "deleting default CL must fail");
      assert.match(errorMessage(del.stdout, "change"), /default\s+change\s+can'?t\s+be\s+deleted/i);
    } finally {
      r.destroy();
    }
  });

  it("reports a clear error when the CL is unknown", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const del = await r.runSd(["change", "delete", "ffff.99"]);
      assert.notEqual(del.status, 0);
      assert.match(errorMessage(del.stdout, "change"), /Change\s+ffff\.99\s+unknown/);
    } finally {
      r.destroy();
    }
  });
});

describe("change / named CL create (sd change <name>)", () => {
  it("creates a named pending CL and reports it created", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSd(["change", "fix-auth"]);
      assert.equal(out.status, 0, out.stderr);
      assert.ok(successData(out.stdout, "change").some((record) => record.cl === "fix-auth" && record.action === "created"));
      assert.equal(hasPendingChangelist(r, "fix-auth"), true);
    } finally {
      r.destroy();
    }
  });

  it("is idempotent: re-creating an existing named CL reports it exists", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      assert.equal((await r.runSd(["change", "step-1"])).status, 0);
      const again = await r.runSd(["change", "step-1"]);
      assert.equal(again.status, 0, again.stderr);
      assert.ok(successData(again.stdout, "change").some((record) => record.cl === "step-1" && record.action === "exists"));
      const count = Object.keys(r.readPending().changelists).filter((name) => name === "step-1").length;
      assert.equal(count, 1, `expected step-1 listed once, saw ${count}`);
    } finally {
      r.destroy();
    }
  });

  it("rejects an invalid changelist name", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSd(["change", "../evil"]);
      assert.notEqual(out.status, 0);
      assert.match(errorMessage(out.stdout, "change"), /not a valid pending changelist name/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses a commit-sha-shaped CL name (lowercase, uppercase, mixed) and mints nothing", async () => {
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
      assert.equal(hasPendingChangelist(r, "fix-auth"), true);
    } finally {
      r.destroy();
    }
  });

  it("a named CL accepts files and submits as a git commit", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      assert.equal((await r.runSd(["change", "feature-x"])).status, 0);
      await r.open("edit", ["a.txt"], { cl: "feature-x", content: "a2\n" });
      const submit = await r.runSd(["submit", "-c", "feature-x"]);
      assert.equal(submit.status, 0, submit.stderr);
      const submitted = successData(submit.stdout, "submit")[0];
      assert.ok(isRuntimeString(submitted.submittedChange));
      assert.match(submitted.submittedChange, /^[0-9a-f]{7,}$/i);
    } finally {
      r.destroy();
    }
  });
});

describe("change / create-and-reopen workflow", () => {
  it("creates a named CL and moves a file off the default CL", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = "feature-x";
      const created = await r.runSd(["change", cl]);
      assert.equal(created.status, 0, created.stderr);
      assert.ok(successData(created.stdout, "change").some((record) => record.cl === cl && record.action === "created"));

      await r.open("edit", ["a.txt"], { cl, content: "a2\n" });

      const opened = await r.runSd(["opened"]);
      assert.equal(opened.status, 0, opened.stderr);
      const payload = /* SAFETY: asserted as { data: { changelists?: Array<{ cl: string; files?: Array<{ path: string }> }> } }. */ JSON.parse(opened.stdout) as { data: { changelists?: Array<{ cl: string; files?: Array<{ path: string }> }> } };
      const clFiles = (payload.data.changelists ?? []).find((record) => record.cl === cl)?.files ?? [];
      const defaultFiles = (payload.data.changelists ?? []).find((record) => record.cl === "default")?.files ?? [];
      assert.ok(clFiles.some((file) => file.path === "a.txt"));
      assert.equal(defaultFiles.some((file) => file.path === "a.txt"), false);
    } finally {
      r.destroy();
    }
  });

});

describe("change / submit protection", () => {
  it("reports submit-blocked in opened/status and rejects submit while blocked", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = "feature-x";
      assert.equal((await r.runSd(["change", cl])).status, 0);
      await r.open("edit", ["a.txt"], { cl, content: "a2\n" });

      const blocked = await r.runSd(["change", "-b", cl, "-d", "protect"]);
      assert.equal(blocked.status, 0, blocked.stderr);

      const opened = await r.runSd(["opened"]);
      assert.equal(opened.status, 0, opened.stderr);
      const openedPayload = /* SAFETY: asserted as { data: { changelists?: Array<{ cl: string; blockedOperations?: string[] }> }; }. */ JSON.parse(opened.stdout) as {
        data: { changelists?: Array<{ cl: string; blockedOperations?: string[] }> };
      };
      const openedCl = (openedPayload.data.changelists ?? []).find((record) => record.cl === cl);
      assert.ok(openedCl, `expected ${cl} in opened output`);
      assert.ok(Array.isArray(openedCl!.blockedOperations), "opened should expose blocked operations");
      assert.ok(openedCl!.blockedOperations!.includes("submit"), "opened should advertise submit blocking");

      const status = await r.runSd(["status"]);
      assert.equal(status.status, 0, status.stderr);
      const statusPayload = /* SAFETY: asserted as { data: { summary?: { blockedSubmit?: string[] } }; }. */ JSON.parse(status.stdout) as {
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

  it("unblocks a changelist with -a so submit can proceed", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = "feature-x";
      assert.equal((await r.runSd(["change", cl])).status, 0);
      await r.open("edit", ["a.txt"], { cl, content: "a2\n" });

      assert.equal((await r.runSd(["change", "-b", cl, "-d", "protect"])).status, 0);
      const unblocked = await r.runSd(["change", "-a", cl]);
      assert.equal(unblocked.status, 0, unblocked.stderr);
      assert.ok(successData(unblocked.stdout, "change").some((record) => record.cl === cl && record.action === "allow-submit"));

      const submit = await r.runSd(["submit", "-c", cl, "-d", "allow submit"]);
      assert.equal(submit.status, 0, submit.stderr);
      const submitted = successData(submit.stdout, "submit")[0];
      assert.ok(isRuntimeString(submitted.submittedChange));
      assert.match(submitted.submittedChange, /^[0-9a-f]{7,}$/i);
    } finally {
      r.destroy();
    }
  });
});

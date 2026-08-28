// Component scenarios for files, print,
// describe, history, filelog, shelf save, shelf restore, sync, help.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isObjectOrNull, isRuntimeString } from "../../src/domain/runtime-type.js";

type JsonRecord = JsonObject;

function parseJson(stdout: string): { ok: boolean; command: string; data?: JsonObject | JsonObject[] } {
  return /* SAFETY: asserted as { ok: boolean; command: string; data?: JsonObject | JsonObject[] }. */ JSON.parse(stdout) as { ok: boolean; command: string; data?: JsonObject | JsonObject[] };
}

function successData(stdout: string, command: string): JsonRecord[] {
  const json = parseJson(stdout);
  assert.equal(json.ok, true);
  assert.equal(json.command, command);
  assert.ok(Array.isArray(json.data));
  return json.data;
}

function historySubmitted(stdout: string): JsonRecord[] {
  const json = /* SAFETY: asserted as { ok: boolean; command: string; data?: { submitted?: JsonRecord[] } }. */ JSON.parse(stdout) as { ok: boolean; command: string; data?: { submitted?: JsonRecord[] } };
  assert.equal(json.ok, true);
  assert.equal(json.command, "history");
  assert.ok(Array.isArray(json.data?.submitted));
  return json.data.submitted;
}

describe("files", () => {
  it("lists tracked files matching a glob", async () => {
    const r = new TestRepo({
      seed: [
        ["src/foo.ts", "x\n", "first"],
        ["src/bar.ts", "y\n", "second"],
        ["README.md", "z\n", "third"],
      ],
    });
    try {
      const out = await r.runSd(["files", "src/..."]);
      assert.equal(out.status, 0, out.stderr);
      const paths = successData(out.stdout, "files").map((record) => record.path);
      assert.ok(paths.includes("src/foo.ts"));
      assert.ok(paths.includes("src/bar.ts"));
      assert.ok(!paths.includes("README.md"));
      assert.ok(paths.every((filePath) => isRuntimeString(filePath) && !filePath.startsWith("//depot/")));
    } finally {
      r.destroy();
    }
  });
});

describe("print", () => {
  it("prints file contents at HEAD", async () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\nthere\n", "first"]] });
    try {
      const out = await r.runSd(["print", "a.txt"]);
      assert.equal(out.status, 0, out.stderr);
      const printed = successData(out.stdout, "print").find((record) => record.path === "a.txt");
      assert.equal(printed?.content, "hello\nthere\n");
    } finally {
      r.destroy();
    }
  });
});

describe("describe", () => {
  it("describes HEAD with description and file list", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "initial commit message"]] });
    try {
      const out = await r.runSd(["describe", "HEAD"]);
      assert.equal(out.status, 0, out.stderr);
      const description = successData(out.stdout, "describe")[0]?.body;
      assert.ok(isRuntimeString(description));
      assert.match(description, /initial commit message/);
      assert.match(description, /a\.txt/);
    } finally {
      r.destroy();
    }
  });
});

describe("history", () => {
  it("lists historical CLs with -m N limit", async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
        ["c.txt", "c\n", "c3"],
      ],
    });
    try {
      const out = await r.runSd(["history", "-m", "2"]);
      assert.equal(out.status, 0, out.stderr);
      assert.equal(historySubmitted(out.stdout).length, 2, "expected 2 submitted commits");
    } finally {
      r.destroy();
    }
  });
});

describe("opened / pending CL view", () => {
  it("lists current pending CLs", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"]);
      const out = await r.runSd(["opened"]);
      assert.equal(out.status, 0, out.stderr);
      const json = parseJson(out.stdout);
      assert.equal(json.ok, true);
      assert.equal(json.command, "opened");
      assert.ok(json.data !== undefined && !Array.isArray(json.data));
      const changelistsValue = json.data.changelists;
      assert.ok(Array.isArray(changelistsValue));
      const changelists: Array<{ cl: string }> = [];
      for (const entry of changelistsValue) {
        assert.ok(isObjectOrNull(entry) && entry !== null && !Array.isArray(entry));
        assert.ok(isRuntimeString(entry.cl));
        changelists.push({ cl: entry.cl });
      }
      assert.ok(changelists.some((record) => record.cl === "default"));
    } finally {
      r.destroy();
    }
  });
});

describe("filelog", () => {
  it("returns the per-file revision history", async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "v1\n", "first"],
        ["a.txt", "v2\n", "second"],
      ],
    });
    try {
      const out = await r.runSd(["filelog", "a.txt"]);
      assert.equal(out.status, 0, out.stderr);
      const payload = /* SAFETY: asserted as { data: { files: Array<{ path: string; revisions: Array<{ description?: string }> }> }; }. */ JSON.parse(out.stdout) as {
        data: { files: Array<{ path: string; revisions: Array<{ description?: string }> }> };
      };
      const descriptions = payload.data.files.flatMap((f) => f.revisions.map((rev) => rev.description));
      assert.ok(descriptions.includes("first"));
      assert.ok(descriptions.includes("second"));
    } finally {
      r.destroy();
    }
  });
});

describe("shelf save + restore", () => {
  it("round-trips a pending CL through shelf save/restore", async () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      const cl = await r.newCl("to shelve");

      const ed = await r.open("edit", ["a.txt"], { cl, content: "shelved version\n" });
      assert.equal(ed.status, 0, ed.stderr);

      const shelve = await r.runSd(["shelf", "save", cl]);
      assert.equal(shelve.status, 0, shelve.stderr);
      const shelfId = (/* SAFETY: asserted as { data: Array<{ id: string }> }. */ JSON.parse(shelve.stdout) as { data: Array<{ id: string }> }).data[0].id;
      // revert local changes
      await r.runSd(["revert", "a.txt"]);
      r.writeFile("a.txt", "hello\n");

      const restore = await r.runSd(["shelf", "restore", shelfId]);
      assert.equal(restore.status, 0, restore.stderr);
      assert.match(r.readFile("a.txt"), /shelved version/);
    } finally {
      r.destroy();
    }
  });
});

describe("sync", () => {
  it("sync with no args is a no-op when HEAD is current", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSd(["sync"]);
      assert.equal(out.status, 0, out.stderr);
    } finally {
      r.destroy();
    }
  });
});

describe("help", () => {
  it("sd help lists commands", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSd(["help"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout + out.stderr, /status|submit|diff/);
    } finally {
      r.destroy();
    }
  });

  it("sd help <command> shows per-command help", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSd(["help", "submit"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout + out.stderr, /submit/i);
    } finally {
      r.destroy();
    }
  });
});

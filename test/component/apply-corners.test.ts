import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import { changeArchivePath } from "../support/archivePath.js";
import type { JsonObject } from "../../src/domain/json.js";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

type JsonEnvelope = {
  ok: boolean;
  command: string;
  data?: Array<JsonObject>;
  error?: string;
  hint?: string;
};

type PendingFile = {
  depotPath: string;
  workspacePath: string;
  action: string;
};

type PendingState = {
  changelists: Record<string, { files: PendingFile[] }>;
};

function parseJson(stdout: string): JsonEnvelope {
  return /* SAFETY: asserted as JsonEnvelope. */ JSON.parse(stdout) as JsonEnvelope;
}

describe("apply", () => {
  it("applies a packed edit into a newly minted pending changelist", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "init"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "packed\n" });
      const archivePath = changeArchivePath(r);
      const packOut = await r.runSd(["pack", "default", "-o", archivePath]);
      assert.equal(packOut.status, 0, packOut.stderr);

      const revertOut = await r.runSd(["revert", "-a"]);
      assert.equal(revertOut.status, 0, revertOut.stderr);
      assert.equal(r.readFile("a.txt"), "base\n");

      const applyOut = await r.runSd(["apply", archivePath]);
      assert.equal(applyOut.status, 0, applyOut.stderr);

      const envelope = parseJson(applyOut.stdout);
      assert.equal(envelope.ok, true);
      assert.equal(envelope.command, "apply");
      const cl = (/* SAFETY: asserted as JsonObject | undefined. */ envelope.data?.[0] as JsonObject | undefined)?.cl;
      assert.equal(runtimeTypeName(cl), "string");

      const pending = /* SAFETY: asserted as PendingState. */ r.readPending() as PendingState;
      assert.ok(pending.changelists[/* SAFETY: asserted as string. */ cl as string]);
      const entry = pending.changelists[/* SAFETY: asserted as string. */ cl as string].files.find((file) => file.depotPath === "//depot/a.txt");
      assert.ok(entry, `expected a.txt to be opened by apply in ${cl}`);
      assert.equal(entry?.action, "edit");
      assert.equal(r.readFile("a.txt"), "packed\n");
    } finally {
      r.destroy();
    }
  });

  it("applies a pack into an explicit pending changelist", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "init"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "packed\n" });
      const archivePath = changeArchivePath(r);
      const packOut = await r.runSd(["pack", "default", "-o", archivePath]);
      assert.equal(packOut.status, 0, packOut.stderr);

      const revertOut = await r.runSd(["revert", "-a"]);
      assert.equal(revertOut.status, 0, revertOut.stderr);
      assert.equal(r.readFile("a.txt"), "base\n");

      const targetCl = await r.newCl("target");
      const applyOut = await r.runSd(["apply", "-c", targetCl, archivePath]);
      assert.equal(applyOut.status, 0, applyOut.stderr);

      const pending = /* SAFETY: asserted as PendingState. */ r.readPending() as PendingState;
      const entry = pending.changelists[targetCl]?.files.find((file) => file.depotPath === "//depot/a.txt");
      assert.ok(entry, `expected a.txt to be applied into ${targetCl}`);
      assert.equal(entry?.action, "edit");
      assert.equal(r.readFile("a.txt"), "packed\n");
    } finally {
      r.destroy();
    }
  });

  it("apply dry-run explain previews one DPK without creating a changelist", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "init"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "packed\n" });
      const archivePath = changeArchivePath(r);
      const packOut = await r.runSd(["pack", "default", "-o", archivePath]);
      assert.equal(packOut.status, 0, packOut.stderr);

      const revertOut = await r.runSd(["revert", "-a"]);
      assert.equal(revertOut.status, 0, revertOut.stderr);
      assert.equal(r.readFile("a.txt"), "base\n");

      const pendingBefore = /* SAFETY: asserted as PendingState. */ r.readPending() as PendingState;
      const previewOut = await r.runSd(["apply", "-n", "-d", "show plan", archivePath]);
      assert.equal(previewOut.status, 0, previewOut.stderr);

      const previewText = `${previewOut.stdout}\n${previewOut.stderr}`;
      assert.match(previewText, /a\.txt|\/\/depot\/a\.txt/i);
      assert.match(previewText, /edit|change|changelist|package/i);

      const pendingAfter = /* SAFETY: asserted as PendingState. */ r.readPending() as PendingState;
      assert.deepEqual(pendingAfter, pendingBefore);
      assert.equal(r.readFile("a.txt"), "base\n");
    } finally {
      r.destroy();
    }
  });
});

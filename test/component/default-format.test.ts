// soda is JSON-ONLY: every command emits a JSON envelope, and there is no
// human/text output format. These tests pin that contract: the success
// envelope, the kind-discriminated streams, and the JSON error envelope.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { TestRepo } from "./harness.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

describe("output format / JSON is the only format", () => {
  it("status emits a JSON envelope with a stream-neutral summary", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const js = /* SAFETY: asserted as { ok: boolean; command: string; data: { summary: Record<string, string | number | boolean> }; }. */ JSON.parse((await r.runSdRaw(["status"])).stdout) as {
        ok: boolean;
        command: string;
        data: { summary: Record<string, string | number | boolean> };
      };
      assert.equal(js.ok, true);
      assert.equal(js.command, "status");
      const summary = js.data.summary;
      assert.ok(summary, "expected a status summary record");
      assert.equal(summary.branch, "main");
    } finally {
      r.destroy();
    }
  });

  it("status summary exposes the remote-derived repository identity", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.setGitConfig("remote.origin.url", "https://github.com/supermem613/soda.git");
      const js = /* SAFETY: asserted as { data: { summary: Record<string, string | number | boolean | null> & { mainRepo: Record<string, string | null> } }; }. */ JSON.parse((await r.runSdRaw(["status"])).stdout) as {
        data: { summary: Record<string, string | number | boolean | null> & { mainRepo: Record<string, string | null> } };
      };
      const summary = js.data.summary;
      assert.equal(summary.remoteUrl, "https://github.com/supermem613/soda.git", "summary should expose the raw origin URL");
      assert.equal(summary.repository, "supermem613/soda", "summary should expose the normalized owner/name");
      const mainRepo = summary.mainRepo;
      assert.equal(mainRepo.root, summary.repoRoot, "mainRepo root should match the inspected root in a normal worktree");
      assert.equal(mainRepo.remoteUrl, "https://github.com/supermem613/soda.git", "mainRepo should expose the raw origin URL");
      assert.equal(mainRepo.repository, "supermem613/soda", "mainRepo should expose the normalized owner/name");
      assert.equal(mainRepo.name, "soda", "mainRepo name should use the repository leaf when a remote is configured");
    } finally {
      r.destroy();
    }
  });

  it("status summary reports null repository identity when no remote is configured", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const js = /* SAFETY: asserted as { data: { summary: Record<string, string | number | boolean | null> & { mainRepo: Record<string, string | null> } }; }. */ JSON.parse((await r.runSdRaw(["status"])).stdout) as {
        data: { summary: Record<string, string | number | boolean | null> & { mainRepo: Record<string, string | null> } };
      };
      const summary = js.data.summary;
      assert.equal(summary.remoteUrl, null, "summary remoteUrl is null without a remote");
      assert.equal(summary.repository, null, "summary repository is null without a remote");
      const mainRepo = summary.mainRepo;
      assert.equal(mainRepo.root, summary.repoRoot, "mainRepo root should match the inspected root in a normal worktree");
      assert.equal(mainRepo.remoteUrl, null, "mainRepo remoteUrl is null without a remote");
      assert.equal(mainRepo.repository, null, "mainRepo repository is null without a remote");
      assert.equal(mainRepo.name, path.basename(String(summary.repoRoot)), "mainRepo name should fall back to the root basename");
    } finally {
      r.destroy();
    }
  });

  it("opened emits a changelist-nested file JSON stream", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"]);
      const js = /* SAFETY: asserted as { ok: boolean; command: string; data: { changelists: Array<{ cl: string; files: unknown[] }> }; }. */ JSON.parse((await r.runSdRaw(["opened"])).stdout) as {
        ok: boolean;
        command: string;
        data: { changelists: Array<{ cl: string; files: unknown[] }> };
      };
      assert.equal(js.ok, true);
      assert.equal(js.command, "opened");
      // opened nests files under their owning changelist: data.changelists[]
      // each carrying a files[] array.
      assert.ok(js.data.changelists.length > 0, `expected a changelist record: ${JSON.stringify(js.data)}`);
      assert.ok(
        js.data.changelists.some((c) => c.files.length > 0),
        `expected a file record: ${JSON.stringify(js.data)}`,
      );
    } finally {
      r.destroy();
    }
  });

  it("a SodaError surfaces as a JSON error envelope", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSdRaw(["submit", "-d", "nothing"]);
      assert.notEqual(out.status, 0);
      const js = /* SAFETY: asserted as { ok: boolean; command: string; error: string }. */ JSON.parse(out.stdout) as { ok: boolean; command: string; error: string };
      assert.equal(js.ok, false);
      assert.equal(js.command, "submit");
      assert.ok(isRuntimeString(js.error) && js.error.length > 0);
    } finally {
      r.destroy();
    }
  });

  it("a removed format flag like --text surfaces as a JSON error envelope", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSdRaw(["--text", "status"]);
      assert.notEqual(out.status, 0, "--text is no longer a valid flag");
      const js = /* SAFETY: asserted as { ok: boolean; error: string }. */ JSON.parse(out.stdout) as { ok: boolean; error: string };
      assert.equal(js.ok, false);
      assert.match(js.error, /unknown option|--text/i);
      assert.equal(out.stderr, "", "parse errors are JSON on stdout, not human text on stderr");
    } finally {
      r.destroy();
    }
  });

  it("the removed prompt command surfaces as a shared command error", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSdRaw(["prompt"]);
      assert.notEqual(out.status, 0);
      const js = /* SAFETY: asserted as { ok: boolean; error: string }. */ JSON.parse(out.stdout) as { ok: boolean; error: string };
      assert.equal(js.ok, false);
      assert.match(js.error, /unknown command|prompt/i);
    } finally {
      r.destroy();
    }
  });
});

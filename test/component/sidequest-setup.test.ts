// Sidequest auto-setup — the executable spec for dependency bootstrap on
// `sd sidequest start`. A fresh sidequest worktree has no node_modules (it is
// gitignored, so git never materializes it), which makes eslint/build fail. On
// start, soda detects the project's package manager and runs a best-effort
// install so the worktree is usable. Detection and install failures never fail
// sidequest creation; the outcome is reported on the started record.
//
// These tests run fully in-process: the MemGitBackend stubs runSetup so no real
// package manager is spawned. They assert the observable contract (the
// bootstrap* fields on the started record), not backend internals.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { TestRepo } from "./harness.js";

function mkRoot(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sq-setup-")));
}

interface StartRecord {
  name?: string;
  status?: string;
  bootstrapStatus?: string;
  bootstrapManager?: string;
  bootstrapCommand?: string;
  bootstrapReason?: string;
  bootstrapHint?: string;
}

async function start(r: TestRepo, name: string, root: string, extra: string[] = []): Promise<StartRecord> {
  const res = await r.runSd(["sidequest", "start", name, "-r", root, ...extra]);
  assert.equal(res.status, 0, `start failed: ${res.stderr || res.stdout}`);
  const parsed = /* SAFETY: asserted as { ok: boolean; data: StartRecord[] }. */ JSON.parse(res.stdout) as { ok: boolean; data: StartRecord[] };
  assert.ok(parsed.ok, "start emits an ok envelope");
  return parsed.data.find((d) => d.name === name) ?? parsed.data[0];
}

describe("sd sidequest start — dependency auto-setup", () => {
  it("installs dependencies for a node project and reports installed", async () => {
    const r = new TestRepo({ seed: [["package.json", '{"name":"demo"}\n', "c1"]] });
    const root = mkRoot();
    try {
      const rec = await start(r, "feat", root);
      assert.equal(rec.status, "started", "the sidequest still starts");
      assert.equal(rec.bootstrapStatus, "installed", "a node project is bootstrapped");
      assert.equal(rec.bootstrapManager, "npm", "npm is chosen for a bare package.json");
      assert.equal(rec.bootstrapCommand, "npm install --no-audit --no-fund", "the exact install command is reported");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("prefers npm ci when a lockfile is present", async () => {
    const r = new TestRepo({
      seed: [
        ["package.json", '{"name":"demo"}\n', "c1"],
        ["package-lock.json", "{}\n", "c2"],
      ],
    });
    const root = mkRoot();
    try {
      const rec = await start(r, "feat", root);
      assert.equal(rec.bootstrapStatus, "installed", "the lockfile project is bootstrapped");
      assert.equal(rec.bootstrapCommand, "npm ci --no-audit --no-fund", "a lockfile selects npm ci");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("skips a rush monorepo and reports a hint instead of running it", async () => {
    const r = new TestRepo({ seed: [["rush.json", "{}\n", "c1"]] });
    const root = mkRoot();
    try {
      const rec = await start(r, "feat", root);
      assert.equal(rec.bootstrapStatus, "skipped", "rush is not auto-run");
      assert.ok(rec.bootstrapHint && rec.bootstrapHint.includes("rush"), "a rush install hint is reported");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("skips a non-node repository", async () => {
    const r = new TestRepo({ seed: [["app.txt", "hi\n", "c1"]] });
    const root = mkRoot();
    try {
      const rec = await start(r, "feat", root);
      assert.equal(rec.bootstrapStatus, "skipped", "a repo with no package.json is skipped");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("honors -s off to skip bootstrap for a node project", async () => {
    const r = new TestRepo({ seed: [["package.json", '{"name":"demo"}\n', "c1"]] });
    const root = mkRoot();
    try {
      const rec = await start(r, "feat", root, ["-s", "off"]);
      assert.equal(rec.bootstrapStatus, "skipped", "-s off disables bootstrap");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});

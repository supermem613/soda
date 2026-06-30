import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

function copyCliFixture(): string {
  const fixtureRoot = mkdtempSync(path.join(os.tmpdir(), "soda-update-cli-"));
  const fixtureInstallDir = path.join(fixtureRoot, "install");
  const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
  cpSync(path.join(repoRoot, "dist"), path.join(fixtureInstallDir, "dist"), { recursive: true });
  cpSync(path.join(repoRoot, "node_modules"), path.join(fixtureInstallDir, "node_modules"), { recursive: true });
  writeFileSync(path.join(fixtureInstallDir, "package.json"), readFileSync(path.join(repoRoot, "package.json"), "utf8"));
  return path.join(fixtureInstallDir, "dist", "cli.js");
}

describe("update", () => {
  it("reports a clear CLI error when the install directory is not a git repo", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    const fixtureCli = copyCliFixture();
    try {
      const child = spawnSync(process.execPath, [fixtureCli, "update"], {
        cwd: r.cwd,
        encoding: "utf8",
        env: {
          ...process.env,
          HOME: r.home,
          USERPROFILE: r.home,
          LOCALAPPDATA: path.join(r.home, "AppData", "Local"),
          GIT_CONFIG_GLOBAL: path.join(r.home, ".gitconfig-empty"),
          GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
        },
      });
      assert.equal(child.status, 1, child.stderr || child.stdout);
      const envelope = JSON.parse(child.stdout) as { ok: boolean; command: string; error?: string; hint?: string };
      assert.equal(envelope.ok, false);
      assert.equal(envelope.command, "update");
      assert.match(envelope.error ?? "", /UPDATE_FAILED/i);
      assert.match(envelope.hint ?? "", /not a git repo/i);
    } finally {
      r.destroy();
      rmSync(path.dirname(fixtureCli), { recursive: true, force: true });
    }
  });
});

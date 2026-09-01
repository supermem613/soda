import { strict as assert } from "node:assert";
import {
  appendFileSync,
  cpSync,
  mkdtempSync,
  mkdirSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { statusBranchV2ZViaFs, statusPorcelainV1ZViaFs } from "../../src/git/plumbing.js";
import { installRunnerGitBackend } from "../support/testBackend.js";

test("FS porcelain omits gitignored untracked files", () => {
  installRunnerGitBackend("production");
  const repoRoot = mkdtempSync(join(tmpdir(), "soda-fs-ignore-"));
  try {
    const seedRoot = join(process.cwd(), "test", "fixtures", "interlock-plain-seed");
    for (const child of readdirSync(seedRoot)) {
      const destination = child === "dot-git" ? ".git" : child;
      cpSync(join(seedRoot, child), join(repoRoot, destination), { recursive: true });
    }

    writeFileSync(join(repoRoot, ".gitignore"), Buffer.from("bin/\r\nobj/\r\n*.log\r\n", "utf8"));
    appendFileSync(join(repoRoot, ".git", "info", "exclude"), Buffer.from("exclude-me.txt\r\n", "utf8"));

    mkdirSync(join(repoRoot, "src", "app", "bin"), { recursive: true });
    writeFileSync(join(repoRoot, "src", "app", "bin", "out.dll"), "untracked\n");
    writeFileSync(join(repoRoot, "probe.log"), "untracked\n");
    writeFileSync(join(repoRoot, "exclude-me.txt"), "untracked\n");
    writeFileSync(join(repoRoot, "keep-me.txt"), "untracked\n");

    const v1 = statusPorcelainV1ZViaFs(repoRoot);
    const v2 = statusBranchV2ZViaFs(repoRoot);
    assert.notEqual(v1, null);
    assert.notEqual(v2, null);

    assert.ok(v1.stdout.includes("?? keep-me.txt"));
    assert.ok(v2.stdout.includes("? keep-me.txt"));

    for (const ignoredPath of ["src/app/bin/out.dll", "probe.log", "exclude-me.txt"]) {
      assert.equal(
        v1.stdout.includes(ignoredPath),
        false,
        "ignored untracked paths still appear in FS porcelain stdout",
      );
      assert.equal(
        v2.stdout.includes(ignoredPath),
        false,
        "ignored untracked paths still appear in FS porcelain stdout",
      );
    }
  } finally {
    rmSync(repoRoot, { recursive: true, force: true });
  }
});

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { reclaimSidequests } from "../../src/commands/sidequest.js";
import { SodaError } from "../../src/errors.js";
import type { GlobalCtx } from "../../src/context.js";
import type { SidequestEntry } from "../../src/domain/types.js";
import { mutateGlobalSidequests, readGlobalSidequests } from "../../src/workspace/globalSidequests.js";
import { reclaimRegisteredOrphanedSidequests, sweepOrphanedSidequests } from "../../src/workspace/sidequestReclaim.js";
import { getHostFs, setHostFs } from "../../src/platform/hostFs.js";
import { profileSidequestsRegistryPath } from "../../src/config/paths.js";
import { isRuntimeFunction, isRuntimeString } from "../../src/domain/runtime-type.js";

function makeEntry(name: string, targetPath: string, repoRoot: string, state: SidequestEntry["state"]): SidequestEntry {
  return {
    name,
    path: targetPath,
    wtName: `${name}-wt`,
    originWtName: `${name}-origin-wt`,
    repoRoot,
    stream: `${name}-stream`,
    originStream: `${name}-origin-stream`,
    originRef: "refs/heads/main",
    baseSha: "0000000000000000000000000000000000000000",
    state,
    createdAt: new Date().toISOString(),
  };
}

describe("sd sidequest reclaim semantics", () => {
  it("reclaim safely removes missing-origin husks and isolates auto-sweep failures", async () => {
    const homeDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sidequest-reclaim-unit-")));
    const repoRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sidequest-reclaim-repo-")));
    fs.mkdirSync(path.join(repoRoot, ".git"), { recursive: true });

    const missingOriginTarget = path.join(homeDir, "missing-origin");
    const failingTarget = path.join(homeDir, "failing");
    const laterTarget = path.join(homeDir, "later");
    fs.mkdirSync(missingOriginTarget, { recursive: true });
    fs.mkdirSync(failingTarget, { recursive: true });
    fs.mkdirSync(laterTarget, { recursive: true });

    try {
      await mutateGlobalSidequests(homeDir, (registry) => {
        registry.sidequests["missing-origin"] = makeEntry("missing-origin", missingOriginTarget, path.join(repoRoot, "missing-origin-repo"), "orphaned");
        registry.sidequests["sweep-failing"] = makeEntry("sweep-failing", failingTarget, repoRoot, "orphaned");
        registry.sidequests["sweep-later"] = makeEntry("sweep-later", laterTarget, repoRoot, "orphaned");
      });

      const missingOriginOutcomes = await reclaimRegisteredOrphanedSidequests(
        [{ name: "missing-origin", path: missingOriginTarget, repoRoot: path.join(repoRoot, "missing-origin-repo") }],
        homeDir,
        (_repoRoot, _dir) => {
          throw new Error("missing-origin should fall back to filesystem removal");
        },
      );
      assert.deepEqual(
        missingOriginOutcomes.map((outcome) => ({ name: outcome.name, status: outcome.status })),
        [{ name: "missing-origin", status: "removed" }],
      );
      assert.equal(fs.existsSync(missingOriginTarget), false, "missing-origin target path is physically removed");
      const missingOriginRegistry = readGlobalSidequests(homeDir);
      assert.equal(missingOriginRegistry.sidequests["missing-origin"], undefined, "missing-origin registration is deleted after filesystem fallback removal");

      const remover = (_repoRoot: string, dir: string): boolean => {
        if (dir === failingTarget) {
          throw new Error("boom");
        }
        if (dir === laterTarget) {
          fs.rmSync(dir, { recursive: true, force: true });
          return true;
        }
        return false;
      };
      await sweepOrphanedSidequests(repoRoot, homeDir, remover);

      const registry = readGlobalSidequests(homeDir);
      assert.ok(registry.sidequests["sweep-failing"], "failing target remains registered when remover throws");
      assert.equal(registry.sidequests["sweep-failing"]?.state, "orphaned", "failing target stays orphaned after remover exception");
      assert.equal(registry.sidequests["sweep-later"], undefined, "later target is removed after a prior remover failure");
      assert.equal(fs.existsSync(failingTarget), true, "failing target path remains on disk after remover throws");
      assert.equal(fs.existsSync(laterTarget), false, "later target path is removed after a prior remover failure");
    } finally {
      fs.rmSync(homeDir, { recursive: true, force: true });
      fs.rmSync(repoRoot, { recursive: true, force: true });
    }
  });

  it("auto-sweep isolates registry read failures", async () => {
    const homeDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sidequest-reclaim-unit-")));
    const repoRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sidequest-reclaim-repo-")));
    fs.mkdirSync(path.join(repoRoot, ".git"), { recursive: true });

    const targetPath = path.join(homeDir, "isolated-orphan");
    fs.mkdirSync(targetPath, { recursive: true });

    const registryPath = profileSidequestsRegistryPath(homeDir);
    const originalHostFs = getHostFs();
    let registryReadAttempts = 0;

    try {
      await mutateGlobalSidequests(homeDir, (registry) => {
        registry.sidequests["isolated-orphan"] = makeEntry("isolated-orphan", targetPath, repoRoot, "orphaned");
      });

      const proxyHostFs = /* SAFETY: asserted as typeof originalHostFs. */ new Proxy(originalHostFs, {
        get(target, prop, _receiver) {
          const value = target[/* SAFETY: asserted as keyof typeof target. */ prop as keyof typeof target];
          if (!isRuntimeFunction(value)) {
            return value;
          }
          return (...args: unknown[]) => {
            if (prop === "readFileSync" && isRuntimeString(args[0]) && path.resolve(args[0]) === registryPath) {
              registryReadAttempts += 1;
              if (registryReadAttempts > 1) {
                throw new Error("injected registry read failure");
              }
            }
            return Function.prototype.apply.call(value, target, args);
          };
        },
      }) as typeof originalHostFs;
      setHostFs(proxyHostFs);

      await assert.doesNotReject(() => sweepOrphanedSidequests(repoRoot, homeDir, () => false));

      setHostFs(originalHostFs);
      const registry = readGlobalSidequests(homeDir);
      assert.ok(registry.sidequests["isolated-orphan"], "the orphan remains registered after auto-sweep isolation");
      assert.equal(registry.sidequests["isolated-orphan"]?.state, "orphaned", "the orphan stays orphaned after auto-sweep isolation");
      assert.equal(fs.existsSync(targetPath), true, "the orphan target remains on disk after auto-sweep isolation");
    } finally {
      setHostFs(originalHostFs);
      fs.rmSync(homeDir, { recursive: true, force: true });
      fs.rmSync(repoRoot, { recursive: true, force: true });
    }
  });

  it("reclaim reports existing removal outcomes and retains pinned orphans", async () => {
    const homeDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sidequest-reclaim-unit-")));
    const repoRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sidequest-reclaim-repo-")));
    const removedTarget = path.join(homeDir, "removed-existing");
    const missingTarget = path.join(homeDir, "removed-missing");
    const retainedTarget = path.join(homeDir, "retained");
    const activeTarget = path.join(homeDir, "active");
    fs.mkdirSync(removedTarget, { recursive: true });
    fs.mkdirSync(activeTarget, { recursive: true });

    try {
      await mutateGlobalSidequests(homeDir, (registry) => {
        registry.sidequests["removed-existing"] = makeEntry("removed-existing", removedTarget, repoRoot, "orphaned");
        registry.sidequests["removed-missing"] = makeEntry("removed-missing", missingTarget, repoRoot, "orphaned");
        registry.sidequests["retained"] = makeEntry("retained", retainedTarget, repoRoot, "orphaned");
        registry.sidequests["active"] = makeEntry("active", activeTarget, repoRoot, "active");
      });

      const outcomes = await reclaimRegisteredOrphanedSidequests(
        [
          { name: "removed-existing", path: removedTarget, repoRoot },
          { name: "removed-missing", path: missingTarget, repoRoot },
          { name: "retained", path: retainedTarget, repoRoot },
        ],
        homeDir,
        (_repoRoot, dir) => dir === removedTarget || dir === missingTarget,
      );
      assert.deepEqual(
        outcomes.map((outcome) => ({ name: outcome.name, status: outcome.status })),
        [
          { name: "removed-existing", status: "removed" },
          { name: "removed-missing", status: "removed" },
          { name: "retained", status: "retained" },
        ],
      );

      const registry = readGlobalSidequests(homeDir);
      assert.equal(registry.sidequests["removed-existing"], undefined);
      assert.equal(registry.sidequests["removed-missing"], undefined);
      const retainedEntry = registry.sidequests["retained"];
      assert.ok(retainedEntry, "retained orphan stays registered");
      assert.equal(retainedEntry.state, "orphaned", "retained orphan keeps its durable orphan state");
      const activeEntry = registry.sidequests["active"];
      assert.ok(activeEntry, "non-targeted active sidequest remains registered");
      assert.equal(activeEntry.state, "active", "non-targeted active sidequest remains unchanged");

      const gctx = /* SAFETY: asserted as GlobalCtx. */ {
        cwd: repoRoot,
        globals: /* SAFETY: asserted as GlobalCtx["globals"]. */ {} as GlobalCtx["globals"],
        repoRoot: null,
        mainRepoRoot: null,
        wtName: null,
        homeDir,
      } as GlobalCtx;

      await assert.rejects(
        reclaimSidequests("retained", gctx, () => false),
        <TUnparsed>(err: TUnparsed) => {
          assert.ok(err instanceof SodaError, "command helper should reject retained orphans as SodaError");
          assert.equal(err.exitCode, 1, "retained orphan should fail with exitCode 1");
          assert.deepEqual(err.detail, {
            command: "sidequest",
            results: [{ name: "retained", path: retainedTarget, status: "retained" }],
          });
          return true;
        },
      );
    } finally {
      fs.rmSync(homeDir, { recursive: true, force: true });
      fs.rmSync(repoRoot, { recursive: true, force: true });
    }
  });
});

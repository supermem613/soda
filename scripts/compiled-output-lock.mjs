import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import { lock } from "proper-lockfile";

export async function withCompiledOutputLock(root, criticalFn) {
  const lockDir = path.join(root, "test-results");
  const lockPath = path.join(lockDir, ".compiled-tests.lock");

  mkdirSync(lockDir, { recursive: true });
  if (!existsSync(lockPath)) {
    writeFileSync(lockPath, "", "utf8");
  }

  let release;
  try {
    release = await lock(lockPath, {
      realpath: false,
      stale: 30000,
      retries: {
        retries: 50,
        factor: 1.2,
        minTimeout: 20,
        maxTimeout: 200,
      },
    });
    return await criticalFn();
  } finally {
    if (release) {
      await release();
    }
  }
}

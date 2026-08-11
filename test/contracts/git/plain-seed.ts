import fs from "node:fs";
import path from "node:path";

const PLAIN_SEED_FIXTURE = path.resolve(process.cwd(), "test/fixtures/interlock-plain-seed");

/** Zero-git SETUP: copy checked-in plain seed (dot-git -> .git). */
export function materializePlainSeed(repoRoot: string): void {
  for (const name of fs.readdirSync(repoRoot)) {
    fs.rmSync(path.join(repoRoot, name), { recursive: true, force: true });
  }
  fs.cpSync(PLAIN_SEED_FIXTURE, repoRoot, { recursive: true });
  fs.renameSync(path.join(repoRoot, "dot-git"), path.join(repoRoot, ".git"));
}

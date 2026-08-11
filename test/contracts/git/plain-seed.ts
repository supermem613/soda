import fs from "node:fs";
import path from "node:path";

const PLAIN_SEED_FIXTURE = path.resolve(process.cwd(), "test/fixtures/interlock-plain-seed");

/** Zero-git SETUP: copy checked-in plain seed (dot-git contents -> .git). */
export function materializePlainSeed(repoRoot: string): void {
  for (const name of fs.readdirSync(repoRoot)) {
    fs.rmSync(path.join(repoRoot, name), { recursive: true, force: true });
  }
  // Copy into .git directly. Windows often EPERM on rename(dot-git -> .git).
  for (const name of fs.readdirSync(PLAIN_SEED_FIXTURE)) {
    const from = path.join(PLAIN_SEED_FIXTURE, name);
    const to = path.join(repoRoot, name === "dot-git" ? ".git" : name);
    fs.cpSync(from, to, { recursive: true });
  }
}

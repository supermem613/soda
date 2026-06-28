// Regenerate golden corpus snapshots.
//
//   npx tsx scripts/update-goldens.ts            # regenerate ALL
//   npx tsx scripts/update-goldens.ts info       # only scenarios with "info" in name
//
// Run after intentional output format changes. Always review the resulting
// diff before committing. Goldens are the contract.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { scenarios } from "../test/golden/scenarios.js";
import { normalize } from "../test/e2e/harness.js";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const CORPUS = path.resolve(HERE, "..", "test", "golden", "corpus");

const filter = process.argv[2];
let updated = 0;
let skipped = 0;

for (const sc of scenarios) {
  if (filter && !sc.name.includes(filter)) {
    continue;
  }
  if (sc.skip) {
    console.log(`SKIP ${sc.name}: ${sc.skip}`);
    skipped++;
    continue;
  }
  const dir = path.join(CORPUS, sc.name);
  fs.mkdirSync(dir, { recursive: true });

  const { repo, result } = await sc.run();
  try {
    const ctx = { cwd: repo.cwd, home: repo.home };
    const stdout = normalize(result.stdout, ctx);
    const stderr = normalize(result.stderr, ctx);

    fs.writeFileSync(path.join(dir, "stdout.txt"), stdout);
    if (stderr.length > 0) {
      fs.writeFileSync(path.join(dir, "stderr.txt"), stderr);
    } else {
      const sp = path.join(dir, "stderr.txt");
      if (fs.existsSync(sp)) {
        fs.unlinkSync(sp);
      }
    }
    if (result.status !== 0) {
      fs.writeFileSync(path.join(dir, "exit-code.txt"), String(result.status) + "\n");
    } else {
      const ep = path.join(dir, "exit-code.txt");
      if (fs.existsSync(ep)) {
        fs.unlinkSync(ep);
      }
    }
    console.log(`OK   ${sc.name}  (status=${result.status}, ${stdout.length}b stdout)`);
    updated++;
  } finally {
    repo.destroy();
  }
}

console.log(`\nDone. ${updated} updated, ${skipped} skipped.`);

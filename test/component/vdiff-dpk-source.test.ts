import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { fs } from "../../src/platform/hostFs.js";
import { TestRepo } from "./harness.js";

describe("vdiff dpk source", () => {
  it("sd vdiff renders a positional .dpk pack as an offline two-pane diff view", async () => {
    const r = new TestRepo({ seed: [["a.txt", "line1\nline2\nline3\n", "init"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "line1\nCHANGED\nline3\n" });

      const packPath = path.join(r.cwd, "change.dpk");
      const pack = await r.runSd(["pack", "default", "-o", packPath]);
      assert.equal(pack.status, 0, pack.stderr || pack.stdout);

      const htmlPath = path.join(r.cwd, "dpk-view.html");
      // A positional .dpk is an offline, read-only viewer that never touches
      // workspace state, so it produces no journal record. Like the sibling
      // --from-diff path, it is exercised through the harness with the
      // journal-capture contract skipped rather than the repo-bound runSd.
      const view = await r.runCliHarness(["vdiff", packPath, "--html", htmlPath], { skipJournalContract: true });
      assert.equal(view.status, 0, `sd vdiff <pack.dpk> --html should succeed: ${view.stderr || view.stdout}`);

      const html = fs.readFileSync(htmlPath, "utf8");
      assert.ok(html.includes("a.txt"), "vdiff HTML should list the DPK's changed file");
      assert.ok(html.includes("CHANGED"), "vdiff HTML should render the DPK's reconstructed changed content");
    } finally {
      r.destroy();
    }
  });
});

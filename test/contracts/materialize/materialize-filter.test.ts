// AUDIT KEEP_REAL_GIT: custom clean/smudge filter drivers run only under real git; MemoryPal models EOL only
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import path from "node:path";

import { worktreeForm } from "../../../src/git/materialize.js";
import { RealSdRepo } from "../../support/realSdRepo.js";

// Byte sources handed to the materialization helper are already in git's
// stored/blob form. They must be stored verbatim and only smudged, never cleaned
// a second time. A rot13 filter is its own inverse, so cleaning twice is
// observably wrong: it produces the original blob bytes instead of the smudged
// checkout form. This locks that worktreeForm matches a native checkout under a
// non-idempotent custom clean filter.

const rot13 = (s: string): string =>
  s.replace(/[A-Za-z]/g, (c) => {
    const base = c <= "Z" ? 65 : 97;
    return String.fromCharCode(base + ((c.charCodeAt(0) - base + 13) % 26));
  });

describe("worktreeForm smudges byte sources without re-cleaning them", () => {
  it("matches a native checkout under a self-inverse (non-idempotent-clean) filter", () => {
    const r = new RealSdRepo();
    try {
      // A rot13 clean/smudge driver via `tr`, which git runs through its bundled
      // sh on every platform. rot13(rot13(x)) === x, so a second clean pass is
      // the identity and would cancel the smudge. tr avoids spawning node, whose
      // inherited NODE_OPTIONS loader would crash inside the filter subprocess.
      const rot13Cmd = "tr 'A-Za-z' 'N-ZA-Mn-za-m'";
      r.git(["config", "filter.rot13.clean", rot13Cmd]);
      r.git(["config", "filter.rot13.smudge", rot13Cmd]);
      r.git(["config", "filter.rot13.required", "true"]);
      // Pin EOL off locally so the assertion isolates the custom filter and does
      // not depend on the ambient global autocrlf of the machine running tests.
      r.git(["config", "core.autocrlf", "false"]);
      nodeFs.writeFileSync(path.join(r.cwd, ".gitattributes"), "data.txt filter=rot13\n");

      // Blob/clean form: the bytes a caller hands the helper.
      const cleanForm = Buffer.from("Hello, Soda materialization!\n", "utf8");
      // Native checkout applies the smudge exactly once.
      const expected = rot13(cleanForm.toString("utf8"));

      const got = worktreeForm(r.cwd, "data.txt", { bytes: cleanForm }).toString("utf8");

      assert.equal(got, expected, "byte source must be smudged once, matching a native checkout");
    } finally {
      r.destroy();
    }
  });
});

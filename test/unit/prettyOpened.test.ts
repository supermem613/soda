// Unit tests for the pretty `sd opened -p` formatter.
//
// The formatter is a pure function that takes a list of changelists with
// file entries plus rendering options and returns the full text block. The
// implementation lives at src/output/prettyOpened.ts and is intentionally
// decoupled from sidecar I/O so we can test every formatting branch without
// spinning up a TestRepo.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import {
  formatOpenedPretty,
  ANSI,
  type PrettyChangelist,
} from "../../src/output/prettyOpened.js";

const REPO = process.platform === "win32" ? "C:\\repo" : "/repo";

function file(rel: string, action: PrettyChangelist["files"][number]["action"] = "edit"): PrettyChangelist["files"][number] {
  return {
    workspacePath: path.join(REPO, rel),
    depotPath: "//depot/" + rel.split(path.sep).join("/"),
    action,
    type: "text",
    haveRev: "1",
  };
}

function cl(name: string, description: string, files: PrettyChangelist["files"]): PrettyChangelist {
  return { cl: name, description, files };
}

function countOccurrences(haystack: string, needle: string): number {
  if (needle.length === 0) {
    return 0;
  }
  let count = 0;
  let i = 0;
  for (;;) {
    const k = haystack.indexOf(needle, i);
    if (k < 0) {
      return count;
    }
    count += 1;
    i = k + needle.length;
  }
}

describe("formatOpenedPretty / empty input", () => {
  it("returns empty string when given zero changelists", () => {
    const out = formatOpenedPretty([], { color: false, repoRoot: REPO });
    assert.equal(out, "");
  });

  it("returns empty string when only an empty default CL remains", () => {
    const out = formatOpenedPretty(
      [cl("default", "", [])],
      { color: false, repoRoot: REPO },
    );
    assert.equal(out, "");
  });

  it("renders a non-default CL header even with zero files", () => {
    const out = formatOpenedPretty(
      [cl("1234.1", "wip", [])],
      { color: false, repoRoot: REPO },
    );
    assert.match(out, /1234\.1 \(0 files\)/);
    assert.match(out, /wip/);
  });
});

describe("formatOpenedPretty / header format", () => {
  it("singular file: header reads '<cl> (1 file)'", () => {
    const out = formatOpenedPretty(
      [cl("default", "", [file("a.txt")])],
      { color: false, repoRoot: REPO },
    );
    assert.match(out, /^\ndefault \(1 file\)\n/);
  });

  it("plural files: header reads '<cl> (N files)'", () => {
    const out = formatOpenedPretty(
      [cl("default", "", [file("a.txt"), file("b.txt"), file("c.txt")])],
      { color: false, repoRoot: REPO },
    );
    assert.match(out, /^\ndefault \(3 files\)\n/);
  });

  it("header followed by 28-underscore separator and blank line", () => {
    const out = formatOpenedPretty(
      [cl("default", "", [file("a.txt")])],
      { color: false, repoRoot: REPO },
    );
    assert.match(out, /\ndefault \(1 file\)\n_{28}\n\n/);
  });

  it("non-default CL with description includes ' - <description>' suffix", () => {
    const out = formatOpenedPretty(
      [cl("1234.1", "fix nasty bug", [file("a.txt")])],
      { color: false, repoRoot: REPO },
    );
    assert.match(out, /\n1234\.1 \(1 file\) - fix nasty bug\n/);
  });

  it("non-default CL with EMPTY description omits the dash suffix", () => {
    const out = formatOpenedPretty(
      [cl("1234.1", "", [file("a.txt")])],
      { color: false, repoRoot: REPO },
    );
    assert.match(out, /\n1234\.1 \(1 file\)\n/);
    assert.doesNotMatch(out, /1234\.1 \(1 file\) -/);
  });

  it("non-default CL with whitespace-only description omits the dash suffix", () => {
    const out = formatOpenedPretty(
      [cl("1234.1", "   \n   ", [file("a.txt")])],
      { color: false, repoRoot: REPO },
    );
    assert.doesNotMatch(out, /1234\.1 \(1 file\) -/);
  });

  it("default CL with description present still does NOT show description", () => {
    const out = formatOpenedPretty(
      [cl("default", "should-not-show", [file("a.txt")])],
      { color: false, repoRoot: REPO },
    );
    assert.match(out, /\ndefault \(1 file\)\n/);
    assert.doesNotMatch(out, /should-not-show/);
  });

  it("multi-line description is collapsed to its first non-empty line", () => {
    const out = formatOpenedPretty(
      [cl("1234.1", "first line\nsecond line\nthird line", [file("a.txt")])],
      { color: false, repoRoot: REPO },
    );
    assert.match(out, /\n1234\.1 \(1 file\) - first line\n/);
    assert.doesNotMatch(out, /second line/);
  });
});

describe("formatOpenedPretty / changelist ordering", () => {
  it("sorts changelists lexically by cl name", () => {
    const out = formatOpenedPretty(
      [
        cl("default", "", [file("z.txt")]),
        cl("0001.1", "", [file("a.txt")]),
        cl("0010.1", "", [file("b.txt")]),
      ],
      { color: false, repoRoot: REPO },
    );
    const idxFirst = out.indexOf("0001.1");
    const idxSecond = out.indexOf("0010.1");
    const idxDefault = out.indexOf("default");
    assert.ok(idxFirst > 0 && idxFirst < idxSecond, "0001.1 must precede 0010.1");
    assert.ok(idxSecond < idxDefault, "numbered CLs must precede default ('d' > '0')");
  });

  it("default sorts LAST even when numbered CL slug would lexically follow it (e.g. 'z' > 'd')", () => {
    // Real CL slugs include hex/alpha characters; a slug like "e123.1" or
    // "z999.1" would beat "default" in pure lexical sort. Guard the rule.
    const out = formatOpenedPretty(
      [
        cl("default", "", [file("a.txt")]),
        cl("z999.1", "", [file("b.txt")]),
        cl("e123.1", "", [file("c.txt")]),
      ],
      { color: false, repoRoot: REPO },
    );
    const idxE = out.indexOf("e123.1");
    const idxZ = out.indexOf("z999.1");
    const idxDefault = out.indexOf("default");
    assert.ok(idxE > 0, "e123.1 missing");
    assert.ok(idxZ > 0, "z999.1 missing");
    assert.ok(idxDefault > 0, "default missing");
    assert.ok(idxE < idxDefault, `e123.1 must precede default, got e=${idxE} default=${idxDefault}`);
    assert.ok(idxZ < idxDefault, `z999.1 must precede default, got z=${idxZ} default=${idxDefault}`);
    assert.ok(idxE < idxZ, "e123.1 must precede z999.1 (lexical among numbered)");
  });

  it("renders empty non-default CLs alongside CLs that have files", () => {
    const out = formatOpenedPretty(
      [
        cl("0001.1", "wip", []),
        cl("default", "", [file("a.txt")]),
      ],
      { color: false, repoRoot: REPO },
    );
    assert.match(out, /0001\.1 \(0 files\)/);
    assert.match(out, /default \(1 file\)/);
  });

  it("drops an empty default CL when a non-default CL has files", () => {
    const out = formatOpenedPretty(
      [
        cl("default", "", []),
        cl("0001.1", "wip", [file("a.txt")]),
      ],
      { color: false, repoRoot: REPO },
    );
    assert.doesNotMatch(out, /default/);
    assert.match(out, /0001\.1 \(1 file\)/);
  });
});

describe("formatOpenedPretty / file lines", () => {
  it("each file line starts with a single tab indent", () => {
    const out = formatOpenedPretty(
      [cl("default", "", [file("src/a.ts"), file("src/b.ts")])],
      { color: false, repoRoot: REPO },
    );
    const lines = out.split("\n").filter((l) => l.includes(".ts"));
    for (const line of lines) {
      assert.equal(line[0], "\t", `expected tab indent, got: ${JSON.stringify(line)}`);
    }
  });

  it("uses backslash path separators regardless of host platform", () => {
    const out = formatOpenedPretty(
      [cl("default", "", [file(path.join("src", "deep", "nested.ts"))])],
      { color: false, repoRoot: REPO },
    );
    assert.match(out, /\tsrc\\deep\\nested\.ts/);
    assert.doesNotMatch(out, /src\/deep\/nested\.ts/);
  });

  it("file at repo root prints with no directory portion", () => {
    const out = formatOpenedPretty(
      [cl("default", "", [file("root.txt")])],
      { color: false, repoRoot: REPO },
    );
    assert.match(out, /\troot\.txt\n/);
  });

  it("sorts files within a CL case-insensitively by repo-relative path", () => {
    const out = formatOpenedPretty(
      [cl("default", "", [file("Zzz.ts"), file("aaa.ts"), file("Mmm.ts")])],
      { color: false, repoRoot: REPO },
    );
    const idxA = out.indexOf("aaa.ts");
    const idxM = out.indexOf("Mmm.ts");
    const idxZ = out.indexOf("Zzz.ts");
    assert.ok(idxA > 0 && idxA < idxM && idxM < idxZ, `expected aaa < Mmm < Zzz, got positions ${idxA}, ${idxM}, ${idxZ}`);
  });

  it("ends each CL block with a trailing blank line", () => {
    const out = formatOpenedPretty(
      [cl("default", "", [file("a.txt")])],
      { color: false, repoRoot: REPO },
    );
    assert.match(out, /\ta\.txt\n\n$/);
  });

  it("between two CLs leaves exactly one blank line of separation (trailing+leading combine)", () => {
    const out = formatOpenedPretty(
      [
        cl("0001.1", "wip", [file("a.txt")]),
        cl("default", "", [file("b.txt")]),
      ],
      { color: false, repoRoot: REPO },
    );
    assert.match(out, /\ta\.txt\n\n\ndefault \(1 file\)\n/);
  });
});

describe("formatOpenedPretty / colors disabled", () => {
  it("emits no ANSI escape sequences when color is false", () => {
    const out = formatOpenedPretty(
      [
        cl("default", "", [
          file("a.txt", "add"),
          file("b.txt", "edit"),
          file("c.txt", "delete"),
          file("d.txt", "branch"),
        ]),
        cl("0001.1", "wip", [file("e.txt", "edit")]),
      ],
      { color: false, repoRoot: REPO },
    );
    assert.ok(!out.includes("\u001b["), `expected no ANSI escapes when color=false, got: ${JSON.stringify(out.slice(0, 80))}`);
  });
});

describe("formatOpenedPretty / colors enabled", () => {
  it("header line wrapped in yellow ANSI when color is true", () => {
    const out = formatOpenedPretty(
      [cl("default", "", [file("a.txt")])],
      { color: true, repoRoot: REPO },
    );
    assert.ok(
      out.includes(`${ANSI.yellow}default (1 file)`),
      `expected yellow-prefixed header, got: ${JSON.stringify(out.slice(0, 80))}`,
    );
  });

  it("separator line wrapped in yellow ANSI when color is true", () => {
    const out = formatOpenedPretty(
      [cl("default", "", [file("a.txt")])],
      { color: true, repoRoot: REPO },
    );
    assert.ok(out.includes(`${ANSI.yellow}${"_".repeat(28)}`),
      "expected yellow underscore separator");
  });

  it("basename of an add file rendered in green; dirpath uncolored", () => {
    const out = formatOpenedPretty(
      [cl("default", "", [file("src/newfile.ts", "add")])],
      { color: true, repoRoot: REPO },
    );
    assert.ok(
      out.includes(`\tsrc\\${ANSI.green}newfile.ts${ANSI.reset}\n`),
      `expected green basename after uncolored dirpath, got: ${JSON.stringify(out)}`,
    );
  });

  it("basename of an edit file rendered in yellow", () => {
    const out = formatOpenedPretty(
      [cl("default", "", [file("src/touched.ts", "edit")])],
      { color: true, repoRoot: REPO },
    );
    assert.ok(out.includes(`\tsrc\\${ANSI.yellow}touched.ts${ANSI.reset}\n`));
  });

  it("basename of a delete file rendered in red", () => {
    const out = formatOpenedPretty(
      [cl("default", "", [file("src/gone.ts", "delete")])],
      { color: true, repoRoot: REPO },
    );
    assert.ok(out.includes(`\tsrc\\${ANSI.red}gone.ts${ANSI.reset}\n`));
  });

  it("basename of a branch file rendered in cyan", () => {
    const out = formatOpenedPretty(
      [cl("default", "", [file("src/branched.ts", "branch")])],
      { color: true, repoRoot: REPO },
    );
    assert.ok(out.includes(`\tsrc\\${ANSI.cyan}branched.ts${ANSI.reset}\n`));
  });

  it("basename of an integrate file rendered without color (no known sdop color)", () => {
    const out = formatOpenedPretty(
      [cl("default", "", [file("src/merged.ts", "integrate")])],
      { color: true, repoRoot: REPO },
    );
    assert.match(out, /\tsrc\\merged\.ts\n/);
    // ANSI on header is still present, but the file basename has no per-action color.
    assert.ok(!out.includes(`integrate-color-marker`));
  });

  it("file at repo root with action color: no directory portion appears before color escape", () => {
    const out = formatOpenedPretty(
      [cl("default", "", [file("rootfile.ts", "add")])],
      { color: true, repoRoot: REPO },
    );
    assert.ok(out.includes(`\t${ANSI.green}rootfile.ts${ANSI.reset}\n`));
  });

  it("every opened color span is followed by a reset escape", () => {
    const out = formatOpenedPretty(
      [
        cl("default", "", [
          file("a.txt", "add"),
          file("b.txt", "edit"),
          file("c.txt", "delete"),
        ]),
      ],
      { color: true, repoRoot: REPO },
    );
    const opens = countOccurrences(out, ANSI.yellow) + countOccurrences(out, ANSI.green) + countOccurrences(out, ANSI.red) + countOccurrences(out, ANSI.cyan);
    const resets = countOccurrences(out, ANSI.reset);
    assert.equal(opens, resets, `unbalanced color spans: opens=${opens}, resets=${resets}`);
  });
});

describe("formatOpenedPretty / mixed scenario", () => {
  it("renders a realistic two-CL workload with three actions and stable ordering", () => {
    const out = formatOpenedPretty(
      [
        cl("default", "", [
          file("README.md", "edit"),
          file("src/a.ts", "edit"),
          file("src/b.ts", "add"),
        ]),
        cl("9999.1", "release prep", [
          file("CHANGELOG.md", "edit"),
          file("legacy.ts", "delete"),
        ]),
      ],
      { color: false, repoRoot: REPO },
    );
    // Numbered CL comes first (lexical sort).
    const idx9999 = out.indexOf("9999.1");
    const idxDefault = out.indexOf("default");
    assert.ok(idx9999 > 0 && idx9999 < idxDefault, "9999.1 must precede default");
    // Headers carry counts.
    assert.match(out, /9999\.1 \(2 files\) - release prep/);
    assert.match(out, /default \(3 files\)/);
    // Files appear tab-indented with backslashes.
    assert.match(out, /\tREADME\.md\n/);
    assert.match(out, /\tsrc\\a\.ts\n/);
    assert.match(out, /\tsrc\\b\.ts\n/);
    assert.match(out, /\tCHANGELOG\.md\n/);
    assert.match(out, /\tlegacy\.ts\n/);
  });
});

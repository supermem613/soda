// E2E scenarios for `sd opened -p` (pretty output).
//
// The pretty mode is inspired by Microsoft's sdop.cmd perl wrapper around
// `sd opened`: groups files per changelist, prints a yellow header with a
// 28-underscore separator, then tab-indented file paths with the basename
// colored per action. These tests exercise the surface end-to-end through
// the built CLI, so they verify wiring (flag parsing, integration with
// auto-discovery, machine formats, the empty case) rather than the inner
// formatter (which has dedicated unit tests).

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("opened -p / empty workspace", () => {
  it("prints the standard 'not opened' notice when nothing is opened", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const out = r.runSd(["opened", "-p"]);
      assert.equal(out.status, 0, out.stderr);
      assert.equal(out.stdout, "", `stdout should be empty when no files opened, got: ${out.stdout}`);
      assert.match(out.stderr, /not opened on this client/i);
    } finally {
      r.destroy();
    }
  });
});

describe("opened -p / flag forms", () => {
  it("accepts -p short form", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.open("edit", ["a.txt"]);
      const out = r.runSd(["opened", "-p"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /default \(1 file\)/);
    } finally {
      r.destroy();
    }
  });

  it("accepts --pretty long form", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.open("edit", ["a.txt"]);
      const out = r.runSd(["opened", "--pretty"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /default \(1 file\)/);
    } finally {
      r.destroy();
    }
  });

  it("non-pretty `sd opened` still emits the depot-line format (-p does not change default)", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.open("edit", ["a.txt"]);
      const out = r.runSd(["opened"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /\/\/depot\/a\.txt#head - edit (default change|change default)/);
      assert.doesNotMatch(out.stdout, /default \(1 file\)/);
    } finally {
      r.destroy();
    }
  });
});

describe("opened -p / changelist headers", () => {
  it("singular file produces '1 file' wording", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.open("edit", ["a.txt"]);
      const out = r.runSd(["opened", "-p"]);
      assert.match(out.stdout, /default \(1 file\)/);
    } finally {
      r.destroy();
    }
  });

  it("plural files produce 'N files' wording", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [["a.txt", "a\n", "c1"], ["b.txt", "b\n", "c2"], ["c.txt", "c\n", "c3"]],
    });
    try {
      r.open("edit", ["a.txt", "b.txt", "c.txt"]);
      const out = r.runSd(["opened", "-p"]);
      assert.match(out.stdout, /default \(3 files\)/);
    } finally {
      r.destroy();
    }
  });

  it("numbered changelist header includes the description", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const cl = r.newCl("bug fix for issue 42");
      r.open("edit", ["a.txt"], { cl });
      const out = r.runSd(["opened", "-p"]);
      assert.match(out.stdout, new RegExp(`${cl.replace(/\./g, "\\.")} \\(1 file\\) - bug fix for issue 42`));
    } finally {
      r.destroy();
    }
  });

  it("each changelist header is followed by the 28-underscore separator", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.open("edit", ["a.txt"]);
      const out = r.runSd(["opened", "-p"]);
      assert.match(out.stdout, /default \(1 file\)\n_{28}\n/);
    } finally {
      r.destroy();
    }
  });
});

describe("opened -p / multiple changelists", () => {
  it("groups files into two CL blocks sorted lexically (numbered before default)", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [["a.txt", "a\n", "c1"], ["b.txt", "b\n", "c2"]],
    });
    try {
      const cl = r.newCl("side work");
      r.open("edit", ["a.txt"], { cl });
      r.open("edit", ["b.txt"]); // default
      const out = r.runSd(["opened", "-p"]);
      assert.equal(out.status, 0, out.stderr);
      const idxNumbered = out.stdout.indexOf(cl);
      const idxDefault = out.stdout.indexOf("default (");
      assert.ok(idxNumbered > 0, `numbered CL header not found in: ${out.stdout}`);
      assert.ok(idxDefault > 0, `default CL header not found in: ${out.stdout}`);
      assert.ok(idxNumbered < idxDefault, "numbered CL must render before default CL (lexical sort)");
    } finally {
      r.destroy();
    }
  });

  it("-c <cl> scopes the pretty output to one CL only", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [["a.txt", "a\n", "c1"], ["b.txt", "b\n", "c2"]],
    });
    try {
      const cl = r.newCl("side");
      r.open("edit", ["a.txt"], { cl });
      r.open("edit", ["b.txt"]); // default
      const out = r.runSd(["opened", "-p", "-c", cl]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, new RegExp(cl.replace(/\./g, "\\.")));
      assert.doesNotMatch(out.stdout, /default \(/);
      assert.doesNotMatch(out.stdout, /b\.txt/);
    } finally {
      r.destroy();
    }
  });

  it("-c default scopes the pretty output to the default CL only", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [["a.txt", "a\n", "c1"], ["b.txt", "b\n", "c2"]],
    });
    try {
      const cl = r.newCl("side");
      r.open("edit", ["a.txt"], { cl });
      r.open("edit", ["b.txt"]); // default
      const out = r.runSd(["opened", "-p", "-c", "default"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /default \(1 file\)/);
      assert.doesNotMatch(out.stdout, new RegExp(cl.replace(/\./g, "\\.")));
    } finally {
      r.destroy();
    }
  });
});

describe("opened -p / file lines", () => {
  it("paths render with backslash separators and a leading tab", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["src/deep/nested.ts", "x\n", "c1"]] });
    try {
      r.open("edit", ["src/deep/nested.ts"]);
      const out = r.runSd(["opened", "-p"]);
      assert.match(out.stdout, /\tsrc\\deep\\nested\.ts\n/);
    } finally {
      r.destroy();
    }
  });

  it("files within a CL appear in sorted order (case-insensitive)", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [
        ["Zzz.ts", "z\n", "c1"],
        ["aaa.ts", "a\n", "c2"],
        ["Mmm.ts", "m\n", "c3"],
      ],
    });
    try {
      r.open("edit", ["Zzz.ts", "aaa.ts", "Mmm.ts"]);
      const out = r.runSd(["opened", "-p"]);
      const idxA = out.stdout.indexOf("aaa.ts");
      const idxM = out.stdout.indexOf("Mmm.ts");
      const idxZ = out.stdout.indexOf("Zzz.ts");
      assert.ok(idxA > 0 && idxA < idxM && idxM < idxZ,
        `expected aaa < Mmm < Zzz, got ${idxA}/${idxM}/${idxZ}`);
    } finally {
      r.destroy();
    }
  });
});

describe("opened -p / no ANSI when piped", () => {
  it("emits no escape sequences when stdout is a pipe (test harness default)", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [["a.txt", "a\n", "c1"], ["b.txt", "b\n", "c2"]],
    });
    try {
      r.open("edit", ["a.txt"]);
      r.open("edit", ["b.txt"]);
      const out = r.runSd(["opened", "-p"]);
      assert.equal(out.status, 0, out.stderr);
      assert.ok(!out.stdout.includes("\u001b["),
        `expected zero ANSI escapes in piped output, got: ${JSON.stringify(out.stdout)}`);
    } finally {
      r.destroy();
    }
  });
});

describe("opened -p / interaction with machine formats", () => {
  it("--json wins over -p: emits JSON, ignores pretty", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.open("edit", ["a.txt"]);
      const out = r.runSd(["opened", "-p", "--json"]);
      assert.equal(out.status, 0, out.stderr);
      const parsed = JSON.parse(out.stdout);
      assert.equal(parsed.ok, true);
      assert.equal(parsed.command, "opened");
      assert.ok(Array.isArray(parsed.data), "JSON output must carry the data array");
      assert.ok(parsed.data.length >= 1, "JSON output must include the opened file");
      assert.doesNotMatch(out.stdout, /_{28}/, "JSON output must not contain pretty separator");
      assert.doesNotMatch(out.stdout, /default \(1 file\)/, "JSON output must not contain pretty header");
    } finally {
      r.destroy();
    }
  });

  it("-Mj wins over -p: emits JSON, ignores pretty", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.open("edit", ["a.txt"]);
      const out = r.runSd(["opened", "-p", "-Mj"]);
      assert.equal(out.status, 0, out.stderr);
      const parsed = JSON.parse(out.stdout);
      assert.equal(parsed.ok, true);
      assert.doesNotMatch(out.stdout, /_{28}/);
    } finally {
      r.destroy();
    }
  });

  it("-ztag wins over -p: emits tagged output, ignores pretty", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.open("edit", ["a.txt"]);
      const out = r.runSd(["opened", "-p", "-ztag"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /^\.\.\. path /m);
      assert.doesNotMatch(out.stdout, /_{28}/);
    } finally {
      r.destroy();
    }
  });
});

describe("opened -p / auto-discovery integration", () => {
  it("auto-discovered file shows up in pretty output the same as explicit", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      // Modify in worktree without sd edit; auto-discovery should pick it up.
      r.writeFile("a.txt", "a-modified\n");
      const out = r.runSd(["opened", "-p"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /default \(1 file\)/);
      assert.match(out.stdout, /\ta\.txt\n/);
    } finally {
      r.destroy();
    }
  });

  it("untracked file is shown as an add in pretty output", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.writeFile("untracked.ts", "fresh\n");
      const out = r.runSd(["opened", "-p"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /default \(1 file\)/);
      assert.match(out.stdout, /\tuntracked\.ts\n/);
    } finally {
      r.destroy();
    }
  });
});

describe("opened -p / action coverage", () => {
  it("mixes add + edit + delete in one CL, all surface in the pretty block", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [
        ["edited.txt", "e\n", "c1"],
        ["doomed.txt", "d\n", "c2"],
      ],
    });
    try {
      r.open("edit", ["edited.txt"]);
      r.open("delete", ["doomed.txt"]);
      r.open("add", ["added.txt"], { content: "new\n" });
      const out = r.runSd(["opened", "-p"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /default \(3 files\)/);
      assert.match(out.stdout, /\tedited\.txt\n/);
      assert.match(out.stdout, /\tdoomed\.txt\n/);
      assert.match(out.stdout, /\tadded\.txt\n/);
    } finally {
      r.destroy();
    }
  });
});

describe("opened -p / preprocessor regression", () => {
  it("`-p` is no longer consumed as the global SD port flag (does not eat the next token)", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [["a.txt", "a\n", "c1"], ["b.txt", "b\n", "c2"]],
    });
    try {
      const cl = r.newCl("side");
      r.open("edit", ["a.txt"], { cl });
      r.open("edit", ["b.txt"]); // default
      // -p followed by -c <cl>: pre-fix this would swallow "-c" as the port value.
      const out = r.runSd(["opened", "-p", "-c", cl]);
      assert.equal(out.status, 0, `expected -p not to consume -c; got status ${out.status}, stderr=${out.stderr}`);
      assert.match(out.stdout, new RegExp(cl.replace(/\./g, "\\.")));
      assert.doesNotMatch(out.stdout, /default \(/, "scoping to one CL should hide the other");
    } finally {
      r.destroy();
    }
  });
});

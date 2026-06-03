// E2E scenarios for v1 commands: change, fstat, files, have, print,
// describe, changes, pending, filelog, shelve, unshelve, sync, help.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("v1 / change", () => {
  it("change -i creates a numbered pending CL from a stdin form", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const form = "Change: new\nDescription:\n\tmy work\n";
      const out = r.runSd(["change", "-i"], { input: form });
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /Change\s+\S+\s+created/);
      assert.match(r.runSd(["pending"]).stdout, /my work/);
    } finally {
      r.destroy();
    }
  });

  it("change -o prints a CL form for the default CL", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["edit", "a.txt"]);
      const out = r.runSd(["change", "-o"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /^Change:/m);
      assert.match(out.stdout, /^Description:/m);
    } finally {
      r.destroy();
    }
  });

  it("change -i reads a CL form from stdin", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const form = "Change: new\nDescription:\n\tFrom stdin\n";
      const out = r.runSd(["change", "-i"], { input: form });
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /Change\s+\S+\s+(created|updated)/);
    } finally {
      r.destroy();
    }
  });
});

describe("v1 / fstat", () => {
  it("returns metadata for an opened file", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["edit", "a.txt"]);
      const out = r.runSd(["fstat", "a.txt"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /\/\/depot\/a\.txt/);
    } finally {
      r.destroy();
    }
  });

  it("--Ro restricts to opened files only", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"], ["b.txt", "b\n", "second"]] });
    try {
      r.runSd(["edit", "a.txt"]);
      const out = r.runSd(["fstat", "--Ro", "a.txt", "b.txt"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /a\.txt/);
      assert.doesNotMatch(out.stdout, /^.*b\.txt.*$/m);
    } finally {
      r.destroy();
    }
  });

  it("emits ztag tagged output under -ztag", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["edit", "a.txt"]);
      const out = r.runSd(["-ztag", "fstat", "a.txt"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /^\.\.\.\s+\w+/m);
    } finally {
      r.destroy();
    }
  });
});

describe("v1 / files", () => {
  it("lists depot files matching a glob", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [
        ["src/foo.ts", "x\n", "first"],
        ["src/bar.ts", "y\n", "second"],
        ["README.md", "z\n", "third"],
      ],
    });
    try {
      const out = r.runSd(["files", "//depot/src/..."]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /foo\.ts/);
      assert.match(out.stdout, /bar\.ts/);
      assert.doesNotMatch(out.stdout, /README\.md/);
    } finally {
      r.destroy();
    }
  });
});

describe("v1 / have", () => {
  it("reports a synced revision for tracked files", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      const out = r.runSd(["have"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /\/\/depot\/a\.txt/);
    } finally {
      r.destroy();
    }
  });
});

describe("v1 / print", () => {
  it("prints file contents at HEAD", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\nthere\n", "first"]] });
    try {
      const out = r.runSd(["print", "a.txt"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /hello/);
      assert.match(out.stdout, /there/);
    } finally {
      r.destroy();
    }
  });
});

describe("v1 / describe", () => {
  it("describes HEAD with description and file list", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "initial commit message"]] });
    try {
      const out = r.runSd(["describe", "HEAD"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /initial commit message/);
      assert.match(out.stdout, /a\.txt/);
    } finally {
      r.destroy();
    }
  });
});

describe("v1 / changes", () => {
  it("lists historical CLs with -m N limit", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
        ["c.txt", "c\n", "c3"],
      ],
    });
    try {
      const out = r.runSd(["changes", "-m", "2"]);
      assert.equal(out.status, 0, out.stderr);
      // Each line is one change.
      const lines = out.stdout.trim().split("\n").filter((l) => l.startsWith("Change "));
      assert.equal(lines.length, 2, `expected 2 changes, got ${lines.length}`);
    } finally {
      r.destroy();
    }
  });
});

describe("v1 / pending", () => {
  it("lists current pending CLs", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["edit", "a.txt"]);
      const out = r.runSd(["pending"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /Change\s+default/);
    } finally {
      r.destroy();
    }
  });
});

describe("v1 / filelog", () => {
  it("returns the per-file revision history", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "v1\n", "first"],
        ["a.txt", "v2\n", "second"],
      ],
    });
    try {
      const out = r.runSd(["filelog", "a.txt"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /first/);
      assert.match(out.stdout, /second/);
    } finally {
      r.destroy();
    }
  });
});

describe("v1 / shelve + unshelve", () => {
  it("round-trips a pending CL through shelve/unshelve", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      const cl = r.newCl("to shelve");

      const ed = r.runSd(["edit", "-c", cl, "a.txt"]);
      assert.equal(ed.status, 0, ed.stderr);
      r.writeFile("a.txt", "shelved version\n");

      const shelve = r.runSd(["shelve", "-c", cl]);
      assert.equal(shelve.status, 0, shelve.stderr);
      // revert local changes
      r.runSd(["revert", "a.txt"]);
      r.writeFile("a.txt", "hello\n");

      const unshelve = r.runSd(["unshelve", "-s", cl]);
      assert.equal(unshelve.status, 0, unshelve.stderr);
      assert.match(r.readFile("a.txt"), /shelved version/);
    } finally {
      r.destroy();
    }
  });
});

describe("v1 / sync", () => {
  it("sync with no args is a no-op when HEAD is current", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["sync"]);
      assert.equal(out.status, 0, out.stderr);
    } finally {
      r.destroy();
    }
  });
});

describe("v1 / help", () => {
  it("sd help lists commands", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["help"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout + out.stderr, /edit|submit|info/);
    } finally {
      r.destroy();
    }
  });

  it("sd help <command> shows per-command help", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["help", "submit"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout + out.stderr, /submit/i);
    } finally {
      r.destroy();
    }
  });
});

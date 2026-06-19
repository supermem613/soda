// E2E scenarios for the Phase 5 git-wrapper daily-loop verbs:
//   sd status  — unified working-tree + changelist view
//   sd branch  — list / create / delete branches
//   sd switch  — switch (and optionally create) branches
//
// These let soda be a full git wrapper for the daily loop so you never drop to
// raw `git` for routine navigation. `log` is already provided as an alias of
// `changes`, so it is not re-tested here.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface JsonEnvelope {
  ok: boolean;
  command: string;
  data: Array<Record<string, string | number | boolean>>;
}

function parseJson(stdout: string): JsonEnvelope {
  return JSON.parse(stdout) as JsonEnvelope;
}

describe("status / unified working-tree + CL view", () => {
  it("reports the branch and a clean working tree", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["status"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /On branch main/);
      assert.match(out.stdout, /clean/i);
    } finally {
      r.destroy();
    }
  });

  it("lists an auto-discovered edit under the default changelist", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.writeFile("a.txt", "a2\n");
      const js = parseJson(r.runSd(["status", "--json"]).stdout);
      assert.equal(js.ok, true);
      assert.equal(js.command, "status");
      const summary = js.data.find((d) => d.kind === "branch");
      assert.ok(summary, "expected a branch summary record");
      assert.equal(summary.branch, "main");
      assert.equal(summary.clean, false);
      const file = js.data.find((d) => d.kind === "file");
      assert.ok(file, "expected a file record");
      assert.equal(file.cl, "default");
      assert.equal(file.action, "edit");
      assert.equal(file.path, "a.txt");
    } finally {
      r.destroy();
    }
  });

  it("groups a file under its named changelist", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      assert.equal(r.runSd(["change", "feat"]).status, 0);
      r.open("edit", ["a.txt"], { cl: "feat", content: "a2\n" });
      const out = r.runSd(["status"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /feat/);
      assert.match(out.stdout, /a\.txt/);
      const js = parseJson(r.runSd(["status", "--json"]).stdout);
      const file = js.data.find((d) => d.kind === "file" && d.path === "a.txt");
      assert.ok(file, "expected a.txt file record");
      assert.equal(file.cl, "feat");
    } finally {
      r.destroy();
    }
  });

  it("reports ahead/behind against a tracked upstream", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      // Make `main` track a local branch sitting at the first commit, then
      // advance `main` by one commit so it is exactly one ahead.
      r.runGit(["branch", "up"]);
      r.runGit(["branch", "--set-upstream-to=up", "main"]);
      r.externalCommit("b.txt", "b\n", "second");
      const js = parseJson(r.runSd(["status", "--json"]).stdout);
      const summary = js.data.find((d) => d.kind === "branch");
      assert.ok(summary, "expected a branch summary record");
      assert.equal(summary.upstream, "up");
      assert.equal(summary.ahead, 1);
      assert.equal(summary.behind, 0);
    } finally {
      r.destroy();
    }
  });
});

describe("branch / list, create, delete", () => {
  it("lists the current branch with a marker", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["branch"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /\*\s*main/);
      const js = parseJson(r.runSd(["branch", "--json"]).stdout);
      const main = js.data.find((d) => d.name === "main");
      assert.ok(main, "expected a record for main");
      assert.equal(main.current, true);
    } finally {
      r.destroy();
    }
  });

  it("creates a new branch", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["branch", "feature"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /feature/);
      assert.match(r.runGit(["branch", "--list", "feature"]).stdout, /feature/);
    } finally {
      r.destroy();
    }
  });

  it("deletes a branch with -d", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      assert.equal(r.runSd(["branch", "feature"]).status, 0);
      const del = r.runSd(["branch", "-d", "feature"]);
      assert.equal(del.status, 0, del.stderr);
      assert.doesNotMatch(r.runGit(["branch", "--list", "feature"]).stdout, /feature/);
    } finally {
      r.destroy();
    }
  });
});

describe("switch / change branches", () => {
  it("creates and switches with -c", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["switch", "-c", "topic"]);
      assert.equal(out.status, 0, out.stderr);
      assert.equal(r.runGit(["rev-parse", "--abbrev-ref", "HEAD"]).stdout.trim(), "topic");
    } finally {
      r.destroy();
    }
  });

  it("switches to an existing branch", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      assert.equal(r.runSd(["branch", "feature"]).status, 0);
      const out = r.runSd(["switch", "feature"]);
      assert.equal(out.status, 0, out.stderr);
      assert.equal(r.runGit(["rev-parse", "--abbrev-ref", "HEAD"]).stdout.trim(), "feature");
    } finally {
      r.destroy();
    }
  });

  it("fails clearly when the target branch does not exist", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["switch", "ghost"]);
      assert.notEqual(out.status, 0, "switching to a missing branch must fail");
    } finally {
      r.destroy();
    }
  });
});

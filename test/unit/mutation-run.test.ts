import assert from "node:assert/strict";
import path from "node:path";
import test from "node:test";
import { pathToFileURL } from "node:url";

const {
  applyExactReplace,
  collectReportTimings,
  countOccurrences,
  parseRunnerReport,
  executeMutant,
  isVscodeGeneratedCore,
  parseArgv,
  scoreNamedRun,
} = await import(pathToFileURL(path.resolve("scripts", "mutation-run.mjs")).href);

test("countOccurrences counts non-overlapping exact finds", () => {
  assert.equal(countOccurrences("aaaa", "aa"), 2);
  assert.equal(countOccurrences("abc", "z"), 0);
});

test("applyExactReplace replaces the only find", () => {
  assert.equal(applyExactReplace("const x = 1024;", "1024", "512", null), "const x = 512;");
});

test("applyExactReplace refuses a missing find", () => {
  assert.throws(
    () => applyExactReplace("const x = 1024;", "2048", "512", null),
    /found 0/,
  );
});

test("applyExactReplace refuses an ambiguous find without occurrence", () => {
  assert.throws(
    () => applyExactReplace("a + a", "a", "b", null),
    /found 2/,
  );
});

test("applyExactReplace replaces a numbered occurrence", () => {
  assert.equal(applyExactReplace("a + a", "a", "b", 2), "a + b");
});

test("parseArgv reads an inline mutant", () => {
  const parsed = parseArgv([
    "--id",
    "threshold-512",
    "--source",
    "src/commands/openedCollapse.ts",
    "--find",
    "1024",
    "--replace",
    "512",
    "--test",
    "test/unit/opened-collapse.test.ts",
    "--name",
    "lists every file in a child directory until the collapse threshold",
  ]);
  assert.equal(parsed.mode, "inline");
  assert.equal(parsed.mutants.length, 1);
  assert.equal(parsed.mutants[0]?.id, "threshold-512");
  assert.equal(parsed.mutants[0]?.tests[0], "test/unit/opened-collapse.test.ts");
});

test("executeMutant reports survived and restores the original file", async () => {
  const files = new Map([["src/a.ts", "const x = 1;\n"]]);
  const result = await executeMutant(
    {
      id: "x-2",
      sourceFile: "src/a.ts",
      find: "1",
      replace: "2",
      tests: ["test/unit/a.test.ts"],
    },
    async (file: string) => {
      const contents = files.get(file);
      if (contents === undefined) {
        throw new Error(`missing ${file}`);
      }
      return contents;
    },
    async (file: string, contents: string) => {
      files.set(file, contents);
    },
    async () => {},
    async () => ({ exitCode: 0, durationMs: 4 }),
  );
  assert.equal(result.status, "survived");
  assert.equal(files.get("src/a.ts"), "const x = 1;\n");
});

test("executeMutant reports killed and restores the original file", async () => {
  const files = new Map([["src/a.ts", "const x = 1;\n"]]);
  const result = await executeMutant(
    {
      id: "x-2",
      sourceFile: "src/a.ts",
      find: "1",
      replace: "2",
      tests: ["test/unit/a.test.ts"],
    },
    async (file: string) => {
      const contents = files.get(file);
      if (contents === undefined) {
        throw new Error(`missing ${file}`);
      }
      return contents;
    },
    async (file: string, contents: string) => {
      files.set(file, contents);
    },
    async () => {},
    async () => ({ exitCode: 1, durationMs: 5 }),
  );
  assert.equal(result.status, "killed");
  assert.equal(files.get("src/a.ts"), "const x = 1;\n");
});

test("scoreNamedRun keeps a named pass when a sibling fails", () => {
  const scored = scoreNamedRun("target", 1, [
    { name: "target", status: "pass" },
    { name: "sibling", status: "fail" },
  ]);
  assert.equal(scored.status, "survived");
});

test("scoreNamedRun kills when the named test fails", () => {
  const scored = scoreNamedRun("target", 1, [
    { name: "target", status: "fail" },
    { name: "sibling", status: "pass" },
  ]);
  assert.equal(scored.status, "killed");
});

test("scoreNamedRun errors when the named test is missing from the report", () => {
  const scored = scoreNamedRun("target", 0, [{ name: "sibling", status: "pass" }]);
  assert.equal(scored.status, "run-error");
});

test("parseRunnerReport reads a files array from report JSON", () => {
  const report = parseRunnerReport("{\"files\":[{\"testTimings\":[{\"name\":\"alpha\",\"status\":\"pass\"}]}]}");
  assert.equal(report.files.length, 1);
});

test("collectReportTimings reads names from the runner report files", () => {
  const timings = collectReportTimings({
    files: [
      {
        testTimings: [
          { name: "alpha", status: "pass" },
          { name: "beta", status: "fail" },
        ],
      },
    ],
  });
  assert.deepEqual(timings, [
    { name: "alpha", status: "pass" },
    { name: "beta", status: "fail" },
  ]);
});

test("executeMutant blocks vscode generated sodaCore and leaves the file", async () => {
  const files = new Map([["extensions/vscode/src/generated/sodaCore.ts", "export const x = 1;\n"]]);
  const result = await executeMutant(
    {
      id: "vscode-core",
      sourceFile: "extensions/vscode/src/generated/sodaCore.ts",
      find: "1",
      replace: "2",
      tests: ["test/unit/a.test.ts"],
    },
    async (file: string) => {
      const contents = files.get(file);
      if (contents === undefined) {
        throw new Error(`missing ${file}`);
      }
      return contents;
    },
    async (file: string, contents: string) => {
      files.set(file, contents);
    },
    async () => {},
    async () => ({ exitCode: 0, durationMs: 1 }),
  );
  assert.equal(isVscodeGeneratedCore("extensions/vscode/src/generated/sodaCore.ts"), true);
  assert.equal(result.status, "apply-error");
  assert.equal(files.get("extensions/vscode/src/generated/sodaCore.ts"), "export const x = 1;\n");
});

test("executeMutant scores a named pass when the file exit is nonzero", async () => {
  const files = new Map([["src/a.ts", "const x = 1;\n"]]);
  const result = await executeMutant(
    {
      id: "x-2",
      sourceFile: "src/a.ts",
      find: "1",
      replace: "2",
      tests: ["test/unit/a.test.ts"],
      name: "target",
    },
    async (file: string) => {
      const contents = files.get(file);
      if (contents === undefined) {
        throw new Error(`missing ${file}`);
      }
      return contents;
    },
    async (file: string, contents: string) => {
      files.set(file, contents);
    },
    async () => {},
    async () => ({
      exitCode: 1,
      durationMs: 5,
      testTimings: [
        { name: "target", status: "pass" },
        { name: "sibling", status: "fail" },
      ],
    }),
  );
  assert.equal(result.status, "survived");
  assert.equal(files.get("src/a.ts"), "const x = 1;\n");
});

test("executeMutant restores after a rebuild error", async () => {
  const files = new Map([["src/a.ts", "const x = 1;\n"]]);
  const result = await executeMutant(
    {
      id: "x-2",
      sourceFile: "src/a.ts",
      find: "1",
      replace: "2",
      tests: ["test/unit/a.test.ts"],
    },
    async (file: string) => {
      const contents = files.get(file);
      if (contents === undefined) {
        throw new Error(`missing ${file}`);
      }
      return contents;
    },
    async (file: string, contents: string) => {
      files.set(file, contents);
    },
    async () => {
      throw new Error("rebuild failed");
    },
    async () => ({ exitCode: 0, durationMs: 0 }),
  );
  assert.equal(result.status, "rebuild-error");
  assert.equal(files.get("src/a.ts"), "const x = 1;\n");
});

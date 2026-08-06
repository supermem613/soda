import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { renderClDiffTargets, type ClDiffTarget } from "../../src/output/clDiff.js";
import { createPerfSink } from "../../src/platform/perf.js";

describe("renderClDiffTargets", () => {
  it("renders stream preview text edits through the in-process text diff path", () => {
    const perf = createPerfSink({ enabled: true });
    assert.ok(perf, "perf sink is enabled");
    const target: ClDiffTarget = {
      depotPath: "src/app.ts",
      workspacePath: "src/app.ts",
      action: "edit",
      type: "text",
      baseBlob: Buffer.from("const alpha = 1;\nconst beta = 2;\n"),
      targetBlob: Buffer.from("const alpha = 1;\nconst beta = 20;\n"),
      readOnly: true,
      change: "feature",
    };

    const [rendered] = renderClDiffTargets(
      [target],
      process.cwd(),
      { fullText: true, inProcessFullContext: true, perf },
    );

    assert.match(rendered.diff, /@@ -1,2 \+1,2 @@/);
    assert.match(rendered.diff, /^ const alpha = 1;$/m);
    assert.match(rendered.diff, /^-const beta = 2;$/m);
    assert.match(rendered.diff, /^\+const beta = 20;$/m);
    assert.equal(rendered.oldContent, "const alpha = 1;\nconst beta = 2;\n");
    assert.equal(rendered.newContent, "const alpha = 1;\nconst beta = 20;\n");
    const phases = perf.toJSON().phases.map((phase) => phase.name);
    assert.ok(phases.includes("vdiff:render-targets:text-diff"), "text edits use the in-process text diff path");
  });

  it("renders stream preview text adds and deletes through the in-process text diff path", () => {
    const perf = createPerfSink({ enabled: true });
    assert.ok(perf, "perf sink is enabled");
    const targets: ClDiffTarget[] = [
      {
        depotPath: "src/new.ts",
        workspacePath: "src/new.ts",
        action: "add",
        type: "text",
        targetBlob: Buffer.from("export const added = true;\n"),
        readOnly: true,
        change: "feature",
      },
      {
        depotPath: "src/old.ts",
        workspacePath: "src/old.ts",
        action: "delete",
        type: "text",
        baseBlob: Buffer.from("export const removed = true;\n"),
        readOnly: true,
        change: "feature",
      },
    ];

    const [added, deleted] = renderClDiffTargets(
      targets,
      process.cwd(),
      { fullText: true, inProcessFullContext: true, perf },
    );

    assert.match(added.diff, /@@ -1,0 \+1,1 @@/);
    assert.match(added.diff, /^\+export const added = true;$/m);
    assert.match(deleted.diff, /@@ -1,1 \+1,0 @@/);
    assert.match(deleted.diff, /^-export const removed = true;$/m);
    const textDiffSpans = perf.toJSON().phases.filter((phase) => phase.name === "vdiff:render-targets:text-diff");
    assert.equal(textDiffSpans.length, 2, "text adds and deletes use the in-process text diff path");
  });
});

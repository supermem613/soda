import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { createProgressRenderer } from "../../src/cli/progress.js";

const ESC = String.fromCharCode(27);

describe("progress renderer", () => {
  it("emits plain newline-delimited transitions in non-TTY mode and skips duplicates", () => {
    const chunks: string[] = [];
    const err = {
      write: (chunk: string): boolean => {
        chunks.push(chunk);
        return true;
      },
    };

    const renderer = createProgressRenderer({ err, isTTY: false, columns: 80, now: () => 0 });

    renderer.emit({ command: "sync", phase: "fetch", message: "retrieving changes" });
    renderer.emit({ command: "sync", phase: "fetch", message: "retrieving changes" });
    renderer.emit({ command: "sync", phase: "merge", message: "merging branches", fraction: 0.25 });
    renderer.emit({ command: "sync", phase: "merge", message: "merging branches", fraction: 0.25 });

    const output = chunks.join("");
    assert.equal(output.includes("\r"), false);
    assert.equal(output.includes("\u001b"), false);
    assert.equal(output.split("\n").filter(Boolean).length, 2);
    assert.match(output, /sd sync/);
    assert.match(output, /retrieving changes/);
    assert.match(output, /25%/);
  });

  it("emits non-TTY progress to the error sink with plain phase text", () => {
    const chunks: string[] = [];
    const err = {
      write: (chunk: string): boolean => {
        chunks.push(chunk);
        return true;
      },
    };

    const renderer = createProgressRenderer({ err, isTTY: false, columns: 80, now: () => 0 });

    renderer.emit({ command: "pull", phase: "fetch", message: "fetching remote" });

    const output = chunks.join("");
    assert.equal(output.includes("\r"), false);
    assert.equal(output.includes("\u001b"), false);
    assert.match(output, /sd pull/);
    assert.match(output, /fetching remote/);
  });

  it("uses carriage returns and clear-line sequences when rendering in TTY mode and shows fraction/current/total/attempt", () => {
    const chunks: string[] = [];
    const err = {
      write: (chunk: string): boolean => {
        chunks.push(chunk);
        return true;
      },
    };

    const renderer = createProgressRenderer({ err, isTTY: true, columns: 80, now: () => 0 });

    renderer.emit({ command: "sync", phase: "push", message: "uploading", fraction: 0.5, current: 3, total: 6, attempt: 2 });

    const output = chunks.join("");
    assert.ok(output.includes("\r"));
    assert.ok(output.includes(`${ESC}[2K`));
    assert.match(output, /sd sync/);
    assert.match(output, /uploading/);
    assert.match(output, /50%/);
    assert.match(output, /3\/6/);
    assert.match(output, /attempt 2/);
  });

  it("redraws active TTY progress so the spinner advances while work is blocked", () => {
    const chunks: string[] = [];
    let currentTime = 0;
    let intervalCallback: (() => void) | undefined;
    let intervalDelay = 0;
    let cleared = false;
    let unrefCalled = false;
    const err = {
      write: (chunk: string): boolean => {
        chunks.push(chunk);
        return true;
      },
    };

    const renderer = createProgressRenderer({
      err,
      isTTY: true,
      columns: 80,
      spinnerFrames: ["a", "b"],
      spinnerIntervalMs: 50,
      now: () => currentTime,
      setInterval: (callback, ms) => {
        intervalCallback = callback;
        intervalDelay = ms;
        return {
          unref: () => {
            unrefCalled = true;
          },
        };
      },
      clearInterval: () => {
        cleared = true;
      },
    });

    renderer.emit({ command: "push", phase: "push", message: "publishing to origin/main", attempt: 1 });

    assert.equal(intervalDelay, 50);
    assert.equal(unrefCalled, true);
    assert.ok(chunks.includes("a sd push publishing to origin/main (attempt 1)"));

    currentTime = 50;
    assert.ok(intervalCallback);
    intervalCallback();

    assert.ok(chunks.includes("b sd push publishing to origin/main (attempt 1)"));

    renderer.done();
    const chunkCountAfterDone = chunks.length;
    intervalCallback();

    assert.equal(cleared, true);
    assert.equal(chunks.length, chunkCountAfterDone);
  });
});

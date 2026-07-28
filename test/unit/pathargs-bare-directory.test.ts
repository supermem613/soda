import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import fs from "node:fs";
import { expandPathArgs, type OpenedRef } from "../../src/commands/pathargs.js";

function openedUnder(workspace: string): OpenedRef[] {
  return [{ rel: "dir/a.txt", abs: path.join(workspace, "dir", "a.txt") }];
}

function assertDirectoryError(fn: () => unknown, selector: string): void {
  assert.throws(fn, (error: unknown) => {
    const candidate = error as { message?: string; hint?: string };
    assert.match(candidate.message ?? "", /is a directory, not an opened-file selector/);
    assert.match(candidate.hint ?? "", new RegExp(`${selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}/\\.\\.\\.`));
    return true;
  });
}

describe("path args bare directory rejection", () => {
  it("rejects a bare directory that only exists in the opened set", () => {
    const workspace = path.join(os.tmpdir(), `soda-pathargs-${process.pid}-opened`);

    assertDirectoryError(() => expandPathArgs(["dir"], openedUnder(workspace), workspace), "dir");
  });

  it("rejects a real directory that has no opened files beneath it", () => {
    const workspace = fs.mkdtempSync(path.join(os.tmpdir(), "soda-pathargs-"));
    try {
      fs.mkdirSync(path.join(workspace, "emptydir"));

      assertDirectoryError(() => expandPathArgs(["emptydir"], [], workspace), "emptydir");
    } finally {
      fs.rmSync(workspace, { recursive: true, force: true });
    }
  });

  it("passes a non-directory literal through verbatim so the caller still reports it as not opened", () => {
    const workspace = path.join(os.tmpdir(), `soda-pathargs-${process.pid}-literal`);

    assert.deepEqual(expandPathArgs(["srcc"], openedUnder(workspace), workspace), {
      expanded: ["srcc"],
      unmatched: [],
    });
  });

  it("still expands an ellipsis selector against the opened set", () => {
    const workspace = path.join(os.tmpdir(), `soda-pathargs-${process.pid}-ellipsis`);
    const opened = openedUnder(workspace);

    assert.deepEqual(expandPathArgs(["dir/..."], opened, workspace).expanded, [path.join(workspace, "dir", "a.txt")]);
  });
});

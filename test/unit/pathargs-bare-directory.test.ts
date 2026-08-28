import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import nodeFs from "node:fs";
import { expandPathArgs, type OpenedRef } from "../../src/commands/pathargs.js";
import { fs as hostFs, setHostFs } from "../../src/platform/hostFs.js";

function openedUnder(workspace: string): OpenedRef[] {
  return [{ rel: "dir/a.txt", abs: path.join(workspace, "dir", "a.txt") }];
}

function createWorkspace(): string {
  const workspace = nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-pathargs-"));
  nodeFs.mkdirSync(path.join(workspace, "dir"));
  nodeFs.writeFileSync(path.join(workspace, "dir", "a.txt"), "A\n");
  return workspace;
}

function assertDirectoryError(fn: () => void, hint: string): void {
  assert.throws(fn, <TUnparsed>(error: TUnparsed) => {
    const candidate = /* SAFETY: asserted as { message?: string; hint?: string }. */ error as { message?: string; hint?: string };
    assert.match(candidate.message ?? "", /is a directory, not a file selector/);
    assert.equal(candidate.hint, hint);
    return true;
  });
}

describe("path args bare directory rejection", () => {
  it("rejects a bare directory that only exists in the opened set", () => {
    const workspace = path.join(os.tmpdir(), `soda-pathargs-${process.pid}-opened`);

    assertDirectoryError(
      () => expandPathArgs(["dir"], openedUnder(workspace), workspace),
      "Use dir/... to select files under it, or name a file.",
    );
  });

  it("rejects a real directory that has no opened files beneath it", () => {
    const workspace = createWorkspace();
    try {
      nodeFs.mkdirSync(path.join(workspace, "emptydir"));

      assertDirectoryError(
        () => expandPathArgs(["emptydir"], [], workspace),
        "Use emptydir/... to select files under it, or name a file.",
      );
    } finally {
      nodeFs.rmSync(workspace, { recursive: true, force: true });
    }
  });

  it("passes a non-directory literal through verbatim so the caller still reports it as not opened", () => {
    const workspace = createWorkspace();
    try {
      nodeFs.mkdirSync(path.join(workspace, "real-directory"));

      assert.deepEqual(expandPathArgs(["srcc"], openedUnder(workspace), workspace), {
        expanded: ["srcc"],
        unmatched: [],
      });
    } finally {
      nodeFs.rmSync(workspace, { recursive: true, force: true });
    }
  });

  it("passes an exact opened file literal through verbatim", () => {
    const workspace = createWorkspace();
    try {
      assert.deepEqual(expandPathArgs(["dir/a.txt"], openedUnder(workspace), workspace), {
        expanded: ["dir/a.txt"],
        unmatched: [],
      });
    } finally {
      nodeFs.rmSync(workspace, { recursive: true, force: true });
    }
  });

  it("still expands an ellipsis selector against the opened set", () => {
    const workspace = createWorkspace();
    try {
      const opened = openedUnder(workspace);

      assert.deepEqual(expandPathArgs(["dir/..."], opened, workspace).expanded, [path.join(workspace, "dir", "a.txt")]);
    } finally {
      nodeFs.rmSync(workspace, { recursive: true, force: true });
    }
  });

  it("passes a depot-form opened file literal through verbatim", () => {
    const workspace = createWorkspace();
    try {
      assert.deepEqual(expandPathArgs(["//depot/dir/a.txt"], openedUnder(workspace), workspace), {
        expanded: ["//depot/dir/a.txt"],
        unmatched: [],
      });
    } finally {
      nodeFs.rmSync(workspace, { recursive: true, force: true });
    }
  });

  it("rejects a depot-form bare directory without probing it as a filesystem path", () => {
    const workspace = createWorkspace();
    try {
      assertDirectoryError(
        () => expandPathArgs(["//depot/dir"], openedUnder(workspace), workspace),
        "Use dir/... to select files under it, or name a file.",
      );
    } finally {
      nodeFs.rmSync(workspace, { recursive: true, force: true });
    }
  });

  it("normalizes a trailing separator in the directory hint", () => {
    const workspace = createWorkspace();
    try {
      assertDirectoryError(
        () => expandPathArgs(["dir/"], openedUnder(workspace), workspace),
        "Use dir/... to select files under it, or name a file.",
      );
      assert.deepEqual(expandPathArgs(["dir/..."], openedUnder(workspace), workspace).expanded, [path.join(workspace, "dir", "a.txt")]);
    } finally {
      nodeFs.rmSync(workspace, { recursive: true, force: true });
    }
  });

  it("normalizes a trailing Windows separator in the directory hint on Windows", () => {
    if (process.platform !== "win32") {
      assert.equal(path.sep, "/");
      return;
    }
    const workspace = createWorkspace();
    try {
      assertDirectoryError(
        () => expandPathArgs(["dir\\"], openedUnder(workspace), workspace),
        "Use dir/... to select files under it, or name a file.",
      );
      assert.deepEqual(expandPathArgs(["dir/..."], openedUnder(workspace), workspace).expanded, [path.join(workspace, "dir", "a.txt")]);
    } finally {
      nodeFs.rmSync(workspace, { recursive: true, force: true });
    }
  });

  it("passes the literal through when the directory probe cannot classify it", () => {
    const workspace = createWorkspace();
    const throwingFs = new Proxy(hostFs, {
      get(target, prop, _receiver) {
        if (prop === "statSync") {
          return () => {
            const error = /* SAFETY: asserted as NodeJS.ErrnoException. */ new Error("blocked probe") as NodeJS.ErrnoException;
            error.code = "EACCES";
            throw error;
          };
        }
        return target[/* SAFETY: asserted as keyof typeof target. */ prop as keyof typeof target];
      },
    });
    try {
      setHostFs(throwingFs);
      assert.deepEqual(expandPathArgs(["blocked"], openedUnder(workspace), workspace), {
        expanded: ["blocked"],
        unmatched: [],
      });
    } finally {
      setHostFs(null);
      nodeFs.rmSync(workspace, { recursive: true, force: true });
    }
  });
});

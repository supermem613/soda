import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { DEFAULT_STREAM } from "../../src/domain/types.js";
import { resolveStreamIdentity } from "../../src/workspace/streamIdentity.js";

function makeRepoFixture(): string {
  const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-stream-identity-")));
  fs.mkdirSync(path.join(tmp, ".git", "refs", "heads"), { recursive: true });
  fs.mkdirSync(path.join(tmp, ".sd"), { recursive: true });
  return tmp;
}

function writeHead(repoRoot: string, head: string): void {
  fs.writeFileSync(path.join(repoRoot, ".git", "HEAD"), head, "utf8");
}

function writeBranchRef(repoRoot: string, ref: string, sha: string): void {
  const file = path.join(repoRoot, ".git", ...ref.split("/"));
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, `${sha}\n`, "utf8");
}

function writeStreamsState<TUnparsed>(repoRoot: string, state: TUnparsed): void {
  fs.writeFileSync(path.join(repoRoot, ".sd", "streams.json"), `${JSON.stringify(state, null, 2)}\n`, "utf8");
}

function cleanup(repoRoot: string): void {
  fs.rmSync(repoRoot, { recursive: true, force: true });
}

describe("stream identity", () => {
  it("resolves the default stream when HEAD is attached to the default branch", () => {
    const repoRoot = makeRepoFixture();
    try {
      writeHead(repoRoot, "ref: refs/heads/main\n");
      writeBranchRef(repoRoot, "refs/heads/main", "1111111111111111111111111111111111111111");
      writeStreamsState(repoRoot, {
        schemaVersion: 4,
        streams: {
          [DEFAULT_STREAM]: { name: DEFAULT_STREAM, createdAt: "2024-01-01T00:00:00.000Z" },
        },
        current: { main: DEFAULT_STREAM },
        defaultBranch: "main",
      });

      const resolved = resolveStreamIdentity(repoRoot, path.join(repoRoot, ".sd"), "main");
      assert.equal(resolved.currentStreamName, DEFAULT_STREAM);
      assert.equal(resolved.canonicalLabel, DEFAULT_STREAM);
      assert.equal(resolved.storageKey, DEFAULT_STREAM);
      assert.equal(resolved.binding.kind, "default");
      assert.equal(resolved.binding.branchRef, "main");
      assert.equal(resolved.attachedBranchRef, "refs/heads/main");
      assert.deepEqual(resolved.diagnostics, []);
    } finally {
      cleanup(repoRoot);
    }
  });

  it("diagnoses a named stream whose HEAD is attached to a worktree branch", () => {
    const repoRoot = makeRepoFixture();
    try {
      writeHead(repoRoot, "ref: refs/heads/feature\n");
      writeBranchRef(repoRoot, "refs/heads/feature", "2222222222222222222222222222222222222222");
      writeStreamsState(repoRoot, {
        schemaVersion: 4,
        streams: {
          [DEFAULT_STREAM]: { name: DEFAULT_STREAM, createdAt: "2024-01-01T00:00:00.000Z" },
          feature: { name: "feature", createdAt: "2024-01-01T00:00:00.000Z" },
        },
        current: { feature: "feature" },
      });

      const resolved = resolveStreamIdentity(repoRoot, path.join(repoRoot, ".sd"), "feature");
      assert.equal(resolved.currentStreamName, "feature");
      assert.equal(resolved.canonicalLabel, "feature");
      assert.equal(resolved.storageKey, "feature");
      assert.equal(resolved.binding.kind, "named-stream");
      assert.equal(resolved.binding.branchRef, null);
      assert.equal(resolved.attachedBranchRef, "refs/heads/feature");
      assert.ok(resolved.diagnostics.some((d) => d.kind === "named-stream-attached-head"));
    } finally {
      cleanup(repoRoot);
    }
  });

  it("diagnoses a missing current pointer and falls back to the default stream", () => {
    const repoRoot = makeRepoFixture();
    try {
      writeHead(repoRoot, "ref: refs/heads/main\n");
      writeBranchRef(repoRoot, "refs/heads/main", "3333333333333333333333333333333333333333");
      writeStreamsState(repoRoot, {
        schemaVersion: 4,
        streams: {
          [DEFAULT_STREAM]: { name: DEFAULT_STREAM, createdAt: "2024-01-01T00:00:00.000Z" },
        },
        current: {},
        defaultBranch: "main",
      });

      const resolved = resolveStreamIdentity(repoRoot, path.join(repoRoot, ".sd"), "missing");
      assert.equal(resolved.currentStreamName, DEFAULT_STREAM);
      assert.ok(resolved.diagnostics.some((d) => d.kind === "missing-current-pointer"));
    } finally {
      cleanup(repoRoot);
    }
  });

  it("diagnoses a missing default stream entry and missing default binding", () => {
    const repoRoot = makeRepoFixture();
    try {
      writeHead(repoRoot, "ref: refs/heads/main\n");
      writeBranchRef(repoRoot, "refs/heads/main", "4444444444444444444444444444444444444444");
      writeStreamsState(repoRoot, {
        schemaVersion: 4,
        streams: {},
        current: { main: DEFAULT_STREAM },
      });

      const resolved = resolveStreamIdentity(repoRoot, path.join(repoRoot, ".sd"), "main");
      assert.equal(resolved.currentStreamName, DEFAULT_STREAM);
      assert.ok(resolved.diagnostics.some((d) => d.kind === "missing-stream-entry"));
      assert.ok(resolved.diagnostics.some((d) => d.kind === "missing-default-binding"));
    } finally {
      cleanup(repoRoot);
    }
  });

  it("diagnoses a detached default stream", () => {
    const repoRoot = makeRepoFixture();
    try {
      writeHead(repoRoot, "0123456789012345678901234567890123456789\n");
      writeStreamsState(repoRoot, {
        schemaVersion: 4,
        streams: {
          [DEFAULT_STREAM]: { name: DEFAULT_STREAM, createdAt: "2024-01-01T00:00:00.000Z" },
        },
        current: { main: DEFAULT_STREAM },
        defaultBranch: "main",
      });

      const resolved = resolveStreamIdentity(repoRoot, path.join(repoRoot, ".sd"), "main");
      assert.equal(resolved.attachedBranchRef, null);
      assert.ok(resolved.diagnostics.some((d) => d.kind === "detached-head"));
    } finally {
      cleanup(repoRoot);
    }
  });

  it("diagnoses branch binding mismatch against the attached HEAD", () => {
    const repoRoot = makeRepoFixture();
    try {
      writeHead(repoRoot, "ref: refs/heads/feature\n");
      writeBranchRef(repoRoot, "refs/heads/feature", "5555555555555555555555555555555555555555");
      writeStreamsState(repoRoot, {
        schemaVersion: 4,
        streams: {
          [DEFAULT_STREAM]: { name: DEFAULT_STREAM, createdAt: "2024-01-01T00:00:00.000Z" },
        },
        current: { main: DEFAULT_STREAM },
        defaultBranch: "main",
      });

      const resolved = resolveStreamIdentity(repoRoot, path.join(repoRoot, ".sd"), "main");
      assert.equal(resolved.attachedBranchRef, "refs/heads/feature");
      assert.ok(resolved.diagnostics.some((d) => d.kind === "branch-upstream-mismatch"));
    } finally {
      cleanup(repoRoot);
    }
  });
});

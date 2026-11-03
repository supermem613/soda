import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import nodeFs from "node:fs";
import path from "node:path";

import { forEachWorktreeForm } from "../../../src/git/materialize.js";
import { RealSdRepo } from "../../support/realSdRepo.js";

function rot13(value: string): string {
  return value.replace(/[A-Za-z]/g, (character) => {
    const base = character <= "Z" ? 65 : 97;
    return String.fromCharCode(base + ((character.charCodeAt(0) - base + 13) % 26));
  });
}

function worktreePath(repo: RealSdRepo, repoPath: string): string {
  return path.join(repo.cwd, ...repoPath.split("/"));
}

describe("forEachWorktreeForm native Git parity", () => {
  it("uses each path's EOL attributes and preserves binary bytes exactly", async () => {
    const repo = new RealSdRepo({ seed: "plain" });
    try {
      nodeFs.appendFileSync(path.join(repo.cwd, ".git", "config"), "\n[core]\n\tautocrlf = true\n");
      nodeFs.writeFileSync(
        path.join(repo.cwd, ".gitattributes"),
        "lf/*.txt text eol=lf\ncrlf/*.txt text eol=crlf\nbinary.dat -text\n",
      );

      const storedText = Buffer.from("first line\nsecond line\n", "utf8");
      const binary = Buffer.from([0x00, 0x41, 0x0a, 0x42, 0x0d, 0x0a, 0xff, 0x80]);
      const entries = [
        { path: "lf/naïve file.txt", bytes: storedText },
        { path: "crlf/naïve file.txt", bytes: storedText },
        { path: "binary.dat", bytes: binary },
      ] as const;
      const received: Array<{ path: string; bytes: Buffer | null }> = [];

      await forEachWorktreeForm(repo.cwd, entries, (entry, bytes) => {
        received.push({ path: entry.path, bytes });
      });

      assert.deepEqual(received, [
        { path: "lf/naïve file.txt", bytes: Buffer.from("first line\nsecond line\n", "utf8") },
        { path: "crlf/naïve file.txt", bytes: Buffer.from("first line\r\nsecond line\r\n", "utf8") },
        { path: "binary.dat", bytes: Buffer.from([0x00, 0x41, 0x0a, 0x42, 0x0d, 0x0a, 0xff, 0x80]) },
      ]);
    } finally {
      repo.destroy();
    }
  });

  it("smudges stored byte sources once without cleaning them again", async () => {
    const repo = new RealSdRepo({ seed: "plain" });
    try {
      const rot13Command = "tr 'A-Za-z' 'N-ZA-Mn-za-m'";
      nodeFs.appendFileSync(
        path.join(repo.cwd, ".git", "config"),
        `\n[core]\n\tautocrlf = false\n[filter "rot13"]\n\tclean = ${rot13Command}\n\tsmudge = ${rot13Command}\n\trequired = true\n`,
      );
      nodeFs.writeFileSync(path.join(repo.cwd, ".gitattributes"), "data.txt filter=rot13\n");

      const stored = Buffer.from("Hello, Soda materialization!\n", "utf8");
      let received: Buffer | null = null;
      await forEachWorktreeForm(repo.cwd, [{ path: "data.txt", bytes: stored }], (_entry, bytes) => {
        received = bytes;
      });

      assert.deepEqual(received, Buffer.from(rot13(stored.toString("utf8")), "utf8"));
    } finally {
      repo.destroy();
    }
  });

  it("delivers ordered writes and deletions, including a leading-whitespace fallback", async () => {
    const repo = new RealSdRepo({ seed: "plain" });
    try {
      nodeFs.appendFileSync(path.join(repo.cwd, ".git", "config"), "\n[core]\n\tautocrlf = false\n");
      for (const deletedPath of ["removed-before.txt", "removed-middle.txt", "removed-trailing.txt"]) {
        nodeFs.writeFileSync(worktreePath(repo, deletedPath), "stale");
      }

      const leadBytes = Buffer.from("leading path\n", "utf8");
      const unicodeBytes = Buffer.from("unicode path\n", "utf8");
      const lastBytes = Buffer.from("last path\n", "utf8");
      const entries = [
        { path: "removed-before.txt", bytes: null },
        { path: " leading fallback.txt", bytes: leadBytes },
        { path: "space café.txt", bytes: unicodeBytes },
        { path: "removed-middle.txt", bytes: null },
        { path: "last.txt", bytes: lastBytes },
        { path: "removed-trailing.txt", bytes: null },
      ] as const;
      const callbacks: Array<{ path: string; bytes: Buffer | null }> = [];

      await forEachWorktreeForm(repo.cwd, entries, (entry, bytes) => {
        const filePath = worktreePath(repo, entry.path);
        if (bytes === null) {
          nodeFs.rmSync(filePath, { force: true });
        } else {
          nodeFs.writeFileSync(filePath, bytes);
        }
        callbacks.push({ path: entry.path, bytes });
      });

      assert.deepEqual(callbacks, [
        { path: "removed-before.txt", bytes: null },
        { path: " leading fallback.txt", bytes: Buffer.from("leading path\n", "utf8") },
        { path: "space café.txt", bytes: Buffer.from("unicode path\n", "utf8") },
        { path: "removed-middle.txt", bytes: null },
        { path: "last.txt", bytes: Buffer.from("last path\n", "utf8") },
        { path: "removed-trailing.txt", bytes: null },
      ]);
      assert.deepEqual(repo.readBytes(" leading fallback.txt"), leadBytes);
      assert.deepEqual(repo.readBytes("space café.txt"), unicodeBytes);
      assert.deepEqual(repo.readBytes("last.txt"), lastBytes);
    } finally {
      repo.destroy();
    }
  });

  it("uses the per-file fallback for newline paths", async () => {
    const repo = new RealSdRepo({ seed: "plain" });
    try {
      nodeFs.appendFileSync(path.join(repo.cwd, ".git", "config"), "\n[core]\n\tautocrlf = false\n");
      const repoPath = "line\nbreak.txt";
      const expected = Buffer.from("newline path\n", "utf8");
      let received: Buffer | null = null;

      await forEachWorktreeForm(repo.cwd, [{ path: repoPath, bytes: expected }], (_entry, bytes) => {
        received = bytes;
      });

      assert.deepEqual(received, expected);
    } finally {
      repo.destroy();
    }
  });

  it("rejects a required smudge filter failure with Git context instead of succeeding", async () => {
    const repo = new RealSdRepo({ seed: "plain" });
    try {
      nodeFs.appendFileSync(
        path.join(repo.cwd, ".git", "config"),
        "\n[filter \"broken\"]\n\tsmudge = false\n\trequired = true\n",
      );
      nodeFs.writeFileSync(path.join(repo.cwd, ".gitattributes"), "failing.txt filter=broken\n");

      await assert.rejects(
        forEachWorktreeForm(repo.cwd, [{ path: "failing.txt", bytes: Buffer.from("stored\n", "utf8") }], () => {
          throw new Error("unexpected smudge callback");
        }),
        /git cat-file (?:--batch )?--filters[\s\S]*failing\.txt: smudge filter broken failed/i,
      );
    } finally {
      repo.destroy();
    }
  });

  it("preserves length-changing filters under -text and working-tree encoding", async () => {
    const repo = new RealSdRepo({ seed: "plain" });
    try {
      nodeFs.appendFileSync(
        path.join(repo.cwd, ".git", "config"),
        "\n[core]\n\tautocrlf = false\n[filter \"stripx\"]\n\tsmudge = tr -d x\n\trequired = true\n",
      );
      nodeFs.writeFileSync(
        path.join(repo.cwd, ".gitattributes"),
        "shrunk.txt -text filter=stripx\nencoded.txt text eol=lf working-tree-encoding=UTF-16LE\n",
      );

      const entries = [
        { path: "shrunk.txt", bytes: Buffer.from("xA\nxB\n", "utf8") },
        { path: "encoded.txt", bytes: Buffer.from("A\nB\n", "utf8") },
      ] as const;
      const received: Array<{ path: string; bytes: Buffer | null }> = [];
      await forEachWorktreeForm(repo.cwd, entries, (entry, bytes) => {
        received.push({ path: entry.path, bytes });
      });

      assert.deepEqual(received, [
        { path: "shrunk.txt", bytes: Buffer.from("A\nB\n", "utf8") },
        { path: "encoded.txt", bytes: Buffer.from("A\nB\n", "utf16le") },
      ]);
    } finally {
      repo.destroy();
    }
  });

  it("uses updated attributes after ordered writes and deletion", async () => {
    const repo = new RealSdRepo({ seed: "plain" });
    try {
      nodeFs.appendFileSync(path.join(repo.cwd, ".git", "config"), "\n[core]\n\tautocrlf = true\n");
      nodeFs.writeFileSync(path.join(repo.cwd, ".gitattributes"), "* text eol=lf\n");

      const entries = [
        { path: "a.txt", bytes: Buffer.from("a\n", "utf8") },
        { path: ".gitattributes", bytes: Buffer.from("* text eol=crlf\n", "utf8") },
        { path: "b.txt", bytes: Buffer.from("b\n", "utf8") },
        { path: ".gitattributes", bytes: Buffer.from("* text eol=lf\n", "utf8") },
        { path: "c.txt", bytes: Buffer.from("c\n", "utf8") },
        { path: ".gitattributes", bytes: null },
        { path: "d.txt", bytes: Buffer.from("d\n", "utf8") },
      ] as const;
      const received: Array<{ path: string; bytes: Buffer | null }> = [];

      await forEachWorktreeForm(repo.cwd, entries, (entry, bytes) => {
        const filePath = worktreePath(repo, entry.path);
        if (bytes === null) {
          nodeFs.rmSync(filePath, { force: true });
        } else {
          nodeFs.writeFileSync(filePath, bytes);
        }
        received.push({ path: entry.path, bytes });
      });

      assert.deepEqual(received, [
        { path: "a.txt", bytes: Buffer.from("a\n", "utf8") },
        { path: ".gitattributes", bytes: Buffer.from("* text eol=crlf\n", "utf8") },
        { path: "b.txt", bytes: Buffer.from("b\r\n", "utf8") },
        { path: ".gitattributes", bytes: Buffer.from("* text eol=lf\r\n", "utf8") },
        { path: "c.txt", bytes: Buffer.from("c\n", "utf8") },
        { path: ".gitattributes", bytes: null },
        { path: "d.txt", bytes: Buffer.from("d\r\n", "utf8") },
      ]);
    } finally {
      repo.destroy();
    }
  });

  it("honors legacy crlf attributes with a CRLF core eol", async () => {
    const repo = new RealSdRepo({ seed: "plain" });
    try {
      nodeFs.appendFileSync(path.join(repo.cwd, ".git", "config"), "\n[core]\n\tautocrlf = false\n\teol = crlf\n");
      nodeFs.writeFileSync(path.join(repo.cwd, ".gitattributes"), "legacy.txt crlf\n");

      let received: Buffer | null = null;
      await forEachWorktreeForm(repo.cwd, [{ path: "legacy.txt", bytes: Buffer.from("legacy\n", "utf8") }], (_entry, bytes) => {
        received = bytes;
      });

      assert.deepEqual(received, Buffer.from("legacy\r\n", "utf8"));
    } finally {
      repo.destroy();
    }
  });
});

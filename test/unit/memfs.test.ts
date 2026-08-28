import { describe, it } from "node:test";
import assert from "node:assert/strict";
import path from "node:path";
import os from "node:os";
import { fileURLToPath } from "node:url";
import { createMemFs } from "../support/memfs.js";

const repoRoot = fileURLToPath(new URL("../..", import.meta.url));

describe("MemFs overlay", () => {
  it("serves sandbox roots from memory and reads/writes round-trip", () => {
    const fs = createMemFs();
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "memfs-test-"));
    assert.equal(fs.existsSync(root), true);

    const nested = path.join(root, "a", "b", "c");
    fs.mkdirSync(nested, { recursive: true });
    assert.equal(fs.existsSync(nested), true);

    const file = path.join(nested, "hello.txt");
    fs.writeFileSync(file, "hello");
    assert.equal(fs.readFileSync(file, "utf8"), "hello");
    assert.ok(Buffer.isBuffer(fs.readFileSync(file)));
    assert.equal(fs.existsSync(file), true);

    fs.appendFileSync(file, " world");
    assert.equal(fs.readFileSync(file, "utf8"), "hello world");

    const st = fs.statSync(file);
    assert.equal(st.isFile(), true);
    assert.equal(st.isDirectory(), false);
    assert.equal(st.size, "hello world".length);
  });

  it("lists directory entries with file types, sorted", () => {
    const fs = createMemFs();
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "memfs-dir-"));
    fs.writeFileSync(path.join(root, "b.txt"), "b");
    fs.writeFileSync(path.join(root, "a.txt"), "a");
    fs.mkdirSync(path.join(root, "sub"));

    const names = /* SAFETY: asserted as string[]. */ fs.readdirSync(root) as string[];
    assert.deepEqual(names, ["a.txt", "b.txt", "sub"]);

    const dirents = fs.readdirSync(root, { withFileTypes: true });
    const sub = dirents.find((d) => d.name === "sub")!;
    assert.equal(sub.isDirectory(), true);
    const a = dirents.find((d) => d.name === "a.txt")!;
    assert.equal(a.isFile(), true);
  });

  it("renames files and directory subtrees within memory", () => {
    const fs = createMemFs();
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "memfs-rename-"));
    fs.mkdirSync(path.join(root, "d"), { recursive: true });
    fs.writeFileSync(path.join(root, "d", "x.txt"), "x");

    fs.renameSync(path.join(root, "d"), path.join(root, "e"));
    assert.equal(fs.existsSync(path.join(root, "d")), false);
    assert.equal(fs.existsSync(path.join(root, "e", "x.txt")), true);
    assert.equal(fs.readFileSync(path.join(root, "e", "x.txt"), "utf8"), "x");
  });

  it("copies files and recursive trees", () => {
    const fs = createMemFs();
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "memfs-copy-"));
    fs.mkdirSync(path.join(root, "src", "nested"), { recursive: true });
    fs.writeFileSync(path.join(root, "src", "top.txt"), "top");
    fs.writeFileSync(path.join(root, "src", "nested", "deep.txt"), "deep");

    fs.cpSync(path.join(root, "src"), path.join(root, "dst"), { recursive: true });
    assert.equal(fs.readFileSync(path.join(root, "dst", "top.txt"), "utf8"), "top");
    assert.equal(fs.readFileSync(path.join(root, "dst", "nested", "deep.txt"), "utf8"), "deep");

    fs.copyFileSync(path.join(root, "src", "top.txt"), path.join(root, "copy.txt"));
    assert.equal(fs.readFileSync(path.join(root, "copy.txt"), "utf8"), "top");
  });

  it("removes files and recursive directories", () => {
    const fs = createMemFs();
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "memfs-rm-"));
    fs.mkdirSync(path.join(root, "tree", "child"), { recursive: true });
    fs.writeFileSync(path.join(root, "tree", "child", "f.txt"), "f");

    fs.rmSync(path.join(root, "tree"), { recursive: true, force: true });
    assert.equal(fs.existsSync(path.join(root, "tree")), false);

    fs.writeFileSync(path.join(root, "solo.txt"), "s");
    fs.unlinkSync(path.join(root, "solo.txt"));
    assert.equal(fs.existsSync(path.join(root, "solo.txt")), false);
  });

  it("supports symlinks with lstat/readlink", () => {
    const fs = createMemFs();
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "memfs-link-"));
    fs.writeFileSync(path.join(root, "target.txt"), "T");
    fs.symlinkSync("target.txt", path.join(root, "link.txt"));

    assert.equal(fs.readlinkSync(path.join(root, "link.txt")), "target.txt");
    assert.equal(fs.lstatSync(path.join(root, "link.txt")).isSymbolicLink(), true);
    assert.equal(fs.readFileSync(path.join(root, "link.txt"), "utf8"), "T");
  });

  it("writes through createWriteStream on finish", async () => {
    const fs = createMemFs();
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "memfs-stream-"));
    const target = path.join(root, "streamed.bin");
    const ws = fs.createWriteStream(target);
    await new Promise<void>((resolve, reject) => {
      ws.on("finish", () => resolve());
      ws.on("error", reject);
      ws.write(Buffer.from("part1-"));
      ws.write(Buffer.from("part2"));
      ws.end();
    });
    assert.equal(fs.readFileSync(target, "utf8"), "part1-part2");
  });

  it("throws ENOENT for missing memory paths", () => {
    const fs = createMemFs();
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "memfs-enoent-"));
    assert.throws(() => fs.readFileSync(path.join(root, "nope.txt")), (e: NodeJS.ErrnoException) => e.code === "ENOENT");
    assert.equal(fs.existsSync(path.join(root, "nope.txt")), false);
  });

  it("recursive mkdir fails with ENOTDIR when an intermediate path is a file", () => {
    const fs = createMemFs();
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "memfs-enotdir-"));
    const blocked = path.join(root, "snapshots");
    fs.writeFileSync(blocked, "occupied\n");
    assert.throws(
      () => fs.mkdirSync(path.join(blocked, "evt"), { recursive: true }),
      (e: NodeJS.ErrnoException) => e.code === "ENOTDIR",
    );
    assert.equal(fs.existsSync(path.join(blocked, "evt")), false);
  });

  it("passes non-sandbox paths through to real node:fs", () => {
    const fs = createMemFs();
    // The repo package.json is a real file outside any memory root.
    assert.equal(fs.existsSync(path.join(repoRoot, "package.json")), true);
    const pkg = /* SAFETY: asserted as string. */ fs.readFileSync(path.join(repoRoot, "package.json"), "utf8") as string;
    assert.ok(pkg.includes("\"name\""));
  });
});

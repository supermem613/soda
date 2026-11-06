import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const [operation, ...args] = process.argv.slice(2);
if (operation === "reference") {
  const [modulePath, root, pathname, blob, workHex] = args;
  const backend = await import(pathToFileURL(path.join(path.dirname(modulePath), "chunk-5OFI3CXK.js")).href);
  const ownedRoot = fs.realpathSync(root);
  function owned(options) {
    if (fs.realpathSync(options?.cwd ?? process.cwd()) !== ownedRoot) {
      throw new Error("reference Git call escaped owned fixture");
    }
  }
  backend.setGitBackend({
    run(argv, options) {
      owned(options);
      return backend.realGitRun(argv, options);
    },
    readHead(repoRoot) {
      owned({ cwd: repoRoot });
      return backend.readHeadShaRef(repoRoot);
    },
  });
  const oracle = await import(pathToFileURL(modulePath).href);
  const result = {};
  for (const [name, run] of [
    ["smudge", () => oracle.worktreeForm(root, pathname, { blobSha: blob })],
    ["clean", () => oracle.blobForm(root, pathname, Buffer.from(workHex, "hex"))],
  ]) {
    try {
      result[name] = { ok: true, hex: Buffer.from(run()).toString("hex") };
    } catch (error) {
      result[name] = { ok: false, error: String(error.message) };
    }
  }
  process.stdout.write(JSON.stringify(result));
} else if (operation === "fail") {
  process.stderr.write("owned required filter failed");
  process.exitCode = 23;
} else if (operation === "clean" || operation === "smudge") {
  const bytes = fs.readFileSync(0);
  process.stdout.write(
    operation === "smudge" ? Buffer.concat([Buffer.from("WORK:"), bytes]) : bytes.subarray(5),
  );
} else if (operation === "process") {
  function exact(length) {
    const bytes = Buffer.alloc(length);
    let offset = 0;
    while (offset < length) {
      const count = fs.readSync(0, bytes, offset, length - offset, null);
      if (count === 0) {
        if (offset === 0) return null;
        throw new Error("truncated owned filter packet");
      }
      offset += count;
    }
    return bytes;
  }
  function readList() {
    const packets = [];
    for (;;) {
      const header = exact(4);
      if (header === null) return null;
      const length = Number.parseInt(header.toString("ascii"), 16);
      if (length === 0) return packets;
      if (length < 4) throw new Error("invalid owned filter packet");
      packets.push(exact(length - 4));
    }
  }
  function send(bytes) {
    const header = (bytes.length + 4).toString(16).padStart(4, "0");
    fs.writeSync(1, Buffer.from(header));
    fs.writeSync(1, bytes);
  }
  const flush = () => fs.writeSync(1, Buffer.from("0000"));
  const greeting = readList().map(bytes => bytes.toString());
  if (greeting.join("") !== "git-filter-client\nversion=2\n") {
    throw new Error("invalid owned filter greeting");
  }
  send(Buffer.from("git-filter-server\n"));
  send(Buffer.from("version=2\n"));
  flush();
  readList();
  send(Buffer.from("capability=clean\n"));
  send(Buffer.from("capability=smudge\n"));
  flush();
  for (;;) {
    const headers = readList();
    if (headers === null) break;
    const values = headers.map(bytes => bytes.toString());
    const input = Buffer.concat(readList());
    const smudge = values.includes("command=smudge\n");
    send(Buffer.from("status=success\n"));
    flush();
    send(smudge ? Buffer.concat([Buffer.from("WORK:"), input]) : input.subarray(5));
    flush();
    flush();
  }
} else {
  throw new Error(`unknown owned filter operation: ${operation}`);
}

import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const MAX_DATA_LEN = 65516;
const rawArgs = process.argv.slice(2);
const receiptArg = rawArgs.find((arg) => arg.startsWith("--receipt="));
const receiptPath = receiptArg?.slice("--receipt=".length);
const [operation, ...args] = rawArgs.filter((arg) => !arg.startsWith("--receipt="));

function record(value) {
  if (!receiptPath) throw new Error("missing owned filter-contract receipt path");
  fs.appendFileSync(receiptPath, `${JSON.stringify(value)}\n`);
}

function writeAll(fd, bytes) {
  let offset = 0;
  while (offset < bytes.length) {
    offset += fs.writeSync(fd, bytes, offset, bytes.length - offset);
  }
}

function readExact(length, allowEof = false) {
  const bytes = Buffer.allocUnsafe(length);
  let offset = 0;
  while (offset < length) {
    const count = fs.readSync(0, bytes, offset, length - offset, null);
    if (count === 0) {
      if (allowEof && offset === 0) return null;
      throw new Error("truncated filter protocol input");
    }
    offset += count;
  }
  return bytes;
}

function readList() {
  const packets = [];
  for (;;) {
    const header = readExact(4, true);
    if (header === null) return null;
    const length = Number.parseInt(header.toString("ascii"), 16);
    if (!Number.isFinite(length) || length < 0) throw new Error("invalid packet length");
    if (length === 0) return packets;
    if (length < 4) throw new Error("unexpected packet terminator");
    packets.push(readExact(length - 4));
  }
}

function writePacket(bytes) {
  const header = Buffer.from((bytes.length + 4).toString(16).padStart(4, "0"));
  writeAll(1, header);
  writeAll(1, bytes);
}

function writeList(lines) {
  for (const line of lines) writePacket(Buffer.from(line));
  writeAll(1, Buffer.from("0000"));
}

function writeContent(bytes) {
  for (let offset = 0; offset < bytes.length; offset += MAX_DATA_LEN) {
    writePacket(bytes.subarray(offset, Math.min(offset + MAX_DATA_LEN, bytes.length)));
  }
  writeAll(1, Buffer.from("0000"));
}

function applyFilter(direction, bytes, action) {
  if (action === "identity") return bytes;
  if (action !== "transform") throw new Error(`unknown filter action ${action}`);
  if (direction === "smudge") return Buffer.concat([Buffer.from("WORK:"), bytes]);
  if (direction === "clean") return bytes.subarray(5);
  throw new Error(`unknown filter direction ${direction}`);
}

function diagnostic(tag, direction) {
  return `filter-contract:${tag}-${direction}-exit23`;
}

function oneShot(action, tag, direction, pathname) {
  const input = fs.readFileSync(0);
  const output = applyFilter(direction, input, action);
  record({
    kind: "oneshot",
    action,
    tag,
    direction,
    pathname,
    cwd: process.cwd(),
    inputLength: input.length,
    inputHex: input.toString("hex"),
    outputLength: output.length,
    outputHex: output.toString("hex"),
    exitCode: 0,
  });
  writeAll(1, output);
}

function oneShotFailure(tag, direction, pathname) {
  const input = fs.readFileSync(0);
  const message = diagnostic(tag, direction);
  record({
    kind: "oneshot-failure",
    tag,
    direction,
    pathname,
    cwd: process.cwd(),
    inputLength: input.length,
    inputHex: input.toString("hex"),
    diagnostic: message,
    exitCode: 23,
  });
  fs.writeSync(2, `${message}\n`);
  process.exitCode = 23;
}

function parseLines(packets) {
  return packets.map(packet => packet.toString("utf8"));
}

function packetLines(packets) {
  return packets.reduce((total, packet) => total + Math.ceil(packet.length / MAX_DATA_LEN), 0);
}

function processFilter(mode) {
  const clientGreeting = readList();
  if (clientGreeting === null) throw new Error("missing client greeting");
  const greetingLines = parseLines(clientGreeting);
  if (mode === "malformed-greeting") {
    const message = "filter-contract:malformed-server-greeting";
    record({
      kind: "process-handshake",
      mode,
      cwd: process.cwd(),
      clientGreeting: greetingLines,
      serverGreeting: ["git-filter-invalid\n", "version=2\n"],
      diagnostic: message,
    });
    fs.writeSync(2, `${message}\n`);
    writeList(["git-filter-invalid\n", "version=2\n"]);
    return;
  }

  writeList(["git-filter-server\n", "version=2\n"]);
  const clientCapabilities = readList();
  if (clientCapabilities === null) throw new Error("missing client capabilities");
  const selected = parseLines(clientCapabilities);
  const advertised = mode === "missing-capability"
    ? ["capability=clean\n"]
    : ["capability=clean\n", "capability=smudge\n"];
  const handshakeDiagnostic = mode === "missing-capability"
    ? "filter-contract:missing-smudge-capability"
    : mode === "delayed"
      ? "filter-contract:unnegotiated-status-delayed"
      : null;
  record({
    kind: "process-handshake",
    mode,
    cwd: process.cwd(),
    clientGreeting: greetingLines,
    clientCapabilities: selected,
    serverCapabilities: advertised,
    diagnostic: handshakeDiagnostic,
  });
  if (handshakeDiagnostic) fs.writeSync(2, `${handshakeDiagnostic}\n`);
  writeList(advertised);

  for (;;) {
    const headers = readList();
    if (headers === null) break;
    const headerLines = parseLines(headers);
    const command = headerLines.find(line => line.startsWith("command="))?.slice(8, -1);
    const pathname = headerLines.find(line => line.startsWith("pathname="))?.slice(9, -1);
    const contentPackets = readList();
    if (contentPackets === null) throw new Error("missing request content list");
    const input = Buffer.concat(contentPackets);
    const direction = command;
    const output = mode === "missing-capability" && direction === "smudge"
      ? Buffer.alloc(0)
      : applyFilter(direction, input, "transform");
    const inputPacketCount = contentPackets.length;
    const outputPacketCount = Math.ceil(output.length / MAX_DATA_LEN);
    let status = "success";
    let message = null;
    if (mode === "status-error") {
      status = "error";
      message = "filter-contract:process-status-error";
    } else if (mode === "status-abort") {
      status = "abort";
      message = "filter-contract:process-status-abort";
    } else if (mode === "truncated-content") {
      message = "filter-contract:process-truncated-content";
    } else if (mode === "final-status-error") {
      message = "filter-contract:final-status-error-after-content";
    } else if (mode === "delayed") {
      status = "delayed";
      message = "filter-contract:unnegotiated-status-delayed";
    }
    record({
      kind: "process-request",
      mode,
      direction,
      pathname,
      cwd: process.cwd(),
      headerLines,
      negotiatedCapabilities: advertised,
      status,
      diagnostic: message,
      inputLength: input.length,
      inputPacketCount,
      inputHex: input.toString("hex"),
      outputLength: output.length,
      outputPacketCount,
      outputHex: output.toString("hex"),
    });
    if (message && message !== handshakeDiagnostic) fs.writeSync(2, `${message}\n`);

    if (mode === "truncated-content") {
      writeList(["status=success\n"]);
      writeAll(1, Buffer.from("0068x"));
      fs.closeSync(1);
      record({
        kind: "process-exit",
        mode,
        cwd: process.cwd(),
        stdinEof: false,
        exited: true,
      });
      return;
    }

    if (mode === "final-status-error") {
      writeList(["status=success\n"]);
      writeContent(output);
      writeList(["status=error\n"]);
      continue;
    }

    writeList([`status=${status}\n`]);
    writeContent(status === "success" ? output : Buffer.alloc(0));
    writeList([]);
    record({
      kind: "process-response",
      mode,
      direction,
      pathname,
      cwd: process.cwd(),
      responseFlushLists: 3,
      outputPacketCount,
      stdinEof: false,
    });
  }
  record({
    kind: "process-exit",
    mode,
    cwd: process.cwd(),
    stdinEof: true,
    exited: true,
  });
}

async function reference(modulePath, root, pathname, blob, inputPath) {
  const ownedRoot = fs.realpathSync(root);
  const backendPath = path.join(path.dirname(modulePath), "chunk-5OFI3CXK.js");
  const backend = await import(pathToFileURL(backendPath).href);
  function guard(options) {
    const candidate = fs.realpathSync(options?.cwd ?? process.cwd());
    if (candidate !== ownedRoot) {
      throw new Error("filter-contract Git call escaped owned fixture");
    }
  }
  backend.setGitBackend({
    run(argv, options) {
      guard(options);
      return backend.realGitRun(argv, options);
    },
    readHead(repoRoot) {
      guard({ cwd: repoRoot });
      return backend.readHeadShaRef(repoRoot);
    },
  });
  const oracle = await import(pathToFileURL(modulePath).href);
  const input = fs.readFileSync(inputPath);
  const result = {};
  for (const [name, run] of [
    ["smudge", () => oracle.worktreeForm(root, pathname, { blobSha: blob })],
    ["clean", () => oracle.blobForm(root, pathname, input)],
  ]) {
    try {
      const bytes = Buffer.from(await run());
      result[name] = { ok: true, hex: bytes.toString("hex") };
    } catch (error) {
      result[name] = {
        ok: false,
        error: String(error?.message ?? error),
      };
    }
  }
  process.stdout.write(JSON.stringify(result));
}

if (operation === "oneshot") {
  const [action, tag, direction, pathname] = args;
  oneShot(action, tag, direction, pathname);
} else if (operation === "oneshot-fail") {
  const [tag, direction, pathname] = args;
  oneShotFailure(tag, direction, pathname);
} else if (operation === "process") {
  processFilter(args[0]);
} else if (operation === "reference") {
  await reference(...args);
} else {
  throw new Error(`unknown filter-contract operation ${operation}`);
}

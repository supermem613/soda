"use strict";

const fs = require("node:fs");
const net = require("node:net");
const path = require("node:path");
const crypto = require("node:crypto");
const { spawnSync } = require("node:child_process");

function pageantAbsent() {
  const source = 'using System; using System.Runtime.InteropServices; public static class SodaPageantProbe { [DllImport("user32.dll", CharSet=CharSet.Ansi)] public static extern IntPtr FindWindow(string className, string windowName); }';
  const script = `Add-Type -TypeDefinition '${source}'; [Console]::WriteLine([SodaPageantProbe]::FindWindow('Pageant','Pageant') -eq [IntPtr]::Zero)`;
  const executable = path.join(process.env.SystemRoot, "System32", "WindowsPowerShell", "v1.0", "powershell.exe");
  const result = spawnSync(executable, ["-NoProfile", "-NonInteractive", "-Command", script], { encoding: "utf8" });
  if (result.error) throw result.error;
  if (result.status !== 0 || result.stdout.trim() !== "True") {
    throw new Error(`SSH_AGENT_SETUP: Pageant absence not qualified: ${result.status}: ${result.stdout} ${result.stderr}`);
  }
  return true;
}

if (process.argv[2] === "--probe") {
  process.stdout.write(`${JSON.stringify({ pageantAbsent: pageantAbsent() })}\n`);
} else {
  serve();
}

function uint32(value) {
  const bytes = Buffer.alloc(4);
  bytes.writeUInt32BE(value);
  return bytes;
}

function string(bytes) {
  return Buffer.concat([uint32(bytes.length), bytes]);
}

class WireError extends Error {}

function reader(bytes) {
  let offset = 0;
  return {
    uint32() {
      if (offset + 4 > bytes.length) throw new WireError("truncated integer");
      const value = bytes.readUInt32BE(offset);
      offset += 4;
      return value;
    },
    string() {
      const length = this.uint32();
      if (length > bytes.length - offset) throw new WireError("truncated string");
      const value = bytes.subarray(offset, offset + length);
      offset += length;
      return value;
    },
    finish() {
      if (offset !== bytes.length) throw new WireError("trailing bytes");
    },
  };
}

function serve() {
  if (process.platform !== "win32") throw new Error("SSH_AGENT_SETUP: Windows fixture only");
  pageantAbsent();
  const [homeArgument, pipe, mode, log] = process.argv.slice(2);
  if (!["correct", "wrong-key", "wrong-signature"].includes(mode)) {
    throw new Error("SSH_AGENT_SETUP: invalid agent mode");
  }
  if (!/^\\\\\.\\pipe\\soda-g6-agent-[0-9a-f-]+$/.test(pipe)) {
    throw new Error("SSH_AGENT_SETUP: pipe must belong to this fixture");
  }
  const home = fs.realpathSync(homeArgument);
  const directory = fs.realpathSync(path.join(home, ".ssh"));
  if (path.dirname(directory).toLowerCase() !== home.toLowerCase()) {
    throw new Error("SSH_AGENT_SETUP: key directory escapes owned home");
  }
  const file = (name) => {
    const candidate = path.join(directory, name);
    if (!fs.lstatSync(candidate).isFile() || fs.realpathSync(candidate).toLowerCase() !== candidate.toLowerCase()) {
      throw new Error("SSH_AGENT_SETUP: keys must be owned regular files");
    }
    return fs.readFileSync(candidate);
  };
  if (path.dirname(path.resolve(log)).toLowerCase() !== directory.toLowerCase()) {
    throw new Error("SSH_AGENT_SETUP: log escapes owned key directory");
  }
  const publicName = mode === "wrong-key" ? "wrong.pub" : "correct.pub";
  const privateName = mode === "correct" ? "correct" : "wrong";
  const [kind, encoded] = file(publicName).toString("utf8").trim().split(/\s+/);
  if (kind !== "ssh-rsa") throw new Error("SSH_AGENT_SETUP: owned RSA public key required");
  const publicBlob = Buffer.from(encoded, "base64");
  const privateKey = crypto.createPrivateKey(file(privateName));
  const fingerprint = crypto.createHash("sha256").update(publicBlob).digest("hex");
  const record = (event) => fs.appendFileSync(log, `${JSON.stringify({ ...event, fingerprint, mode })}\n`);
  fs.writeFileSync(log, "");
  const clients = new Set();
  const server = net.createServer((socket) => {
    clients.add(socket);
    socket.on("close", () => clients.delete(socket));
    socket.on("error", (error) => {
      record({ status: "socket-error", error: error.message });
      socket.destroy();
    });
    let buffered = Buffer.alloc(0);
    socket.on("data", (chunk) => {
      buffered = Buffer.concat([buffered, chunk]);
      while (buffered.length >= 4) {
        const length = buffered.readUInt32BE(0);
        if (length > buffered.length - 4) break;
        const payload = buffered.subarray(4, 4 + length);
        buffered = buffered.subarray(4 + length);
        const requestType = payload[0];
        let response;
        try {
          const request = reader(payload.subarray(1));
          // These message and flag values are the SSH agent wire contract.
          if (requestType === 11) {
            request.finish();
            response = Buffer.concat([Buffer.from([12]), uint32(1), string(publicBlob), string(Buffer.from("Marcus Markiewicz owned audit key"))]);
            record({ requestType, status: "identities" });
          } else if (requestType === 13) {
            const key = request.string();
            const data = request.string();
            const flags = request.uint32();
            request.finish();
            if (!key.equals(publicBlob)) throw new WireError("unknown identity");
            if (![0, 2, 4].includes(flags)) throw new WireError("unsupported signature flags");
            const algorithm = flags === 4 ? "rsa-sha2-512" : flags === 2 ? "rsa-sha2-256" : "ssh-rsa";
            const digest = flags === 4 ? "RSA-SHA512" : flags === 2 ? "RSA-SHA256" : "RSA-SHA1";
            const signature = crypto.sign(digest, data, privateKey);
            const signed = Buffer.concat([string(Buffer.from(algorithm)), string(signature)]);
            response = Buffer.concat([Buffer.from([14]), string(signed)]);
            record({ requestType, status: "signed", algorithm, flags, dataBytes: data.length });
          } else {
            throw new WireError("unsupported request");
          }
        } catch (error) {
          if (!(error instanceof WireError)) throw error;
          response = Buffer.from([5]);
          record({ requestType: requestType ?? null, status: "refused", reason: error.message });
        }
        socket.write(string(response));
      }
    });
  });
  server.on("error", (error) => { throw error; });
  server.listen(pipe, () => process.stdout.write(`${JSON.stringify({ ready: true, pipe, pageantAbsent: true, fingerprint })}\n`));
  process.stdin.resume();
  process.stdin.on("end", () => {
    for (const socket of clients) socket.destroy();
    server.close();
  });
}

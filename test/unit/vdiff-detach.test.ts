// Unit coverage for the detached `sd vdiff` launch. The live window server runs
// in a background worker so the command returns the terminal immediately; this
// asserts the handshake relay (worker envelope -> this terminal, then let go)
// and that the internal worker flag is stripped before commander sees it.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { EventEmitter } from "node:events";
import { PassThrough } from "node:stream";
import { relayVdiffWorkerHandshake, VDIFF_DETACH_WORKER_FLAG } from "../../src/vdiff/detach.js";
import { preprocessArgv } from "../../src/grammar/preprocess.js";
import type { PlatformHost } from "../../src/platform/host.js";

class FakeChild extends EventEmitter {
  stdout = new PassThrough();
  stderr = new PassThrough();
  unrefCalled = false;
  unref(): void {
    this.unrefCalled = true;
  }
}

function fakeIo(): { host: PlatformHost; out: () => string; err: () => string; code: () => number } {
  let outBuf = "";
  let errBuf = "";
  let exitCode = 0;
  const host: PlatformHost = {
    out: (s) => {
      outBuf += s;
    },
    err: (s) => {
      errBuf += s;
    },
    setExitCode: (c) => {
      exitCode = c;
    },
    exit: (c) => {
      throw new Error(`exit ${c}`);
    },
    homeDir: () => "/home",
    exitCode: () => exitCode,
  };
  return { host, out: () => outBuf, err: () => errBuf, code: () => exitCode };
}

describe("vdiff / detached launch", () => {
  it("relays the worker success envelope and lets the worker keep serving", async () => {
    const io = fakeIo();
    const child = new FakeChild();
    const done = relayVdiffWorkerHandshake(child as never, io.host);
    const envelope = JSON.stringify({ ok: true, command: "vdiff", data: [{ url: "http://127.0.0.1:5000/?token=abc", mode: "window" }] });
    child.stdout.write(envelope + "\n");
    await done;
    assert.match(io.out(), /http:\/\/127\.0\.0\.1:5000/, "the worker URL reaches this terminal");
    assert.equal(io.code(), 0, "a successful launch exits zero");
    assert.equal(child.unrefCalled, true, "the worker is detached so this process can exit");
  });

  it("mirrors a worker startup error and its non-zero exit", async () => {
    const io = fakeIo();
    const child = new FakeChild();
    const done = relayVdiffWorkerHandshake(child as never, io.host);
    const errorEnvelope = JSON.stringify({ ok: false, command: "vdiff", error: "soda: not a soda repo" });
    child.stdout.write(errorEnvelope + "\n");
    child.emit("exit", 1);
    await done;
    assert.match(io.out(), /not a soda repo/, "the worker error reaches this terminal");
    assert.equal(io.code(), 1, "a failed launch mirrors the worker exit code");
  });

  it("strips the internal worker flag before commander and records it on globals", () => {
    const result = preprocessArgv(["vdiff", "-c", "deadbeef", VDIFF_DETACH_WORKER_FLAG]);
    assert.equal(result.globals.vdiffDetachWorker, true, "the worker flag is captured on globals");
    assert.deepEqual(result.remaining, ["vdiff", "-c", "deadbeef"], "the worker flag never reaches commander");
  });
});

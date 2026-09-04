import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { createRevertProgressReporter } from "../../src/commands/revert.js";
import { createProgressRenderer, type ProgressEvent } from "../../src/cli/progress.js";

function eventRenderer(events: ProgressEvent[]) {
  return {
    emit(event: ProgressEvent): void {
      events.push(event);
    },
    done(): void {},
  };
}

describe("revert progress", () => {
  it("uses elapsed completed paths with a 30-second cadence and resets from emissions", () => {
    const events: ProgressEvent[] = [];
    let clock = 0;
    const progress = createRevertProgressReporter({
      renderer: eventRenderer(events),
      now: () => clock,
    });

    progress.start(5);
    assert.equal(events.length, 1);
    assert.equal(events[0].current, 0);
    assert.equal(events[0].total, 5);
    assert.equal(events[0].fraction, 0);

    clock = 29_998;
    progress.pathCompleted("success");
    clock = 29_999;
    progress.pathCompleted("warning");
    assert.equal(events.length, 1, "no heartbeat is allowed before 29,999 ms");

    clock = 30_000;
    progress.pathCompleted("error");
    assert.equal(events.length, 2);
    assert.equal(events[1].current, 3);
    assert.equal(events[1].total, 5);
    assert.equal(events[1].fraction, 0.6);
    assert.match(events[1].message, /restore/);

    clock = 59_999;
    progress.pathCompleted("success");
    assert.equal(events.length, 2, "the cadence must reset from the emitted update");
    clock = 60_000;
    progress.pathCompleted("success");
    assert.equal(events.length, 3);
    assert.equal(events[2].current, 5);
    assert.equal(events[2].fraction, 1);
  });

  it("finishes at 100 percent and formats captured and TTY output without scheduling", () => {
    let clock = 0;
    let scheduled = 0;
    let captured = "";
    const capturedRenderer = createProgressRenderer({
      err: { write: (chunk) => { captured += chunk; } },
      isTTY: false,
      spinnerFrames: [""],
      setInterval: () => {
        scheduled += 1;
        return {};
      },
      now: () => clock,
    });
    const capturedProgress = createRevertProgressReporter({
      renderer: capturedRenderer,
      now: () => clock,
    });
    capturedProgress.start(2);
    capturedProgress.pathCompleted("success");
    capturedProgress.pathCompleted("success");
    capturedProgress.finish();

    assert.equal(scheduled, 0);
    assert.ok(captured.includes("sd revert restore started (0% • 0/2)\n"));
    assert.ok(captured.includes("sd revert restore complete (100% • 2/2)\n"));
    assert.equal(captured.includes("\r"), false);

    let tty = "";
    const ttyRenderer = createProgressRenderer({
      err: { write: (chunk) => { tty += chunk; } },
      isTTY: true,
      spinnerFrames: [""],
      setInterval: () => {
        scheduled += 1;
        return {};
      },
      now: () => clock,
    });
    const ttyProgress = createRevertProgressReporter({ renderer: ttyRenderer, now: () => clock });
    ttyProgress.start(2);
    ttyProgress.pathCompleted("success");
    ttyProgress.pathCompleted("success");
    ttyProgress.finish();
    ttyRenderer.done();

    assert.equal(scheduled, 0);
    assert.match(tty, /\r\x1b\[2K/);
    assert.match(tty, /sd revert restore complete.*100%.*2\/2\)\n/);
  });
});

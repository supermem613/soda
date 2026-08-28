import assert from "node:assert/strict";
import { test } from "node:test";
import {
  createReviewLiveSession,
  type ReviewLiveSnapshot,
} from "../../src/review/liveSession.js";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

test("createReviewLiveSession starts off/idle with generation 0", () => {
  const session = createReviewLiveSession();
  assert.deepEqual(session.snapshot(), {
    enabled: false,
    phase: "idle",
    generation: 0,
  } satisfies ReviewLiveSnapshot);
});

test("enable Live and begin/end refresh succeed to live/idle with bumped generation", () => {
  const session = createReviewLiveSession();
  session.setEnabled(true);
  assert.equal(session.snapshot().enabled, true);
  assert.equal(session.snapshot().phase, "live");

  session.beginRefresh();
  assert.equal(session.snapshot().phase, "refreshing");
  assert.equal(session.snapshot().generation, 0);

  session.endRefreshOk();
  const snap = session.snapshot();
  assert.equal(snap.phase, "live");
  assert.equal(snap.generation, 1);
  assert.equal(runtimeTypeName(snap.lastSuccessAt), "number");
  assert.equal(snap.error, undefined);
});

test("failed refresh records error phase and keeps prior generation", () => {
  const session = createReviewLiveSession();
  session.setEnabled(true);
  session.beginRefresh();
  session.endRefreshOk();
  session.beginRefresh();
  session.endRefreshError("network down");
  const snap = session.snapshot();
  assert.equal(snap.phase, "error");
  assert.equal(snap.error, "network down");
  assert.equal(snap.generation, 1);
});

test("markStale is used when a change is known but refresh cannot apply yet", () => {
  const session = createReviewLiveSession();
  session.setEnabled(true);
  session.markStale("unlock edits before refresh");
  const snap = session.snapshot();
  assert.equal(snap.phase, "stale");
  assert.equal(snap.error, "unlock edits before refresh");
});

test("disable Live returns to off/idle and clears error", () => {
  const session = createReviewLiveSession();
  session.setEnabled(true);
  session.beginRefresh();
  session.endRefreshError("boom");
  session.setEnabled(false);
  const snap = session.snapshot();
  assert.equal(snap.enabled, false);
  assert.equal(snap.phase, "idle");
  assert.equal(snap.generation, 0);
  assert.equal(snap.error, undefined);
});

test("subscribers receive every transition", () => {
  const session = createReviewLiveSession();
  const seen: string[] = [];
  const stop = session.subscribe((snap) => {
    seen.push(`${snap.enabled ? "on" : "off"}:${snap.phase}`);
  });
  session.setEnabled(true);
  session.beginRefresh();
  session.endRefreshOk();
  stop();
  session.setEnabled(false);
  assert.deepEqual(seen, ["off:idle", "on:live", "on:refreshing", "on:live"]);
});

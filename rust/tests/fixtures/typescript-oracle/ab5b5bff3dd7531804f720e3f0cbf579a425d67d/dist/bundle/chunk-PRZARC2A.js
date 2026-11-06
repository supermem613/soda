import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  DEFAULT_STREAM,
  pal
} from "./chunk-EV4QPXXP.js";

// src/diff/streamTarget.ts
function resolveStreamPreviewTarget(options) {
  if (options.streamName === DEFAULT_STREAM) {
    return {
      tip: options.defaultTip,
      base: options.defaultBaseRef ?? null
    };
  }
  const base = resolveStreamPreviewBase({
    repoRoot: options.repoRoot,
    defaultTip: options.defaultTip,
    tip: options.tip,
    baseSha: options.baseSha,
    originTip: options.originTip,
    remoteBaseRef: options.remoteBaseRef
  });
  return {
    tip: options.tip,
    base
  };
}
function resolveStreamPreviewBase(options) {
  const originBase = mergeBase(options.repoRoot, options.originTip ?? null, options.tip);
  if (originBase) {
    return originBase;
  }
  if (options.baseSha) {
    return options.baseSha;
  }
  if (options.remoteBaseRef) {
    return options.remoteBaseRef;
  }
  return mergeBase(options.repoRoot, options.defaultTip, options.tip);
}
function mergeBase(repoRoot, a, b) {
  if (!a || !b) {
    return null;
  }
  const r = pal.history.mergeBase(a, b, repoRoot);
  if (r.status !== 0) {
    return null;
  }
  return r.stdout.trim() || null;
}

export {
  resolveStreamPreviewTarget
};

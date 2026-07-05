import { DEFAULT_STREAM } from "../domain/types.js";
import { pal } from "../git/pal.js";

export interface StreamPreviewTarget {
  base: string | null;
  tip: string | null;
}

interface StreamPreviewTargetOptions {
  repoRoot: string;
  streamName: string;
  defaultTip: string | null;
  tip: string | null;
  defaultBaseRef?: string | null;
  baseSha?: string | null;
  originTip?: string | null;
  remoteBaseRef?: string | null;
}

export function resolveStreamPreviewTarget(options: StreamPreviewTargetOptions): StreamPreviewTarget {
  if (options.streamName === DEFAULT_STREAM) {
    return {
      tip: options.defaultTip,
      base: options.defaultBaseRef ?? null,
    };
  }

  const base = resolveStreamPreviewBase({
    repoRoot: options.repoRoot,
    defaultTip: options.defaultTip,
    tip: options.tip,
    baseSha: options.baseSha,
    originTip: options.originTip,
    remoteBaseRef: options.remoteBaseRef,
  });

  return {
    tip: options.tip,
    base,
  };
}

interface StreamPreviewBaseOptions {
  repoRoot: string;
  defaultTip: string | null;
  tip: string | null;
  baseSha?: string | null;
  originTip?: string | null;
  remoteBaseRef?: string | null;
}

export function resolveStreamPreviewBase(options: StreamPreviewBaseOptions): string | null {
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

function mergeBase(repoRoot: string, a: string | null, b: string | null): string | null {
  if (!a || !b) {
    return null;
  }
  const r = pal.history.mergeBase(a, b, repoRoot);
  if (r.status !== 0) {
    return null;
  }
  return r.stdout.trim() || null;
}

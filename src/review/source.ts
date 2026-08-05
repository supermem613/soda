import type { SdContext } from "../context.js";
import { SodaError } from "../errors.js";
import { currentStream, readStreams } from "../workspace/streams.js";
import { readPending } from "../workspace/pending.js";

export const REVIEW_HISTORY_TOKEN = "...";
export const REVIEW_HISTORY_DEFAULT_MAX = 25;

export interface ReviewSourceOptions {
  c?: string;
  stream?: string;
  fromDiff?: string;
  stdin?: boolean;
  m?: string;
}

export interface ResolvedReviewSource {
  kind: "stream" | "changelist" | "commit" | "dpk";
  id: string;
  stream?: string;
  c?: string;
  dpkPath?: string;
}

export function resolveReviewSource(
  ctx: SdContext,
  target: string | undefined,
  options: ReviewSourceOptions,
): ResolvedReviewSource | undefined {
  if (target === undefined) {
    if (options.stream) {
      const streamId = options.stream === "."
        ? currentStream(readStreams(ctx.workspaceDir, { wtName: ctx.wtName }), ctx.wtName)
        : options.stream;
      return { kind: "stream", id: streamId, stream: options.stream };
    }
    if (options.c) {
      const pending = readPending(ctx.workspaceDir, ctx.wtName);
      return pending.changelists[options.c]
        ? { kind: "changelist", id: options.c, c: options.c }
        : { kind: "commit", id: options.c, c: options.c };
    }
    return undefined;
  }

  const streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (target === ".") {
    const activeStream = currentStream(streams, ctx.wtName);
    return { kind: "stream", id: activeStream, stream: target };
  }
  if (Object.prototype.hasOwnProperty.call(streams.streams, target)) {
    return { kind: "stream", id: target, stream: target };
  }
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  if (pending.changelists[target]) {
    return { kind: "changelist", id: target, c: target };
  }
  return { kind: "commit", id: target, c: target };
}

export function assertReviewSourceSelector(
  commandName: string,
  target: string | undefined,
  options: ReviewSourceOptions,
): void {
  const explicitSelectors = [options.stream, options.c, options.stdin, options.fromDiff]
    .filter((value) => value !== undefined && value !== false);
  if (explicitSelectors.length > 1) {
    throw new SodaError({
      sdMessage: `soda: ${commandName} source selector conflict: explicit source selectors cannot be combined.`,
      hint: "Choose one of --stream, -c, --stdin, or --from-diff.",
    });
  }
  if (target !== undefined && explicitSelectors.length > 0) {
    throw new SodaError({
      sdMessage: `soda: ${commandName} source selector conflict: positional target cannot be combined with --stream, -c, --stdin, or --from-diff.`,
      hint: "Choose either a positional target or an explicit source selector, but not both.",
    });
  }
}

export function resolveReviewHistoryDepth(options: ReviewSourceOptions): number {
  const parsed = options.m === undefined ? REVIEW_HISTORY_DEFAULT_MAX : Number.parseInt(options.m, 10);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : REVIEW_HISTORY_DEFAULT_MAX;
}

export function assertHistoryDepthAliasOnly(
  commandName: string,
  historyAlias: boolean,
  options: ReviewSourceOptions,
): void {
  if (!historyAlias && options.m !== undefined) {
    throw new SodaError({
      sdMessage: `soda: sd ${commandName} -m applies to the commit-history view opened by \`sd ${commandName} ...\`.`,
      hint: `Combine -m with the ... alias, for example \`sd ${commandName} ... -m 50\`.`,
    });
  }
}

export function isReviewHistoryAlias(target: string | undefined): boolean {
  return target === REVIEW_HISTORY_TOKEN;
}

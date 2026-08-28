/**
 * Best-effort bind/dispose of unified review sessions from vdiff/tdiff runtimes.
 *
 * WHY: launchers own process lifetime; the agent plane only needs durable
 * registry rows when a soda workspace exists. Failures here must not break the
 * human UI path.
 */

import {
  createReviewSession,
  disposeReviewSession,
  reviewSessionDir,
  updateReviewSessionRuntime,
  writeReviewSessionStructure,
  type ReviewRuntimeKind,
  type ReviewSessionSurface,
} from "./sessionStore.js";
import { buildReviewSessionStructure } from "./sessionStructure.js";
import type { VdiffRecord } from "./records.js";
import {
  findRepoRoot,
  isWorkspaceInitialized,
  repoWorkspaceDir,
} from "../workspace/paths.js";

export interface BoundReviewSession {
  workspaceDir: string;
  sessionId: string;
  sessionDir: string;
}

export function tryBindReviewSession(input: {
  sessionId: string;
  surface: ReviewSessionSurface;
  cwd: string;
  repoRootHint?: string;
  runtime: {
    kind: ReviewRuntimeKind;
    pid: number;
    url?: string;
    startedAt: string;
    heartbeatAt: string;
    capabilities?: string[];
  };
  records?: readonly VdiffRecord[];
  now?: () => Date;
}): BoundReviewSession | null {
  try {
    const repoRoot = resolveRepoRoot(input.cwd, input.repoRootHint);
    if (!repoRoot || !isWorkspaceInitialized(repoRoot)) {
      return null;
    }
    const workspaceDir = repoWorkspaceDir(repoRoot);
    createReviewSession({
      workspaceDir,
      repoRoot,
      sessionId: input.sessionId,
      surface: input.surface,
      cwd: input.cwd,
      now: input.now,
    });
    updateReviewSessionRuntime({
      workspaceDir,
      sessionId: input.sessionId,
      runtime: input.runtime,
      now: input.now,
    });
    if (input.records) {
      writeReviewSessionStructure(
        workspaceDir,
        input.sessionId,
        buildReviewSessionStructure({
          sessionId: input.sessionId,
          records: input.records,
          generatedAt: (input.now ?? (() => new Date()))().toISOString(),
        }),
      );
    }
    return {
      workspaceDir,
      sessionId: input.sessionId,
      sessionDir: reviewSessionDir(workspaceDir, input.sessionId),
    };
  } catch {
    return null;
  }
}

export function tryRefreshReviewSessionStructure(
  bound: BoundReviewSession | null,
  records: readonly VdiffRecord[],
  now: () => Date = () => new Date(),
): void {
  if (!bound) {
    return;
  }
  try {
    writeReviewSessionStructure(
      bound.workspaceDir,
      bound.sessionId,
      buildReviewSessionStructure({
        sessionId: bound.sessionId,
        records,
        generatedAt: now().toISOString(),
      }),
    );
  } catch {
    // Structure refresh is best-effort.
  }
}

export function tryDisposeBoundReviewSession(bound: BoundReviewSession | null): void {
  if (!bound) {
    return;
  }
  try {
    disposeReviewSession({
      workspaceDir: bound.workspaceDir,
      sessionId: bound.sessionId,
    });
  } catch {
    // Dispose is best-effort on shutdown paths.
  }
}

function resolveRepoRoot(cwd: string, hint?: string): string | null {
  const candidates = [hint, cwd].filter((value): value is string => Boolean(value && value.trim()));
  for (const candidate of candidates) {
    try {
      return findRepoRoot(candidate);
    } catch {
      // try next
    }
  }
  return null;
}

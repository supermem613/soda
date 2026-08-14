import { StructuredResult } from "../domain/StructuredResult.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { runReadCommand } from "../runtime.js";
import {
  listReviewSessions,
  readReviewSession,
  readReviewSessionStructure,
  type ReviewSessionSnapshot,
} from "../review/sessionStore.js";
import { filterReviewStructureFiles } from "../review/sessionStructure.js";

export interface ReviewCommandOptions {
  file?: string;
  patch?: boolean;
}

/**
 * Agent control plane for live and suspended review sessions.
 * JSON envelope command is always `review` (no --json flag).
 */
export function registerReview(globals: SdGlobalOpts) {
  return async (
    op: string | undefined,
    sessionId: string | undefined,
    options: ReviewCommandOptions = {},
  ) => {
    return runReadCommand("review", globals, async (ctx) => {
      const verb = (op ?? "list").trim().toLowerCase();
      if (verb !== "list" && verb !== "show") {
        throw new SodaError({
          sdMessage: `soda: unknown 'sd review' subcommand '${verb}'.`,
          hint: "Use: sd review list | sd review show [session] [-f <file>] [-p]",
        });
      }

      if (verb === "list") {
        const sessions = listReviewSessions({ workspaceDir: ctx.workspaceDir }).map(toListEntry);
        return new StructuredResult("review", sessions);
      }

      const targetId = sessionId?.trim() || pickDefaultSessionId(ctx.workspaceDir);
      if (!targetId) {
        throw new SodaError({
          sdMessage: "soda: no review session found.",
          hint: "Start a review with `sd vdiff` or `sd tdiff`, then run `sd review list`.",
        });
      }

      const session = readReviewSession(ctx.workspaceDir, targetId);
      if (!session) {
        throw new SodaError({
          sdMessage: `soda: review session not found: ${targetId}`,
          hint: "Run `sd review list` to see live and suspended sessions.",
        });
      }

      const structure = readReviewSessionStructure(ctx.workspaceDir, targetId);
      const files = structure
        ? filterReviewStructureFiles(structure, options.file)
        : [];

      return new StructuredResult("review", {
        sessionId: session.sessionId,
        surface: session.manifest.surface,
        status: session.manifest.status,
        alive: session.alive,
        openTaskCount: session.manifest.openTaskCount,
        rev: session.manifest.rev,
        createdAt: session.manifest.createdAt,
        updatedAt: session.manifest.updatedAt,
        runtime: session.runtime
          ? {
            kind: session.runtime.kind,
            pid: session.runtime.pid,
            url: session.runtime.url ?? null,
            heartbeatAt: session.runtime.heartbeatAt,
          }
          : null,
        structure: structure
          ? {
            schemaVersion: structure.schemaVersion,
            generatedAt: structure.generatedAt,
            fileCount: structure.files.length,
            files,
          }
          : null,
        // Patch bodies are opt-in later; -p currently only signals intent.
        patch: options.patch ? { included: false, reason: "patch projection not available yet" } : undefined,
      });
    });
  };
}

function pickDefaultSessionId(workspaceDir: string): string | undefined {
  const sessions = listReviewSessions({ workspaceDir });
  const running = sessions.filter((session) => session.manifest.status === "running" && session.alive);
  if (running.length === 1) {
    return running[0]?.sessionId;
  }
  if (sessions.length === 1) {
    return sessions[0]?.sessionId;
  }
  return undefined;
}

function toListEntry(session: ReviewSessionSnapshot) {
  return {
    sessionId: session.sessionId,
    surface: session.manifest.surface,
    status: session.manifest.status,
    alive: session.alive,
    openTaskCount: session.manifest.openTaskCount,
    rev: session.manifest.rev,
    updatedAt: session.manifest.updatedAt,
    runtimeKind: session.runtime?.kind ?? null,
    pid: session.runtime?.pid ?? null,
    url: session.runtime?.url ?? null,
  };
}

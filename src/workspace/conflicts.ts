import { conflictsPath } from "./paths.js";
import { readJsonStrict, writeJsonAtomic } from "./pending.js";
import { assertCurrentPersistentStoreById } from "./persistentStores.js";
import type { JsonObject, JsonValue } from "../domain/json.js";
import { isObjectOrNull, isRuntimeBoolean, isRuntimeString } from "../domain/runtime-type.js";
import type { ConflictState } from "../domain/types.js";

// The on-disk schema version this soda writes for conflicts.json. Each version is
// additive over the last (only optional fields were added): v2 added identity /
// mode / tripleHash fields, v3 added per-chunk `decisions`. Normal reads only
// accept the current store; `sd doctor fix` owns legacy migration.
const CONFLICTS_VERSION = 3 as const;

const EMPTY: JsonObject = { version: CONFLICTS_VERSION, conflicts: [] };
const SIDE_REF_KINDS: ReadonlySet<string> = new Set(["stream", "remote-branch", "branch", "commit"]);
const SIDE_REF_LOCATIONS: ReadonlySet<string> = new Set(["local", "remote"]);
const GIT_FILE_MODES = new Set(["100644", "100755", "120000", "160000"]);
const CONFLICT_ORIGINS = new Set([
  "stream-rebase",
  "pull",
  "sync-step",
  "carry",
  "branch-divergence",
  "stream-merge",
  "sidequest-finish",
  "sidequest-refresh",
]);

function isRecord<TUnparsed>(value: TUnparsed): value is TUnparsed & JsonObject {
  return Boolean(value) && isObjectOrNull(value) && !Array.isArray(value);
}

function invalidConflictField(field: string, message: string): never {
  throw new Error(`workspace conflicts.json ${field} ${message}`);
}

function assertStringField(record: JsonObject, property: string, field: string): void {
  if (!isRuntimeString(record[property])) {
    invalidConflictField(field, "must be a string");
  }
}

function assertNullableStringField(record: JsonObject, property: string, field: string): void {
  if (record[property] !== null && !isRuntimeString(record[property])) {
    invalidConflictField(field, "must be a string or null");
  }
}

function assertSideRef<TUnparsed>(value: TUnparsed, field: string): void {
  if (!isRecord(value)) {
    invalidConflictField(field, "must be a complete SideRef object");
  }
  assertStringField(value, "ref", `${field}.ref`);
  assertStringField(value, "name", `${field}.name`);
  if (!isRuntimeString(value.kind) || !SIDE_REF_KINDS.has(value.kind)) {
    invalidConflictField(`${field}.kind`, "must be stream, remote-branch, branch, or commit");
  }
  if (!isRuntimeString(value.location) || !SIDE_REF_LOCATIONS.has(value.location)) {
    invalidConflictField(`${field}.location`, "must be local or remote");
  }
  if (!isRuntimeBoolean(value.current)) {
    invalidConflictField(`${field}.current`, "must be a boolean");
  }
  assertStringField(value, "commit", `${field}.commit`);
}

function assertModeField(record: JsonObject, property: string, field: string): void {
  const mode = record[property];
  if (mode !== null && (!isRuntimeString(mode) || !GIT_FILE_MODES.has(mode))) {
    invalidConflictField(field, "must be a supported Git file mode or null");
  }
}

function assertDecisions<TUnparsed>(value: TUnparsed, field: string): void {
  if (!isRecord(value)) {
    invalidConflictField(field, "must be an object");
  }
  for (const [chunkId, decision] of Object.entries(value)) {
    const decisionField = `${field}.${chunkId}`;
    if (!isRecord(decision)) {
      invalidConflictField(decisionField, "must be an object");
    }
    if (decision.kind !== "take-ref") {
      invalidConflictField(`${decisionField}.kind`, "must be take-ref");
    }
    if (decision.ref !== "base" && decision.ref !== "ours" && decision.ref !== "theirs") {
      invalidConflictField(`${decisionField}.ref`, "must be base, ours, or theirs");
    }
  }
}

function assertConflictRecord<TUnparsed>(value: TUnparsed, index: number): void {
  const prefix = `conflicts[${index}]`;
  if (!isRecord(value)) {
    invalidConflictField(prefix, "must be an object");
  }
  assertStringField(value, "path", `${prefix}.path`);
  if (!Array.isArray(value.cls) || !value.cls.every((entry) => isRuntimeString(entry))) {
    invalidConflictField(`${prefix}.cls`, "must be an array of strings");
  }
  assertNullableStringField(value, "base", `${prefix}.base`);
  assertNullableStringField(value, "ours", `${prefix}.ours`);
  assertNullableStringField(value, "theirs", `${prefix}.theirs`);
  assertStringField(value, "createdAt", `${prefix}.createdAt`);

  if ("materialized" in value && value.materialized !== null && !isRuntimeString(value.materialized)) {
    invalidConflictField(`${prefix}.materialized`, "must be a string or null");
  }
  if ("viewFlushed" in value && !isRuntimeBoolean(value.viewFlushed)) {
    invalidConflictField(`${prefix}.viewFlushed`, "must be a boolean");
  }
  if ("origin" in value && (!isRuntimeString(value.origin) || !CONFLICT_ORIGINS.has(value.origin))) {
    invalidConflictField(`${prefix}.origin`, "must be a supported conflict origin");
  }
  if ("currentRef" in value) {
    assertSideRef(value.currentRef, `${prefix}.currentRef`);
  }
  if ("otherRef" in value) {
    assertSideRef(value.otherRef, `${prefix}.otherRef`);
  }
  if ("tripleHash" in value) {
    assertStringField(value, "tripleHash", `${prefix}.tripleHash`);
  }
  for (const field of ["baseMode", "oursMode", "theirsMode"]) {
    if (field in value) {
      assertModeField(value, field, `${prefix}.${field}`);
    }
  }
  if ("decisions" in value) {
    assertDecisions(value.decisions, `${prefix}.decisions`);
  }
}

function assertConflictState<TUnparsed>(value: TUnparsed): asserts value is TUnparsed & ConflictState {
  if (!isRecord(value) || !Array.isArray(value.conflicts)) {
    invalidConflictField("conflicts", "must be an array");
  }
  value.conflicts.forEach((conflict, index) => assertConflictRecord(conflict, index));
}

/**
 * Read the carried-conflict store for a worktree. Strict and fail-loud: a
 * corrupt or future-versioned store raises rather than resetting, because a
 * conflict is unresolved user work and must never be dropped silently. A legacy
 * v1/v2 store fails loudly and points at `sd doctor fix`.
 */
export function readConflicts(workspaceDir: string, wtName: string): ConflictState {
  assertCurrentPersistentStoreById("worktree-conflicts", { workspaceDir, wtName });
  const state = readJsonStrict<JsonValue>(conflictsPath(workspaceDir, wtName), structuredClone(EMPTY));
  assertConflictState(state);
  if (state.version !== CONFLICTS_VERSION) {
    throw new Error(
      `workspace conflicts.json is version ${state.version}, but this soda speaks version ${CONFLICTS_VERSION}. ` +
        `Upgrade soda; it will not silently misread a newer conflict store.`,
    );
  }
  return state;
}

/**
 * Persist conflicts.json. conflicts.json lives in the WORKSPACE lock domain
 * because reconcile materializes worktree markers under the WORKSPACE lock and the
 * record must be written atomically with them. Every writer (reconcile, resolve)
 * and every gate reader (submit, pack, shelve) already holds the WORKSPACE lock
 * when it touches the store, so this writer is intentionally lock-free: taking
 * the WORKSPACE lock here would re-enter a lock the caller already holds and
 * deadlock. Callers that are NOT already under the WORKSPACE lock must wrap this
 * in `withLock(workspaceDir, ...)`.
 */
export function writeConflictsDirect(workspaceDir: string, wtName: string, state: ConflictState): void {
  // Always stamp the current version so a legacy v1 store upgrades on first write.
  writeJsonAtomic(conflictsPath(workspaceDir, wtName), { version: CONFLICTS_VERSION, conflicts: state.conflicts });
}

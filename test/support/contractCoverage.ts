import { AsyncLocalStorage } from "node:async_hooks";
import { createHash } from "node:crypto";

/**
 * Per-git-call coverage recording for the production-PAL contract lane.
 *
 * The contract lane exists to pin UNIQUE (input, output, git command) triples
 * against real git. Spawn COUNTS, which is all the budget could see before this
 * module, cannot tell coverage from redundancy: two contracts asserting the same
 * thing against the same state cost two spawns and look exactly like two
 * contracts asserting different things. This records the triple itself so
 * redundancy becomes visible, and therefore gateable.
 *
 * INVARIANT for anything reading these records: `key` is stable across machines
 * and runs. Every volatile token (temp path, object id, pid, timestamp) must be
 * redacted by `normalizeArgv` before it reaches a hash, or the key stops being
 * comparable between the recorded ledger and a fresh run and the guard turns
 * into noise.
 */

export type GitCallOrigin = "backend" | "direct";

export interface ContractCallProvenance {
  contractId: string;
  stepId: string;
  obligationId: string;
  reviewer: string;
}

export interface GitCallRecord {
  /** Argv with volatile tokens redacted; the "git command" of the triple. */
  argv: string[];
  /** Running hash of everything that happened in this repo first; the "input". */
  stateId: string;
  /** Hash of status + stdout + stderr; the "output". */
  outputId: string;
  /** stateId + argv + outputId, the full triple, which is what must be unique. */
  key: string;
  status: number;
  /** Bytes rather than content: a large-blob contract must not bloat the report. */
  stdoutBytes: number;
  stderrBytes: number;
  ms: number;
  origin: GitCallOrigin;
  /** Opaque id of the repo this ran in, so setup sequences can be clustered. */
  repo: string;
  /** Sanctioned fixture builder this call came from, when one declared itself. */
  builder: string | null;
  /** Reviewed semantic provenance for this call, when one declared itself. */
  provenance: ContractCallProvenance | null;
}

const HEX_40 = /^[0-9a-f]{40}$/i;
const HEX_SHORT = /^[0-9a-f]{7,64}$/i;
/**
 * Object ids appear EMBEDDED as well as standalone, notably in
 * `update-index --cacheinfo <mode>,<oid>,<path>`. A commit oid is derived from
 * the commit timestamp, so it differs on every run: leaving one unredacted
 * anywhere in a token makes that call's key unstable and silently unmatchable
 * against the recorded ledger.
 */
const HEX_EMBEDDED = /\b[0-9a-f]{40}\b/gi;
/**
 * Git abbreviates object ids in human-readable output, and the recorded state
 * chains over observed output: one unredacted abbreviation makes every
 * subsequent key for that repository irreproducible. Keep output's
 * 7-character rule aligned with argv without changing the argv pattern.
 */
const HEX_OUTPUT_EMBEDDED = /\b[0-9a-f]{7,64}\b/gi;

let records: GitCallRecord[] = [];
const repoStates = new Map<string, string>();
const builderStack: string[] = [];
const resetListeners = new Set<() => void>();
const contractCallProvenance = new AsyncLocalStorage<ContractCallProvenance>();

export function withContractCallProvenance<T>(
  provenance: ContractCallProvenance,
  body: () => T,
): T {
  return contractCallProvenance.run(provenance, body);
}

export function currentContractCallProvenance(): ContractCallProvenance | null {
  return contractCallProvenance.getStore() ?? null;
}

function sha1(value: string): string {
  return createHash("sha1").update(value, "utf8").digest("hex").slice(0, 12);
}

/**
 * Strip everything that changes between runs while keeping everything that
 * changes the contract.
 *
 * Redaction is deliberately aggressive on VALUES and never on structure: a token
 * that merely names where the fixture happens to live carries no contract, while
 * the verb, the flags and the option NAMES are the contract. Keeping a temp path
 * or an object id would make every run produce fresh keys and defeat the guard.
 */
export function normalizeArgv(argv: readonly string[]): string[] {
  return argv.map((raw) => {
    const token = String(raw).replace(HEX_EMBEDDED, "<oid>");
    if (HEX_40.test(token)) {
      return "<oid>";
    }
    // key=value options: redact only the value, since the key is the contract.
    const eq = token.indexOf("=");
    if (eq > 0 && !token.startsWith("--no-")) {
      const key = token.slice(0, eq);
      const value = token.slice(eq + 1);
      return `${key}=${normalizeValue(value)}`;
    }
    return normalizeValue(token);
  });
}

function normalizeValue(token: string): string {
  if (!token) {
    return token;
  }
  if (HEX_40.test(token)) {
    return "<oid>";
  }
  // Absolute paths name where the fixture lives, never what it asserts.
  if (/^[a-zA-Z]:[\\/]/.test(token) || token.startsWith("/") || token.includes("\\") || token.includes("/")) {
    if (/soda-|tmp|temp|AppData|Users/i.test(token)) {
      return "<path>";
    }
  }
  if (HEX_SHORT.test(token) && token.length >= 7) {
    return "<oid>";
  }
  return token;
}

/**
 * Repo identity for state tracking.
 *
 * Keyed on the directory the call ran in. A worktree rooted elsewhere therefore
 * reads as its own repo, which is correct for this purpose: its state genuinely
 * did evolve independently.
 */
function repoKey(cwd: string | undefined): string {
  return String(cwd ?? "<none>");
}

/**
 * Declare a sanctioned setup region.
 *
 * Setup is the only git that may legitimately repeat across contracts, so it has
 * to be distinguishable from an assertion rather than inferred. Calls made while
 * a builder is on the stack are attributed to it and are exempt from the
 * uniqueness rule; everything else is an asserted call and must be unique.
 */
export function withFixtureBuilder<T>(name: string, body: () => T): T {
  builderStack.push(name);
  try {
    return body();
  } finally {
    builderStack.pop();
  }
}

export async function withFixtureBuilderAsync<T>(name: string, body: () => Promise<T>): Promise<T> {
  builderStack.push(name);
  try {
    return await body();
  } finally {
    builderStack.pop();
  }
}

/** Active fixture builder name, or null when the call is not builder-owned setup. */
export function currentFixtureBuilder(): string | null {
  return builderStack.length ? builderStack[builderStack.length - 1]! : null;
}

/**
 * Redact volatile tokens from observed output before it is hashed.
 *
 * Output is half the contract, but raw output is not reproducible: a commit oid
 * is derived from its timestamp, so `rev-parse HEAD` prints something new on
 * every run, and fixture paths carry a fresh temp directory. Hashing either
 * would give the same contract a different key each run and the ledger could
 * never match. Redaction costs some discriminating power between two different
 * oids, which the state chain still separates, and buys reproducibility, which
 * nothing else can.
 */
export function normalizeOutput(text: string): string {
  return text
    .replace(HEX_OUTPUT_EMBEDDED, "<oid>")
    .replace(/[a-zA-Z]:[\\/][^\s"']*/g, "<path>")
    .replace(/\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}[^\s"']*/g, "<time>")
    .replace(/\b\d{9,}\b/g, "<epoch>");
}

export function recordGitCall(input: {
  argv: readonly string[];
  cwd?: string;
  status: number;
  stdout?: string | Buffer;
  stderr?: string | Buffer;
  ms?: number;
  origin: GitCallOrigin;
}): void {
  const argv = normalizeArgv(input.argv);
  const key = repoKey(input.cwd);
  const priorState = repoStates.get(key) ?? "empty";

  const stdout = toBuffer(input.stdout);
  const stderr = toBuffer(input.stderr);
  const outputId = sha1(
    `${input.status}\u0000${normalizeOutput(stdout.toString("utf8"))}\u0000${normalizeOutput(stderr.toString("utf8"))}`,
  );
  const argvId = argv.join(" ");

  records.push({
    argv,
    stateId: priorState,
    outputId,
    key: sha1(`${priorState}\u0000${argvId}\u0000${outputId}`),
    status: input.status,
    stdoutBytes: stdout.byteLength,
    stderrBytes: stderr.byteLength,
    ms: Math.round(input.ms ?? 0),
    origin: input.origin,
    repo: sha1(key),
    builder: builderStack.length ? builderStack[builderStack.length - 1] : null,
    provenance: currentContractCallProvenance(),
  });

  // The next call's input is this call's aftermath, so state advances over the
  // command and its observed result, not over the command alone. Two repos that
  // ran the same commands with different results are genuinely different inputs.
  repoStates.set(key, sha1(`${priorState}\u0000${argvId}\u0000${outputId}`));
}

/**
 * Fold a non-git mutation into repo state.
 *
 * Without this a fixture that writes a file between two identical git calls
 * produces two identical state ids, and the guard reports a duplicate that is
 * not one. Any harness that mutates a worktree outside git MUST call this or the
 * uniqueness result is unsound in the unsafe direction.
 */
export function recordWorktreeMutation(cwd: string, detail: string): void {
  const key = repoKey(cwd);
  const priorState = repoStates.get(key) ?? "empty";
  repoStates.set(key, sha1(`${priorState}\u0000mutation\u0000${detail}`));
}

function toBuffer(value: string | Buffer | undefined): Buffer {
  if (value === undefined) {
    return Buffer.alloc(0);
  }
  return Buffer.isBuffer(value) ? value : Buffer.from(String(value), "utf8");
}

export function contractCoverageRecords(): GitCallRecord[] {
  return records;
}

export function registerContractCoverageResetListener(listener: () => void): void {
  resetListeners.add(listener);
}

export function resetContractCoverage(): void {
  records = [];
  repoStates.clear();
  builderStack.length = 0;
  for (const listener of resetListeners) {
    listener();
  }
}

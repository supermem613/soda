import { strict as assert } from "node:assert";
import { readFile } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const repositoryRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../..");

const documentPaths = {
  readme: resolve(repositoryRoot, "README.md"),
  sidequest: resolve(repositoryRoot, "docs/SIDEQUEST.md"),
  streams: resolve(repositoryRoot, "docs/STREAMS.md"),
  agentic: resolve(repositoryRoot, "docs/AGENTIC.md"),
  multiAgent: resolve(repositoryRoot, "docs/MULTI-AGENT.md"),
  conflicts: resolve(repositoryRoot, "docs/CONFLICTS.md"),
};

const argumentlessPush = /(?:`sd push`|(?:^|\n)\s*sd push\s*(?:#.*)?$)/im;
const primaryPullFlow = [
  /PR[- ]backed sidequest/i,
  /\bsd pull main\b/i,
  /\bsd resolve\b/i,
  /\bsd continue\b/i,
  argumentlessPush,
];
const targetSafeguards = [
  /bound (?:review )?branch|branch binding/i,
  /(?:recorded|stored|persisted|declared).{0,100}(?:PR[- ]target|pull target)/i,
  /bound[- ]remote|remote binding|bound remote/i,
  /(?:other|different).{0,100}(?:branch|remote).{0,100}(?:reject|refuse|block)|(?:reject|refuse|block).{0,100}(?:other|different).{0,100}(?:branch|remote)/i,
];
const boundSourceSync = [
  /(?:ordinary|regular|normal)\s+`?\bsd\s+sync\b/i,
  /(?:\bsd sync\b[\s\S]{0,320}(?:(?:stored|recorded|bound)(?:\s+source)?\s+branch[\s\S]{0,180}(?:remote|repository)|(?:remote|repository)[\s\S]{0,180}(?:stored|recorded|bound)(?:\s+source)?\s+branch))/i,
  /\bsd resolve\b[\s\S]{0,300}\bsd continue\b[\s\S]{0,300}(?:\bsd sync\b|publish\w*)/i,
];
const pushTargetContract = [
  /\bsd\s+push\s+<branch>\s+-t\s+<target>(?=\s|`|$)/i,
  /(?:explicit|specified|provided)[\s\S]{0,180}(?:target|-t)[\s\S]{0,180}(?:provenance|metadata)|(?:target|-t)[\s\S]{0,180}(?:explicit|specified|provided)[\s\S]{0,180}(?:provenance|metadata)/i,
  /(?:repo(?:sitory)?[- ]default|default (?:repository|repo) target|repo(?:sitory)? default)[\s\S]{0,220}(?:target|provenance|used|source)/i,
];
const publicationLifecycle = [
  /(?:\bsd push\b[\s\S]{0,300}(?:mark|transition|becom\w*|set)[\s\S]{0,120}\bpublished\b|\bpublished\b[\s\S]{0,300}(?:after|when|once|by)[\s\S]{0,60}\bsd push\b)/i,
  /(?:published[\s\S]{0,80}sidequest|sidequest[\s\S]{0,80}published)[\s\S]{0,300}(?:finish|finished)[\s\S]{0,180}(?:refus|reject|block|cannot|not allowed)|(?:finish|finished)[\s\S]{0,220}(?:published[\s\S]{0,80}sidequest|sidequest[\s\S]{0,80}published)[\s\S]{0,180}(?:refus|reject|block|cannot|not allowed)/i,
  /\bsd\s+sidequest\s+close\s+<name>(?=\s|`|[^\w\s]|$)/i,
  /\bsd\s+sidequest\s+abandon\s+<name>(?=\s|`|[^\w\s]|$)/i,
];
const targetContained = [
  /target[- ]contained/i,
  /(?:allowed|permitted|safe|only)[\s\S]{0,180}(?:fast[- ]forward|fast forward)[\s\S]{0,180}target[- ]contained|target[- ]contained[\s\S]{0,180}(?:allowed|permitted|safe|only)[\s\S]{0,180}(?:fast[- ]forward|fast forward)/i,
];

function requirePositive(
  documentLabel: string,
  document: string,
  patterns: RegExp[],
): void {
  for (const pattern of patterns) {
    assert.match(document, pattern, `${documentLabel}: ${pattern}`);
  }
}

test("documents safe sidequest stream pull and push across human guides", async () => {
  const documents = /* SAFETY: asserted as Record<keyof typeof documentPaths, string>. */ Object.fromEntries(
    await Promise.all(
      Object.entries(documentPaths).map(async ([name, path]) => [
        name,
        await readFile(path, "utf8"),
      ]),
    ),
  ) as Record<keyof typeof documentPaths, string>;

  requirePositive("README.md", documents.readme, [
    /### PR-backed sidequests/i,
    ...primaryPullFlow,
    ...targetSafeguards,
    ...boundSourceSync,
    ...pushTargetContract,
    ...publicationLifecycle,
    ...targetContained,
  ]);

  requirePositive("docs/SIDEQUEST.md", documents.sidequest, [
    /## PR-backed sidequests/i,
    ...primaryPullFlow,
    ...targetSafeguards,
    ...boundSourceSync,
    ...pushTargetContract,
    ...publicationLifecycle,
    ...targetContained,
  ]);

  requirePositive("docs/STREAMS.md", documents.streams, [
    /### PR-backed sidequest loop/i,
    ...primaryPullFlow,
    ...targetSafeguards,
    ...boundSourceSync,
    ...pushTargetContract,
    ...publicationLifecycle,
    ...targetContained,
  ]);

  requirePositive("docs/AGENTIC.md", documents.agentic, [
    /## Send a contained task to a sidequest/i,
    ...primaryPullFlow,
    /stream lock/i,
    ...targetSafeguards,
    ...boundSourceSync,
    ...pushTargetContract,
    ...publicationLifecycle,
    ...targetContained,
  ]);

  requirePositive("docs/MULTI-AGENT.md", documents.multiAgent, [
    /## Coordination invariants \(normative\)/i,
    ...primaryPullFlow,
    /worker|integrator/i,
    ...targetSafeguards,
    ...boundSourceSync,
    ...pushTargetContract,
    ...publicationLifecycle,
    ...targetContained,
  ]);

  requirePositive("docs/CONFLICTS.md", documents.conflicts, [
    /`branch-divergence`/i,
    /sd pull main/i,
    /PR[- ]target|pull target/i,
    /sd resolve/i,
    /sd continue/i,
    /finali[sz](?:es|e|ing).{0,100}(?:branch-divergence|pull).{0,100}(?:continue|transaction)/i,
  ]);
});

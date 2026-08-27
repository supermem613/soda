import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { isObjectOrNull } from "../../src/domain/runtime-type.js";

const workspaceRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../..");

function readGuidance(relativePath: string): string {
  try {
    return readFileSync(resolve(workspaceRoot, relativePath), "utf8");
  } catch (error: unknown) {
    if (
      error &&
      isObjectOrNull(error) &&
      "code" in error &&
      error.code === "ENOENT"
    ) {
      return "";
    }
    throw error;
  }
}

function requireGuidance(
  referenceLabel: string,
  document: string,
  pattern: RegExp,
): void {
  assert.match(document, pattern, `${referenceLabel}: ${pattern}`);
}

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

test("teaches agents the safe sidequest target-pull workflow", () => {
  const skill = readGuidance(".claude/skills/sd/SKILL.md");
  const overview = readGuidance(".claude/skills/sd/references/sidequest/README.md");
  const start = readGuidance(".claude/skills/sd/references/sidequest/start.md");
  const finish = readGuidance(".claude/skills/sd/references/sidequest/finish.md");
  const targetPull = readGuidance(
    ".claude/skills/sd/references/sidequest/target-pull.md",
  );

  requireGuidance(
    ".claude/skills/sd/SKILL.md",
    skill,
    /(?:\bPR\b|pull request)[\s\S]{0,300}target-pull\.md|target-pull\.md[\s\S]{0,300}(?:\bPR\b|pull request)/i,
  );
  requireGuidance(
    ".claude/skills/sd/SKILL.md",
    skill,
    /push\/pull[\s\S]{0,160}bind|bind[\s\S]{0,160}push\/pull/i,
  );
  requireGuidance(
    ".claude/skills/sd/SKILL.md",
    skill,
    /(?:ordinary|regular|normal)[\s\S]{0,120}\bsd\s+sync\b[\s\S]{0,300}(?:stored|recorded|bound|source)[\s\S]{0,120}(?:branch|remote)/i,
  );

  requireGuidance(
    ".claude/skills/sd/references/sidequest/README.md",
    overview,
    /\[[^\]]+\]\(\s*target-pull\.md(?:#[^)]+)?\s*\)/i,
  );

  requireGuidance(
    ".claude/skills/sd/references/sidequest/start.md",
    start,
    /\blocal\b[\s\S]{0,240}\bsidequest\b/i,
  );
  requireGuidance(
    ".claude/skills/sd/references/sidequest/start.md",
    start,
    /\b(?:bound|published)\b[\s\S]{0,240}\bsidequest\b|\bsidequest\b[\s\S]{0,240}\b(?:bound|published)\b/i,
  );
  requireGuidance(
    ".claude/skills/sd/references/sidequest/start.md",
    start,
    /(?:\bPR\b|pull request)[\s\S]{0,300}target-pull\.md|target-pull\.md[\s\S]{0,300}(?:\bPR\b|pull request)/i,
  );

  requireGuidance(
    ".claude/skills/sd/references/sidequest/finish.md",
    finish,
    /\blocal\b[\s\S]{0,260}(?:refresh|finish)|(?:refresh|finish)[\s\S]{0,260}\blocal\b/i,
  );
  requireGuidance(
    ".claude/skills/sd/references/sidequest/finish.md",
    finish,
    /\[[^\]]+\]\(\s*target-pull\.md(?:#[^)]+)?\s*\)/i,
  );
  requireGuidance(
    ".claude/skills/sd/references/sidequest/finish.md",
    finish,
    /(?:\bpublished\b|\bbound\b)[\s\S]{0,320}(?:target-pull|pull request|\bPR\b)|(?:target-pull|pull request|\bPR\b)[\s\S]{0,320}(?:\bpublished\b|\bbound\b)/i,
  );
  requireGuidance(
    ".claude/skills/sd/references/sidequest/finish.md",
    finish,
    publicationLifecycle[1],
  );
  requireGuidance(
    ".claude/skills/sd/references/sidequest/finish.md",
    finish,
    publicationLifecycle[2],
  );
  requireGuidance(
    ".claude/skills/sd/references/sidequest/finish.md",
    finish,
    publicationLifecycle[3],
  );

  requireGuidance(
    ".claude/skills/sd/references/sidequest/target-pull.md",
    targetPull,
    /\bsd\s+pull\s+main\b/i,
  );
  requireGuidance(
    ".claude/skills/sd/references/sidequest/target-pull.md",
    targetPull,
    /\bsafeguard(?:s|ing)?\b/i,
  );
  requireGuidance(
    ".claude/skills/sd/references/sidequest/target-pull.md",
    targetPull,
    /\bconflict(?:s|ed|ing)?\b/i,
  );
  requireGuidance(
    ".claude/skills/sd/references/sidequest/target-pull.md",
    targetPull,
    /\bsd\s+resolve\b/i,
  );
  requireGuidance(
    ".claude/skills/sd/references/sidequest/target-pull.md",
    targetPull,
    /\bsd\s+continue\b/i,
  );
  requireGuidance(
    ".claude/skills/sd/references/sidequest/target-pull.md",
    targetPull,
    /preserv\w*[\s\S]{0,160}\breview\b|\breview\b[\s\S]{0,160}preserv\w*/i,
  );
  for (const pattern of boundSourceSync) {
    requireGuidance(
      ".claude/skills/sd/references/sidequest/target-pull.md",
      targetPull,
      pattern,
    );
  }
  for (const pattern of pushTargetContract) {
    requireGuidance(
      ".claude/skills/sd/references/sidequest/target-pull.md",
      targetPull,
      pattern,
    );
  }
  requireGuidance(
    ".claude/skills/sd/references/sidequest/target-pull.md",
    targetPull,
    publicationLifecycle[0],
  );
  for (const pattern of targetContained) {
    requireGuidance(
      ".claude/skills/sd/references/sidequest/target-pull.md",
      targetPull,
      pattern,
    );
  }
  requireGuidance(
    ".claude/skills/sd/references/sidequest/target-pull.md",
    targetPull,
    /\bsd\s+sync\b[\s\S]{0,300}(?:reconcil\w*|publish\w*)[\s\S]{0,260}(?:bound|stored|source)[\s\S]{0,120}(?:branch|stream)/i,
  );
  requireGuidance(
    ".claude/skills/sd/references/sidequest/target-pull.md",
    targetPull,
    /\bsd\s+sync\b[\s\S]{0,300}(?:never|not)[\s\S]{0,120}(?:the\s+)?integration target/i,
  );
});

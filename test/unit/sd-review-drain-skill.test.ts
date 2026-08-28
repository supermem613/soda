import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const workspaceRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../..");

function readSkill(relativePath: string): string {
  return readFileSync(resolve(workspaceRoot, relativePath), "utf8");
}

function requireDrainProtocol(label: string, skill: string): void {
  assert.match(skill, /^name:\s*sd-review-drain\s*$/m, `${label}: skill name`);
  assert.match(
    skill,
    /Use when the user says drain/,
    `${label}: drain trigger in description`,
  );
  assert.match(skill, /\bsd-review\b/, `${label}: MCP server name`);
  assert.match(skill, /\breview_inbox\b/, `${label}: inbox tool`);
  assert.match(skill, /\breview_claim\b/, `${label}: claim tool`);
  assert.match(skill, /\breview_reply\b/, `${label}: reply tool`);
  assert.match(skill, /\breview_resolve\b/, `${label}: resolve tool`);
  assert.match(
    skill,
    /waiting inbox is empty|state[= ]waiting/,
    `${label}: empty-inbox stop`,
  );
  assert.match(
    skill,
    /Do not invent a slash command/,
    `${label}: no fake slash`,
  );
}

test("sd-review-drain skill binds drain to the MCP pull loop", () => {
  const claude = readSkill(".claude/skills/sd-review-drain/SKILL.md");
  const github = readSkill(".github/skills/sd-review-drain/SKILL.md");
  requireDrainProtocol(".claude/skills/sd-review-drain/SKILL.md", claude);
  requireDrainProtocol(".github/skills/sd-review-drain/SKILL.md", github);
  assert.equal(
    claude,
    github,
    "Claude and GitHub Copilot skill copies must stay identical",
  );
});

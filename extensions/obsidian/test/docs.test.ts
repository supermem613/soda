import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const extension = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
);
const root = path.resolve(extension, "..", "..");
const main = fs.readFileSync(path.join(extension, "src", "main.ts"), "utf8");
const settings = fs.readFileSync(path.join(extension, "src", "settings.ts"), "utf8");
const packageReadme = fs.readFileSync(path.join(extension, "README.md"), "utf8");
const architecture = fs.readFileSync(path.join(root, "docs", "OBSIDIAN.md"), "utf8");
const rootReadme = fs.readFileSync(path.join(root, "README.md"), "utf8");

function values(source: string, pattern: RegExp): string[] {
  return [...source.matchAll(pattern)].flatMap((match) =>
    match[1] === undefined ? [] : [match[1]],
  );
}

test("Obsidian documentation tracks commands, settings, and automatic scheduling", () => {
  const commands = values(main, /\bid:\s*["']([^"']+)["']/g);
  const settingsBody = settings.match(/interface SodaObsidianSettings\s*{([^}]+)}/)?.[1] ?? "";
  const keys = values(settingsBody, /^\s*(\w+):/gm);
  assert.equal(commands.length, 3);
  assert.equal(keys.length, 3);
  for (const value of [...commands, ...keys]) {
    assert.match(packageReadme, new RegExp(`\\b${value}\\b`));
    assert.match(architecture, new RegExp(`\\b${value}\\b`));
  }
  for (const document of [packageReadme, architecture]) {
    assert.doesNotMatch(document, /observe-only/i);
    assert.match(document, /pause/i);
    assert.match(document, /sync.*5.*minute/is);
    assert.match(document, /submit.*then.*sync/is);
    assert.match(document, /0.*disable/is);
    assert.match(document, /one.*countdown/is);
    assert.match(document, /double-click(?:ed|ing)? .*countdown.*pause/is);
    assert.match(document, /sync paused.*Resume/is);
    assert.match(document, /sync blocked.*reason.*Retry/is);
    assert.match(document, /(?:full failure text.*hover|hover.*full failure text)/is);
  }
  const diagnosticText = packageReadme.replace(/\s+/g, " ");
  for (const diagnosticFact of [
    /full diagnostics/i,
    /resolved executable/i,
    /CLI version/i,
    /capability/i,
    /status summary/i,
    /measured duration/i,
  ]) {
    assert.match(diagnosticText, diagnosticFact);
  }
  assert.match(architecture, /one Notice.*transition.*blocked/is);
  assert.match(architecture, /completion-based/i);
  assert.match(rootReadme, /\(\.\/docs\/OBSIDIAN\.md\)/);
});

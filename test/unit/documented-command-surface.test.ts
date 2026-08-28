import { before, describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, extname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { commandSpecs, type CommandSpec } from "../../src/registry.js";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const scanRoots = [".claude", "README.md", "docs", "extensions", "scripts", "src"];
const scanExtensions = new Set([".md", ".ts", ".tsx", ".js", ".mjs", ".ps1", ".json"]);
const ignoredDirs = new Set([".git", ".sd", ".soda", "coverage", "dist", "node_modules", "test-results"]);
const globalFlags = new Set(["-h", "-h", "-V", "-V", "-z"]);
const commandPaths = commandSpecs.map((spec) => spec.path.join(" "));
const topLevelCommands = new Set(commandSpecs.map((spec) => spec.path[0]));

function walk(entryPath: string): string[] {
  const stat = statSync(entryPath);
  if (stat.isFile()) {
    return scanExtensions.has(extname(entryPath)) ? [entryPath] : [];
  }
  if (!stat.isDirectory()) {
    return [];
  }
  const name = entryPath.split(/[\\/]/).at(-1) ?? "";
  if (ignoredDirs.has(name)) {
    return [];
  }
  return readdirSync(entryPath).flatMap((entry) => walk(join(entryPath, entry)));
}

function stripShellComment(text: string): string {
  // Keep `sd diff -- <path>` end-of-options; only drop `# comment` tails.
  const hash = text.search(/(^|\s)#(\s|$)/);
  return hash >= 0 ? text.slice(0, hash).trimEnd() : text;
}

function commandFragments(line: string): string[] {
  const fragments: string[] = [];
  for (const match of line.matchAll(/`([^`]*\bsd\s+[^`]*)`/g)) {
    fragments.push(...sdSubcommands(match[1]));
  }
  for (const match of line.matchAll(/'(\bsd\s+[^']*)'/g)) {
    fragments.push(...sdSubcommands(match[1]));
  }
  // Fenced bash examples often omit backticks: `sd config list -g`.
  const trimmed = line.trim();
  if (/^sd\s+\S/.test(trimmed)) {
    fragments.push(...sdSubcommands(trimmed));
  }
  return fragments;
}

function isNegativeReference(line: string): boolean {
  return /\b(no|not|without|never|removed|now-removed|future|deferred|deprecated)\b/i.test(line)
    || /does not expose|there are no|no current/i.test(line)
    || line.includes("⛔")
    || line.includes("🔮");
}

function sdSubcommands(text: string): string[] {
  if (text.includes("${")) {
    return [];
  }
  const cleaned = stripShellComment(text);
  return [...cleaned.matchAll(/\bsd\s+[^`'",.;:)|&]+/g)].map((match) => match[0].trim());
}

function cleanToken(token: string): string {
  return token.replace(/^[`"'([{<]+/, "").replace(/[`\\"'.,;:)\]}>]+$/, "");
}

function pathSpecFor(tokens: string[]): CommandSpec | undefined {
  for (let length = Math.min(tokens.length, 3); length >= 1; length -= 1) {
    const candidate = tokens.slice(0, length).join(" ");
    const spec = commandSpecs.find((command) => command.path.join(" ") === candidate);
    if (spec) {
      return spec;
    }
  }
  return undefined;
}

describe("documented sd command surface", () => {
  // One walk + one read of the doc/source scan roots. Both guards share the
  // inventory so the suite does not pay a second full-tree IO pass.
  let files: string[] = [];
  let linesByFile = new Map<string, string[]>();

  before(() => {
    files = scanRoots.flatMap((root) => walk(resolve(repoRoot, root)));
    linesByFile = new Map();
    for (const file of files) {
      linesByFile.set(file, readFileSync(file, "utf8").split(/\r?\n/));
    }
  });

  it("only documents registered sd commands and options", () => {
    const failures: string[] = [];

    for (const file of files) {
      const rel = relative(repoRoot, file);
      const lines = linesByFile.get(file) ?? [];
      for (const [lineIndex, line] of lines.entries()) {
        for (const fragment of commandFragments(line)) {
          const parts = fragment.split(/\s+/).map(cleanToken).filter(Boolean);
          const sdIndex = parts.indexOf("sd");
          const command = parts[sdIndex + 1];
          if (globalFlags.has(command)) {
            continue;
          }
          if (!command || isNegativeReference(line)) {
            continue;
          }
          if (!topLevelCommands.has(command)) {
            failures.push(`${rel}:${lineIndex + 1}: unknown command in \`${fragment}\``);
            continue;
          }

          const spec = pathSpecFor(parts.slice(sdIndex + 1));
          assert.ok(spec, `registered command path missing for ${command}`);
          // Matrix v5: public argv is single-letter only. Long --name tokens are
          // never legal on the sd surface, even when a doc is otherwise well formed.
          const publicLongFlags = [...fragment.matchAll(/(?<!\w)--(?!__)[A-Za-z][\w-]*/g)].map((match) => match[0]);
          if (publicLongFlags.length > 0) {
            failures.push(`${rel}:${lineIndex + 1}: matrix v5 forbids public long flag(s) ${publicLongFlags.join(", ")} in \`${fragment}\``);
            continue;
          }
          const flags = new Set([...spec.input.flags.map((flag) => flag.name), ...globalFlags]);
          const unknownFlags = [...fragment.matchAll(/(?<!\w)-[A-Za-z](?![A-Za-z0-9])/g)]
            .map((match) => match[0])
            .filter((flag) => !flags.has(flag));
          if (unknownFlags.length > 0) {
            failures.push(`${rel}:${lineIndex + 1}: unknown option(s) ${unknownFlags.join(", ")} for ${commandPaths.includes(spec.path.join(" ")) ? `sd ${spec.path.join(" ")}` : command}`);
          }
        }
      }
    }

    assert.deepEqual(failures, []);
  });

  it("documents every registry command that is marked as documented", () => {
    const documentedCommands = new Set<string>();

    for (const file of files) {
      const lines = linesByFile.get(file) ?? [];
      for (const line of lines) {
        for (const fragment of commandFragments(line)) {
          const parts = fragment.split(/\s+/).map(cleanToken).filter(Boolean);
          const sdIndex = parts.indexOf("sd");
          const command = parts[sdIndex + 1];
          if (globalFlags.has(command)) {
            continue;
          }
          if (!command || isNegativeReference(line)) {
            continue;
          }
          if (topLevelCommands.has(command)) {
            documentedCommands.add(command);
          }
        }
      }
    }

    const missing = commandSpecs
      .filter((spec) => spec.path.length === 1 && ((/* SAFETY: asserted as { output?: { documented?: boolean } }. */ spec as { output?: { documented?: boolean } }).output?.documented ?? true) !== false)
      .map((spec) => spec.path.join(" "))
      .filter((path) => !documentedCommands.has(path));

    assert.deepEqual(missing, [], `registry commands missing from docs: ${missing.join(", ")}`);
  });
});

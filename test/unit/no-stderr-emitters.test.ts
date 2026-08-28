import { strict as assert } from "node:assert";
import { promises as fs } from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";

type DirectEmitterKind = "process.stderr.write" | "console.log" | "console.error" | "console.warn";

const expectedStderrEmitterCounts: Array<[string, number]> = [
  ["src/commands/opened.ts", 1],
  ["src/commands/submit.ts", 1],
  ["src/commands/vdiff.ts", 1],
  ["src/context.ts", 1],
  ["src/git/indexRefresh.ts", 2],
  ["src/platform/host.ts", 1],
  ["src/reconcile/autoDiscovery.ts", 1],
  ["src/workspace/pending.ts", 1],
];

const emitterPatterns = {
  "process.stderr.write": /\bprocess\.stderr\.write\s*\(/g,
  "console.log": /\bconsole\.log\s*\(/g,
  "console.error": /\bconsole\.error\s*\(/g,
  "console.warn": /\bconsole\.warn\s*\(/g,
};

type EmitterCountsByFile = Map<string, Partial<Record<DirectEmitterKind, number>>>;

async function collectDirectEmitters(rootDir: string): Promise<EmitterCountsByFile> {
  const emitters: EmitterCountsByFile = new Map();
  const stack = [rootDir];

  while (stack.length > 0) {
    const currentDir = stack.pop();
    if (!currentDir) {
      break;
    }

    const entries = await fs.readdir(currentDir, { withFileTypes: true });
    for (const entry of entries) {
      const fullPath = path.join(currentDir, entry.name);
      if (entry.isDirectory()) {
        if (entry.name === "node_modules" || entry.name === "dist") {
          continue;
        }
        stack.push(fullPath);
        continue;
      }

      if (!entry.isFile() || !entry.name.endsWith(".ts")) {
        continue;
      }

      const relativePath = path.relative(process.cwd(), fullPath).split(path.sep).join("/");
      const source = await fs.readFile(fullPath, "utf8");
      for (const [kind, pattern] of /* SAFETY: asserted as Array<[DirectEmitterKind, RegExp]>. */ Object.entries(emitterPatterns) as Array<[DirectEmitterKind, RegExp]>) {
        const count = [...source.matchAll(pattern)].length;
        if (count > 0) {
          const counts = emitters.get(relativePath) ?? {};
          counts[kind] = count;
          emitters.set(relativePath, counts);
        }
      }
    }
  }

  return emitters;
}

function countsForKind(emitters: EmitterCountsByFile, kind: DirectEmitterKind): Array<[string, number]> {
  return [...emitters.entries()]
    .flatMap(([filePath, counts]) => {
      const count = counts[kind];
      return count === undefined ? [] : (/* SAFETY: asserted as Array<[string, number]>. */ [[filePath, count]] as Array<[string, number]>);
    })
    .sort(([a], [b]) => a.localeCompare(b));
}

function consoleEmitterCounts(emitters: EmitterCountsByFile): Array<[string, DirectEmitterKind, number]> {
  return [...emitters.entries()]
    .flatMap(([filePath, counts]) =>
      (/* SAFETY: asserted as DirectEmitterKind[]. */ ["console.log", "console.error", "console.warn"] as DirectEmitterKind[])
        .flatMap((kind) => {
          const count = counts[kind];
          return count === undefined ? [] : (/* SAFETY: asserted as Array<[string, DirectEmitterKind, number]>. */ [[filePath, kind, count]] as Array<[string, DirectEmitterKind, number]>);
        }),
    )
    .sort(([aPath, aKind], [bPath, bKind]) => aPath.localeCompare(bPath) || aKind.localeCompare(bKind));
}

describe("stderr emitter inventory", () => {
  it("keeps direct stderr writes on the exact migration allowlist", async () => {
    const srcRoot = path.join(process.cwd(), "src");
    const discoveredEmitters = await collectDirectEmitters(srcRoot);

    assert.deepStrictEqual(
      countsForKind(discoveredEmitters, "process.stderr.write"),
      expectedStderrEmitterCounts,
      "Direct stderr writes must stay on the exact migration list. Update docs/OUTPUT.md when this list shrinks.",
    );
  });

  it("rejects direct console output in production code", async () => {
    const srcRoot = path.join(process.cwd(), "src");
    const discoveredEmitters = await collectDirectEmitters(srcRoot);

    assert.deepStrictEqual(consoleEmitterCounts(discoveredEmitters), []);
  });
});

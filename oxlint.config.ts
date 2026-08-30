import { defineConfig } from "oxlint";

const syntaxBans = {
  "soda-bans/no-realpath-native": "error",
  "soda-bans/no-realpath-sync": "error",
  "soda-bans/no-process-stderr-write": "error",
  "soda-bans/no-console-output": "error",
} as const;

const coreLint = {
  curly: ["error", "all"],
  "no-unused-vars": ["error", { argsIgnorePattern: "^_" }],
  // Measured 2026-08-28: max 106 on src/vdiff/server.ts createServer callback, 91 on buildDiffResultSet.
  // Ceiling 80 after those two splits. hunk#861 used 80 as a ratchet, not a copy of their max.
  complexity: ["error", { max: 80 }],
} as const;

const antiSlopError = {
  "anti-slop/no-chained-type-assertions": "error",
  "anti-slop/no-conditional-empty-object-spread": "error",
  "anti-slop/no-known-value-widening": "error",
  "anti-slop/no-module-mocking": "error",
  "anti-slop/no-object-parameters": "error",
  "anti-slop/no-reflect-apply": "error",
  "anti-slop/no-reflect-get": "error",
  "anti-slop/no-runtime-typeof": "error",
  "anti-slop/no-shape-in-symbol-names": "error",
  "anti-slop/no-unknown-parameters": "error",
  "anti-slop/no-unknown-returns": "error",
  "anti-slop/no-unknown-type-aliases": "error",
  "anti-slop/no-unsafe-dictionary-type": "error",
  "anti-slop/no-widen-then-assert": "error",
  "anti-slop/require-safety-comment-for-type-assertion": "error",
} as const;

export default defineConfig({
  // Default correctness stays off. Architecture bans live in the soda-bans JS plugin.
  ignorePatterns: ["dist", "node_modules", "tools/oxlint"],
  categories: {
    correctness: "off",
    nursery: "off",
    pedantic: "off",
    perf: "off",
    restriction: "off",
    style: "off",
    suspicious: "off",
  },
  jsPlugins: [
    "./tools/oxlint/soda-bans/index.ts",
    "./tools/oxlint/soda-anti-slop/index.ts",
    { name: "anti-slop", specifier: "./tools/oxlint/anti-slop/index.ts" },
  ],
  rules: {
    ...coreLint,
    ...antiSlopError,
  },
  overrides: [
    {
      files: ["src/**/*.ts", "fixtures/soda-bans/src/**/*.ts"],
      rules: syntaxBans,
    },
    {
      files: [
        "src/commands/opened.ts",
        "src/commands/submit.ts",
        "src/commands/vdiff.ts",
        "src/context.ts",
        "src/git/indexRefresh.ts",
        "src/platform/host.ts",
        "src/reconcile/autoDiscovery.ts",
        "src/workspace/pending.ts",
      ],
      rules: {
        "soda-bans/no-realpath-native": "error",
        "soda-bans/no-realpath-sync": "error",
        "soda-bans/no-console-output": "error",
        "soda-bans/no-process-stderr-write": "off",
      },
    },
    {
      files: ["src/cli-routes/**/*.ts", "fixtures/soda-bans/src/cli-routes/**/*.ts"],
      rules: {
        "soda-bans/no-static-command-imports": "error",
      },
    },
    {
      files: ["src/review/**/*.ts", "fixtures/soda-bans/src/review/**/*.ts"],
      rules: {
        "soda-bans/no-review-renderer-imports": "error",
      },
    },
    {
      files: ["test/**/*.ts", "fixtures/soda-anti-slop/**/*.ts"],
      rules: {
        "soda-anti-slop/no-mock-call-order": "error",
        "soda-anti-slop/no-private-test-import": "error",
        "soda-anti-slop/no-vacuous-throws": "error",
      },
    },
    {
      files: ["src/domain/runtime-type.ts", "scripts/runtime-type.mjs", "test/support/runtime-type.mjs"],
      rules: {
        "anti-slop/no-runtime-typeof": "off",
      },
    },
    {
      files: ["src/workspace/repoIdentity.ts"],
      rules: {
        "soda-bans/no-realpath-native": "off",
        "soda-bans/no-realpath-sync": "off",
        "soda-bans/no-process-stderr-write": "off",
        "soda-bans/no-console-output": "off",
      },
    },
  ],
});

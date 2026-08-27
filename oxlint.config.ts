import { defineConfig } from "oxlint";

const syntaxBans = {
  "soda-bans/no-realpath-native": "error",
  "soda-bans/no-realpath-sync": "error",
  "soda-bans/no-process-stderr-write": "error",
  "soda-bans/no-console-output": "error",
} as const;

const antiSlopWarn = {
  "anti-slop/no-chained-type-assertions": "warn",
  "anti-slop/no-conditional-empty-object-spread": "warn",
  "anti-slop/no-known-value-widening": "warn",
  "anti-slop/no-module-mocking": "warn",
  "anti-slop/no-object-parameters": "warn",
  "anti-slop/no-reflect-apply": "warn",
  "anti-slop/no-reflect-get": "warn",
  "anti-slop/no-runtime-typeof": "warn",
  "anti-slop/no-shape-in-symbol-names": "warn",
  "anti-slop/no-unknown-parameters": "warn",
  "anti-slop/no-unknown-returns": "warn",
  "anti-slop/no-unknown-type-aliases": "warn",
  "anti-slop/no-unsafe-dictionary-type": "warn",
  "anti-slop/no-widen-then-assert": "warn",
  "anti-slop/require-safety-comment-for-type-assertion": "warn",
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
    { name: "anti-slop", specifier: "./tools/oxlint/anti-slop/index.ts" },
  ],
  rules: antiSlopWarn,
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

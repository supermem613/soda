import { defineConfig } from "oxlint";

const syntaxBans = {
  "soda-bans/no-realpath-native": "error",
  "soda-bans/no-realpath-sync": "error",
  "soda-bans/no-process-stderr-write": "error",
  "soda-bans/no-console-output": "error",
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
  jsPlugins: ["./tools/oxlint/soda-bans/index.ts"],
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

import eslint from "@eslint/js";
import tseslint from "typescript-eslint";
import globals from "globals";

const repoIdentityRestrictions = [
  {
    selector: "MemberExpression[object.property.name='realpathSync'][property.name='native']",
    message: "fs.realpathSync.native is unreachable through the hostFs proxy and silently degrades to a raw path. Use repoIdentity() from src/workspace/repoIdentity.ts for repo identity.",
  },
  {
    selector: "CallExpression[callee.property.name='realpathSync']",
    message: "Do not canonicalize paths with realpathSync for identity. Use repoIdentity() from src/workspace/repoIdentity.ts, which is path-spelling independent.",
  },
];

const directProcessOutputRestrictions = [
  {
    selector: "CallExpression[callee.object.object.name='process'][callee.object.property.name='stderr'][callee.property.name='write']",
    message: "Do not add direct process.stderr.write calls. Route text output through the platform host or migrate the existing emitter under docs/OUTPUT.md.",
  },
];

const consoleOutputRestrictions = [
  {
    selector: "CallExpression[callee.object.name='console'][callee.property.name=/^(log|error|warn)$/]",
    message: "Do not use console output in production code. Return JSON envelopes or route sanctioned help text through the host.",
  },
];

export default tseslint.config(
  eslint.configs.recommended,
  ...tseslint.configs.recommended,
  {
    languageOptions: {
      globals: { ...globals.node },
    },
    rules: {
      "@typescript-eslint/no-unused-vars": ["error", { argsIgnorePattern: "^_" }],
      "curly": ["error", "all"],
      "brace-style": ["error", "1tbs", { allowSingleLine: false }],
      "indent": ["error", 2, { SwitchCase: 1 }],
    },
  },
  {
    // Route modules must load each command lazily. A static import of a command
    // module makes every command in the route load all siblings plus the chunk
    // and merge engines, taxing startup. sd status runs on every shell prompt
    // and must stay lean and local. Load commands with a dynamic import inside
    // lazyAction instead. See src/cli/route-runner.ts and
    // test/component/route-laziness.test.ts.
    files: ["src/cli-routes/**/*.ts"],
    rules: {
      "no-restricted-imports": ["error", {
        patterns: [{
          group: ["../commands/*", "**/commands/*"],
          message: "Route modules must not statically import command modules. Load them with a dynamic import inside lazyAction so sd status and other commands stay lean. See src/cli/route-runner.ts.",
        }],
      }],
    },
  },
  {
    // New production output paths must go through a reviewed formatter or host seam.
    files: ["src/**/*.ts"],
    rules: {
      "no-restricted-syntax": ["error", ...repoIdentityRestrictions, ...directProcessOutputRestrictions, ...consoleOutputRestrictions],
    },
  },
  {
    // Renderer-neutral review modules must not depend on renderer or lifecycle
    // implementations. Keep those dependencies behind command-owned adapters.
    files: ["src/review/**/*.ts"],
    rules: {
      "no-restricted-imports": ["error", {
        patterns: [{
          group: [
            "../vdiff/html.js",
            "../vdiff/server.js",
            "../vdiff/window.js",
            "../vdiff/profile.js",
            "../vdiff/session.js",
          ],
          message: "Renderer-neutral review modules must not import browser or process-lifecycle modules.",
        }],
      }],
    },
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
      "no-restricted-syntax": ["error", ...repoIdentityRestrictions, ...consoleOutputRestrictions],
    },
  },
  {
    // The identity primitive is the one place allowed to touch realpathSync,
    // and only for the unborn-repo fallback.
    files: ["src/workspace/repoIdentity.ts"],
    rules: {
      "no-restricted-syntax": "off",
    },
  },
  {
    ignores: ["dist/", "node_modules/"],
  },
);

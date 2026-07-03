import eslint from "@eslint/js";
import tseslint from "typescript-eslint";
import globals from "globals";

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
    // test/e2e/scenarios/route-laziness.test.ts.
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
    // Repo identity must never be derived from raw path comparison or
    // fs.realpathSync. The .native variant is unreachable through the hostFs
    // proxy (the proxy binds functions and drops .native), so it silently
    // degrades to a non-canonical raw path and false-negatives identity on the
    // CI runner. All repo-identity work goes through src/workspace/repoIdentity.ts.
    files: ["src/**/*.ts"],
    rules: {
      "no-restricted-syntax": ["error",
        {
          selector: "MemberExpression[object.property.name='realpathSync'][property.name='native']",
          message: "fs.realpathSync.native is unreachable through the hostFs proxy and silently degrades to a raw path. Use repoIdentity() from src/workspace/repoIdentity.ts for repo identity.",
        },
        {
          selector: "CallExpression[callee.property.name='realpathSync']",
          message: "Do not canonicalize paths with realpathSync for identity. Use repoIdentity() from src/workspace/repoIdentity.ts, which is path-spelling independent.",
        },
      ],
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

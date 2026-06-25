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
    ignores: ["dist/", "node_modules/"],
  },
);

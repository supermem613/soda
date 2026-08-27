import { definePlugin, defineRule } from "@oxlint/plugins";

const REALPATH_NATIVE_MESSAGE =
  "fs.realpathSync.native is unreachable through the hostFs proxy and silently degrades to a raw path. Use repoIdentity() from src/workspace/repoIdentity.ts for repo identity.";
const REALPATH_SYNC_MESSAGE =
  "Do not canonicalize paths with realpathSync for identity. Use repoIdentity() from src/workspace/repoIdentity.ts, which is path-spelling independent.";
const STDERR_WRITE_MESSAGE =
  "Do not add direct process.stderr.write calls. Route text output through the platform host or migrate the existing emitter under docs/OUTPUT.md.";
const CONSOLE_MESSAGE =
  "Do not use console output in production code. Return JSON envelopes or route sanctioned help text through the host.";
const COMMAND_IMPORT_MESSAGE =
  "Route modules must not statically import command modules. Load them with a dynamic import inside lazyAction so sd status and other commands stay lean. See src/cli/route-runner.ts.";
const REVIEW_IMPORT_MESSAGE =
  "Renderer-neutral review modules must not import browser or process-lifecycle modules.";

const REVIEW_IMPORTS = new Set([
  "../vdiff/html.js",
  "../vdiff/server.js",
  "../vdiff/window.js",
  "../vdiff/profile.js",
  "../vdiff/session.js",
]);

function identName(node: unknown): string | undefined {
  if (node && typeof node === "object" && "type" in node && node.type === "Identifier" && "name" in node) {
    return String(node.name);
  }
  return undefined;
}

function memberPropertyName(node: unknown): string | undefined {
  if (!node || typeof node !== "object" || !("type" in node) || node.type !== "MemberExpression") {
    return undefined;
  }
  const member = node as { computed?: boolean; property?: unknown };
  if (member.computed) {
    return undefined;
  }
  return identName(member.property);
}

function importSource(node: { source?: { value?: unknown } }): string | undefined {
  return typeof node.source?.value === "string" ? node.source.value : undefined;
}

const noRealpathNative = defineRule({
  create(context) {
    return {
      MemberExpression(node) {
        if (memberPropertyName(node) !== "native") {
          return;
        }
        const object = (node as { object?: unknown }).object;
        if (memberPropertyName(object) === "realpathSync") {
          context.report({ node, message: REALPATH_NATIVE_MESSAGE });
        }
      },
    };
  },
});

const noRealpathSync = defineRule({
  create(context) {
    return {
      CallExpression(node) {
        const callee = (node as { callee?: unknown }).callee;
        if (memberPropertyName(callee) === "realpathSync") {
          context.report({ node, message: REALPATH_SYNC_MESSAGE });
        }
      },
    };
  },
});

const noProcessStderrWrite = defineRule({
  create(context) {
    return {
      CallExpression(node) {
        const callee = (node as { callee?: unknown }).callee;
        if (memberPropertyName(callee) !== "write") {
          return;
        }
        const object = callee && typeof callee === "object" ? (callee as { object?: unknown }).object : undefined;
        if (memberPropertyName(object) !== "stderr") {
          return;
        }
        const processObject = object && typeof object === "object" ? (object as { object?: unknown }).object : undefined;
        if (identName(processObject) === "process") {
          context.report({ node, message: STDERR_WRITE_MESSAGE });
        }
      },
    };
  },
});

const noConsoleOutput = defineRule({
  create(context) {
    return {
      CallExpression(node) {
        const callee = (node as { callee?: unknown }).callee;
        const method = memberPropertyName(callee);
        if (method !== "log" && method !== "error" && method !== "warn") {
          return;
        }
        const object = callee && typeof callee === "object" ? (callee as { object?: unknown }).object : undefined;
        if (identName(object) === "console") {
          context.report({ node, message: CONSOLE_MESSAGE });
        }
      },
    };
  },
});

const noStaticCommandImports = defineRule({
  create(context) {
    return {
      ImportDeclaration(node) {
        const source = importSource(node);
        if (source === undefined) {
          return;
        }
        if (source.startsWith("../commands/") || source.includes("/commands/")) {
          context.report({ node, message: COMMAND_IMPORT_MESSAGE });
        }
      },
    };
  },
});

const noReviewRendererImports = defineRule({
  create(context) {
    return {
      ImportDeclaration(node) {
        const source = importSource(node);
        if (source !== undefined && REVIEW_IMPORTS.has(source)) {
          context.report({ node, message: REVIEW_IMPORT_MESSAGE });
        }
      },
    };
  },
});

export default definePlugin({
  meta: { name: "soda-bans" },
  rules: {
    "no-realpath-native": noRealpathNative,
    "no-realpath-sync": noRealpathSync,
    "no-process-stderr-write": noProcessStderrWrite,
    "no-console-output": noConsoleOutput,
    "no-static-command-imports": noStaticCommandImports,
    "no-review-renderer-imports": noReviewRendererImports,
  },
});

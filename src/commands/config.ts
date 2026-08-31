import { fs } from "../platform/hostFs.js";

import { buildContext, type SdContext } from "../context.js";
import { ResultSet } from "../domain/ResultSet.js";
import { productionHost } from "../platform/host.js";
import { SodaError } from "../errors.js";
import { formatErrorJson, formatResult } from "../formatters/index.js";
import {
  ConfigResolver,
  parseConfigKey,
  type RepoDefaultApplyRecord,
  type RepoDefaultConfigRecord,
} from "../config/resolver.js";
import type { ConfigEntry, ConfigScope } from "../config/schema.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { beginBlackboxCapture, writeBlackboxEnd } from "../runtime.js";

interface ConfigOptions {
  profile?: boolean;
  user?: boolean;
  workspace?: boolean;
  repo?: boolean;
  showOrigin?: boolean;
  dryRun?: boolean;
}

export function registerConfig(globals: SdGlobalOpts) {
  return async (op: string | undefined, args: string[], opts: ConfigOptions) => {
    const capture = beginBlackboxCapture("config", globals);
    globals.journalEventId = capture?.eventId;
    const io = globals.host ?? productionHost;
    try {
      const rs = await runConfig(globals, op, args, opts);
      const out = formatResult(rs);
      io.out(out);
      writeBlackboxEnd(capture, { status: "ok", exitCode: 0, outputPreview: out });
    } catch (err) {
      if (err instanceof SodaError) {
        io.out(formatErrorJson("config", err));
        writeBlackboxEnd(capture, { status: "error", exitCode: err.exitCode, errorMessage: err.message });
        io.exit(err.exitCode);
      }
      const msg = err instanceof Error ? err.message : String(err);
      io.err(`soda: internal error: ${msg}\n`);
      writeBlackboxEnd(capture, { status: "error", exitCode: 2, errorMessage: msg });
      io.exit(2);
    }
  };
}

async function runConfig(
  globals: SdGlobalOpts,
  op: string | undefined,
  args: string[],
  opts: ConfigOptions,
): Promise<ResultSet> {
  const command = op ?? "list";
  const scope = selectedScope(opts);
  const repoDefaultsSubcommand = command === "repo-defaults" ? args[0] ?? "list" : "";
  const needsWorkspace =
    command === "migrate" ||
    repoDefaultsSubcommand === "apply" ||
    scope === "workspace" ||
    (scope === null && command !== "path");
  const ctx = needsWorkspace ? await buildContext({ cwd: process.cwd(), globals }) : null;
  const homeDir = (globals.host ?? productionHost).homeDir();
  const resolver = makeResolver(ctx, homeDir);

  switch (command) {
    case "repo-defaults":
      return configRepoDefaults(resolver, scope, args, opts.dryRun === true, ctx);
    case "get":
      return configGet(resolver, scope, args, opts.showOrigin === true);
    case "set":
      return configSet(resolver, scope ?? "workspace", args);
    case "unset":
      return configUnset(resolver, scope ?? "workspace", args);
    case "list":
      return configList(resolver, scope, opts.showOrigin === true);
    case "path":
      return configPath(resolver, scope, ctx);
    case "migrate":
      return configMigrate(resolver, scope ?? "workspace", args);
    default:
      throw new SodaError({
        sdMessage: `soda: unknown config operation "${command}".`,
        hint: "Use one of: get, set, unset, list, path, migrate, repo-defaults.",
      });
  }
}

function makeResolver(ctx: SdContext | null, homeDir: string): ConfigResolver {
  type OptionsValueContract = { homeDir: string; repoRoot?: string; workspaceDir?: string };
const options: OptionsValueContract = { homeDir };
  if (ctx) {
    options.repoRoot = ctx.repoRoot;
    options.workspaceDir = ctx.workspaceDir;
  }
  return new ConfigResolver(options);
}

function selectedScope(opts: ConfigOptions): ConfigScope | null {
  const profile = opts.profile === true || opts.user === true;
  const workspace = opts.workspace === true || opts.repo === true;
  if (profile && workspace) {
    throw new SodaError({ sdMessage: "soda: choose only one config scope." });
  }
  if (profile) {
    return "profile";
  }
  if (workspace) {
    return "workspace";
  }
  return null;
}

function configGet(
  resolver: ConfigResolver,
  scope: ConfigScope | null,
  args: string[],
  showOrigin: boolean,
): ResultSet {
  if (args.length !== 1) {
    throw new SodaError({ sdMessage: "Usage: config get <key> [-p|-e] [-g]" });
  }
  const key = parseConfigKey(args[0]);
  const entry = scope ? resolver.getScope(scope, key) : resolver.resolve(key);
  if (!entry) {
    throw new SodaError({ sdMessage: `soda: config key ${key} is not set.` });
  }
  return entriesResult([entry], showOrigin);
}

async function configSet(resolver: ConfigResolver, scope: ConfigScope, args: string[]): Promise<ResultSet> {
  if (args.length !== 2) {
    throw new SodaError({ sdMessage: "Usage: config set <key> <value> [-p|-e]" });
  }
  const entry = await resolver.set(scope, parseConfigKey(args[0]), args[1]);
  return entriesResult([entry], true);
}

async function configRepoDefaults(
  resolver: ConfigResolver,
  scope: ConfigScope | null,
  args: string[],
  dryRun: boolean,
  ctx: SdContext | null,
): Promise<ResultSet> {
  const subcommand = args[0] ?? "list";
  if (subcommand !== "apply" && scope !== "profile") {
    throw new SodaError({
      sdMessage: "soda: repo defaults are stored in profile config.",
      hint: "Use -p with `sd config repo-defaults`.",
    });
  }
  switch (subcommand) {
    case "list":
      if (args.length !== 1) {
        throw new SodaError({ sdMessage: "Usage: config repo-defaults list -p" });
      }
      return repoDefaultsResult(resolver.listRepoDefaults());
    case "set":
      if (args.length !== 4) {
        throw new SodaError({ sdMessage: "Usage: config repo-defaults set -p <match> <key> <value>" });
      }
      return repoDefaultsResult([await resolver.setRepoDefault(args[1], args[2], args[3])]);
    case "unset":
      if (args.length !== 3) {
        throw new SodaError({ sdMessage: "Usage: config repo-defaults unset -p <match> <key>" });
      }
      return repoDefaultsResult([await resolver.unsetRepoDefault(args[1], args[2])]);
    case "remove":
      if (args.length !== 2) {
        throw new SodaError({ sdMessage: "Usage: config repo-defaults remove -p <match>" });
      }
      return repoDefaultsActionResult([await resolver.removeRepoDefault(args[1])]);
    case "apply":
      if (args.length !== 1) {
        throw new SodaError({ sdMessage: "Usage: config repo-defaults apply [-n]" });
      }
      return repoDefaultsApplyResult(await resolver.applyRepoDefaults(ctx?.meta.originUrl ?? null, dryRun));
    default:
      throw new SodaError({
        sdMessage: `soda: unknown repo-defaults operation "${subcommand}".`,
        hint: "Use one of: list, set, unset, remove, apply.",
      });
  }
}

async function configUnset(resolver: ConfigResolver, scope: ConfigScope, args: string[]): Promise<ResultSet> {
  if (args.length !== 1) {
    throw new SodaError({ sdMessage: "Usage: config unset <key> [-p|-e]" });
  }
  const key = parseConfigKey(args[0]);
  await resolver.unset(scope, key);
  const rs = new ResultSet("config");
  rs.addRecord([
    { tag: "key", value: key },
    { tag: "scope", value: scope },
    { tag: "sourcePath", value: resolver.pathFor(scope) },
    { tag: "action", value: "unset" },
  ]);
  return rs;
}

function configList(resolver: ConfigResolver, scope: ConfigScope | null, showOrigin: boolean): ResultSet {
  const entries = scope ? resolver.listScope(scope) : resolver.listEffective();
  return entriesResult(entries, showOrigin);
}

function configPath(resolver: ConfigResolver, scope: ConfigScope | null, ctx: SdContext | null): ResultSet {
  const scopes: ConfigScope[] = scope ? [scope] : ctx ? ["profile", "workspace"] : ["profile"];
  const rs = new ResultSet("config");
  for (const s of scopes) {
    const p = resolver.pathFor(s);
    rs.addRecord([
      { tag: "scope", value: s },
      { tag: "path", value: p },
      { tag: "exists", value: fs.existsSync(p) },
    ]);
  }
  return rs;
}

async function configMigrate(resolver: ConfigResolver, scope: ConfigScope, args: string[]): Promise<ResultSet> {
  if (args.length !== 0) {
    throw new SodaError({ sdMessage: "Usage: config migrate [-p|-e]" });
  }
  const migrated = await resolver.migrateGit(scope);
  const rs = entriesResult(migrated, true);
  if (rs.records.length === 0) {
    rs.addRecord([
      { tag: "scope", value: scope },
      { tag: "action", value: "migrate" },
      { tag: "migrated", value: 0 },
    ]);
  }
  return rs;
}

function entriesResult(entries: ConfigEntry[], showOrigin: boolean): ResultSet {
  const rs = new ResultSet("config");
  for (const entry of entries) {
    const fields = [
      { tag: "key", value: entry.key },
      { tag: "value", value: entry.value },
    ];
    if (showOrigin) {
      fields.push(
        { tag: "scope", value: entry.scope },
        { tag: "sourceType", value: entry.sourceType },
        { tag: "sourcePath", value: entry.sourcePath },
      );
    }
    rs.addRecord(fields);
  }
  return rs;
}

function repoDefaultsResult(entries: RepoDefaultConfigRecord[]): ResultSet {
  const rs = new ResultSet("config");
  for (const entry of entries) {
    rs.addRecord([
      { tag: "match", value: entry.match },
      { tag: "key", value: entry.key },
      { tag: "value", value: entry.value },
      { tag: "scope", value: entry.scope },
      { tag: "sourcePath", value: entry.sourcePath },
    ]);
  }
  return rs;
}

function repoDefaultsActionResult(entries: Array<{ match: string; action: string; scope: string; sourcePath: string }>): ResultSet {
  const rs = new ResultSet("config");
  for (const entry of entries) {
    rs.addRecord([
      { tag: "match", value: entry.match },
      { tag: "action", value: entry.action },
      { tag: "scope", value: entry.scope },
      { tag: "sourcePath", value: entry.sourcePath },
    ]);
  }
  return rs;
}

function repoDefaultsApplyResult(entries: RepoDefaultApplyRecord[]): ResultSet {
  const rs = new ResultSet("config");
  for (const entry of entries) {
    rs.addRecord([
      { tag: "match", value: entry.match },
      { tag: "key", value: entry.key },
      { tag: "value", value: entry.value },
      { tag: "action", value: entry.action },
      { tag: "scope", value: entry.scope },
      { tag: "sourcePath", value: entry.sourcePath },
    ]);
  }
  return rs;
}

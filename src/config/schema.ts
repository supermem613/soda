import type { JsonObject } from "../domain/json.js";
import { isObjectOrNull, isRuntimeString } from "../domain/runtime-type.js";
export const CONFIG_VERSION = 1;

export const CHECKOUT_WORKERS_CONFIG_KEY = "checkout.workers";
export const CHECKOUT_THRESHOLD_FOR_PARALLELISM_CONFIG_KEY = "checkout.thresholdForParallelism";
export const CHECKOUT_WORKERS_DEFAULT = 4;
export const CHECKOUT_THRESHOLD_FOR_PARALLELISM_DEFAULT = 1;

export const CONFIG_KEYS = [
  "user.name",
  "user.email",
  "pack.client",
  "grits.enabled",
  "sidequest.enabled",
  "sidequest.root",
  "sidequest.setup",
  "sidequest.sparse",
  "sidequest.finishCheck",
  "journal.ringMaxBytes",
  "journal.segmentMaxBytes",
  "journal.outputPreviewCapBytes",
  "journal.undo.maxEntries",
  "journal.undo.maxBytes",
  "journal.undo.minEntries",
  "lifecycleHooks.enabled",
] as const;

export type ConfigKey = typeof CONFIG_KEYS[number];
export const REPO_DEFAULT_CONFIG_KEYS = ["sidequest.root", "sidequest.setup", "sidequest.sparse"] as const;
export type RepoDefaultConfigKey = typeof REPO_DEFAULT_CONFIG_KEYS[number];
export type ConfigScope = "profile" | "workspace";
export type ConfigSourceType = ConfigScope | "git" | "default" | "cli";

export interface RepoDefaultConfigEntry {
  match: string;
  values: Partial<Record<RepoDefaultConfigKey, string>>;
}

export interface SodaConfigFile {
  version: 1;
  repoDefaults?: RepoDefaultConfigEntry[];
  user?: {
    name?: string;
    email?: string;
  };
  pack?: {
    client?: string;
  };
  grits?: {
    enabled?: string;
  };
  sidequest?: {
    enabled?: string;
    root?: string;
    setup?: string;
    sparse?: string;
    finishCheck?: string;
  };
  journal?: {
    ringMaxBytes?: string;
    segmentMaxBytes?: string;
    outputPreviewCapBytes?: string;
    undo?: {
      maxEntries?: string;
      maxBytes?: string;
      minEntries?: string;
    };
  };
  lifecycleHooks?: {
    enabled?: string;
  };
}

export interface ConfigEntry {
  key: ConfigKey;
  value: string;
  sourceType: ConfigSourceType;
  sourcePath: string;
  scope: ConfigSourceType;
}

export const CONFIG_DEFAULTS = {
  "user.name": "soda",
  "pack.client": "SODA-CLIENT",
  "grits.enabled": "false",
  "sidequest.enabled": "true",
  "sidequest.setup": "auto",
  "lifecycleHooks.enabled": "true",
} as const satisfies Partial<Record<ConfigKey, string>>;

export function isConfigKey(key: string): key is ConfigKey {
  return (/* SAFETY: asserted as readonly string[]. */ CONFIG_KEYS as readonly string[]).includes(key);
}

export function isRepoDefaultConfigKey(key: string): key is RepoDefaultConfigKey {
  return (/* SAFETY: asserted as readonly string[]. */ REPO_DEFAULT_CONFIG_KEYS as readonly string[]).includes(key);
}

export function emptyConfig(): SodaConfigFile {
  return { version: CONFIG_VERSION };
}

export function configValue(config: SodaConfigFile, key: ConfigKey): string | undefined {
  switch (key) {
    case "user.name":
      return config.user?.name;
    case "user.email":
      return config.user?.email;
    case "pack.client":
      return config.pack?.client;
    case "grits.enabled":
      return config.grits?.enabled;
    case "sidequest.enabled":
      return config.sidequest?.enabled;
    case "sidequest.root":
      return config.sidequest?.root;
    case "sidequest.setup":
      return config.sidequest?.setup;
    case "sidequest.sparse":
      return config.sidequest?.sparse;
    case "sidequest.finishCheck":
      return config.sidequest?.finishCheck;
    case "journal.ringMaxBytes":
      return config.journal?.ringMaxBytes;
    case "journal.segmentMaxBytes":
      return config.journal?.segmentMaxBytes;
    case "journal.outputPreviewCapBytes":
      return config.journal?.outputPreviewCapBytes;
    case "journal.undo.maxEntries":
      return config.journal?.undo?.maxEntries;
    case "journal.undo.maxBytes":
      return config.journal?.undo?.maxBytes;
    case "journal.undo.minEntries":
      return config.journal?.undo?.minEntries;
    case "lifecycleHooks.enabled":
      return config.lifecycleHooks?.enabled;
  }
}

export function setConfigValue(config: SodaConfigFile, key: ConfigKey, value: string): SodaConfigFile {
  const next = cloneConfig(config);
  switch (key) {
    case "user.name":
      next.user = { ...(next.user ?? {}), name: value };
      break;
    case "user.email":
      next.user = { ...(next.user ?? {}), email: value };
      break;
    case "pack.client":
      next.pack = { ...(next.pack ?? {}), client: value };
      break;
    case "grits.enabled":
      next.grits = { ...(next.grits ?? {}), enabled: value };
      break;
    case "sidequest.enabled":
      next.sidequest = { ...(next.sidequest ?? {}), enabled: value };
      break;
    case "sidequest.root":
      next.sidequest = { ...(next.sidequest ?? {}), root: value };
      break;
    case "sidequest.setup":
      next.sidequest = { ...(next.sidequest ?? {}), setup: value };
      break;
    case "sidequest.sparse":
      next.sidequest = { ...(next.sidequest ?? {}), sparse: value };
      break;
    case "sidequest.finishCheck":
      next.sidequest = { ...(next.sidequest ?? {}), finishCheck: value };
      break;
    case "journal.ringMaxBytes":
      next.journal = { ...(next.journal ?? {}), ringMaxBytes: value };
      break;
    case "journal.segmentMaxBytes":
      next.journal = { ...(next.journal ?? {}), segmentMaxBytes: value };
      break;
    case "journal.outputPreviewCapBytes":
      next.journal = { ...(next.journal ?? {}), outputPreviewCapBytes: value };
      break;
    case "journal.undo.maxEntries":
      next.journal = {
        ...(next.journal ?? {}),
        undo: { ...(next.journal?.undo ?? {}), maxEntries: value },
      };
      break;
    case "journal.undo.maxBytes":
      next.journal = {
        ...(next.journal ?? {}),
        undo: { ...(next.journal?.undo ?? {}), maxBytes: value },
      };
      break;
    case "journal.undo.minEntries":
      next.journal = {
        ...(next.journal ?? {}),
        undo: { ...(next.journal?.undo ?? {}), minEntries: value },
      };
      break;
    case "lifecycleHooks.enabled":
      next.lifecycleHooks = { ...(next.lifecycleHooks ?? {}), enabled: value };
      break;
  }
  return pruneConfig(next);
}

export function unsetConfigValue(config: SodaConfigFile, key: ConfigKey): SodaConfigFile {
  const next = cloneConfig(config);
  switch (key) {
    case "user.name":
      if (next.user) {
        delete next.user.name;
      }
      break;
    case "user.email":
      if (next.user) {
        delete next.user.email;
      }
      break;
    case "pack.client":
      if (next.pack) {
        delete next.pack.client;
      }
      break;
    case "grits.enabled":
      if (next.grits) {
        delete next.grits.enabled;
      }
      break;
    case "sidequest.enabled":
      if (next.sidequest) {
        delete next.sidequest.enabled;
      }
      break;
    case "sidequest.root":
      if (next.sidequest) {
        delete next.sidequest.root;
      }
      break;
    case "sidequest.setup":
      if (next.sidequest) {
        delete next.sidequest.setup;
      }
      break;
    case "sidequest.sparse":
      if (next.sidequest) {
        delete next.sidequest.sparse;
      }
      break;
    case "sidequest.finishCheck":
      if (next.sidequest) {
        delete next.sidequest.finishCheck;
      }
      break;
    case "journal.ringMaxBytes":
      if (next.journal) {
        delete next.journal.ringMaxBytes;
      }
      break;
    case "journal.segmentMaxBytes":
      if (next.journal) {
        delete next.journal.segmentMaxBytes;
      }
      break;
    case "journal.outputPreviewCapBytes":
      if (next.journal) {
        delete next.journal.outputPreviewCapBytes;
      }
      break;
    case "journal.undo.maxEntries":
      if (next.journal?.undo) {
        delete next.journal.undo.maxEntries;
      }
      break;
    case "journal.undo.maxBytes":
      if (next.journal?.undo) {
        delete next.journal.undo.maxBytes;
      }
      break;
    case "journal.undo.minEntries":
      if (next.journal?.undo) {
        delete next.journal.undo.minEntries;
      }
      break;
    case "lifecycleHooks.enabled":
      if (next.lifecycleHooks) {
        delete next.lifecycleHooks.enabled;
      }
      break;
  }
  return pruneConfig(next);
}

export function parseConfigFile<TUnparsed>(raw: TUnparsed, sourcePath: string): SodaConfigFile {
  if (!isRecord(raw)) {
    throw new Error(`config file ${sourcePath} must contain a JSON object.`);
  }
  if (raw.version !== CONFIG_VERSION) {
    throw new Error(`config file ${sourcePath} has unsupported version ${String(raw.version)}.`);
  }
  const out: SodaConfigFile = { version: CONFIG_VERSION };
  const allowedRoot = new Set(["version", "repoDefaults", "user", "pack", "grits", "sidequest", "journal", "lifecycleHooks"]);
  for (const key of Object.keys(raw)) {
    if (!allowedRoot.has(key)) {
      throw new Error(`config file ${sourcePath} has unknown root key "${key}".`);
    }
  }
  if (raw.repoDefaults !== undefined) {
    if (!Array.isArray(raw.repoDefaults)) {
      throw new Error(`config file ${sourcePath} field "repoDefaults" must be an array.`);
    }
    out.repoDefaults = raw.repoDefaults.map((entry, index) => parseRepoDefaultConfigEntry(entry, sourcePath, index));
  }
  if (raw.user !== undefined) {
    if (!isRecord(raw.user)) {
      throw new Error(`config file ${sourcePath} field "user" must be an object.`);
    }
    const allowedUser = new Set(["name", "email"]);
    for (const key of Object.keys(raw.user)) {
      if (!allowedUser.has(key)) {
        throw new Error(`config file ${sourcePath} has unknown user key "${key}".`);
      }
    }
    out.user = {};
    if (raw.user.name !== undefined) {
      out.user.name = parseString(raw.user.name, sourcePath, "user.name");
    }
    if (raw.user.email !== undefined) {
      out.user.email = parseString(raw.user.email, sourcePath, "user.email");
    }
  }
  if (raw.pack !== undefined) {
    if (!isRecord(raw.pack)) {
      throw new Error(`config file ${sourcePath} field "pack" must be an object.`);
    }
    const allowedPack = new Set(["client"]);
    for (const key of Object.keys(raw.pack)) {
      if (!allowedPack.has(key)) {
        throw new Error(`config file ${sourcePath} has unknown pack key "${key}".`);
      }
    }
    out.pack = {};
    if (raw.pack.client !== undefined) {
      out.pack.client = parseString(raw.pack.client, sourcePath, "pack.client");
    }
  }
  if (raw.grits !== undefined) {
    if (!isRecord(raw.grits)) {
      throw new Error(`config file ${sourcePath} field "grits" must be an object.`);
    }
    const allowedGrits = new Set(["enabled"]);
    for (const key of Object.keys(raw.grits)) {
      if (!allowedGrits.has(key)) {
        throw new Error(`config file ${sourcePath} has unknown grits key "${key}".`);
      }
    }
    out.grits = {};
    if (raw.grits.enabled !== undefined) {
      out.grits.enabled = parseBooleanString(raw.grits.enabled, sourcePath, "grits.enabled");
    }
  }
  if (raw.sidequest !== undefined) {
    if (!isRecord(raw.sidequest)) {
      throw new Error(`config file ${sourcePath} field "sidequest" must be an object.`);
    }
    const allowedSidequest = new Set(["enabled", "root", "setup", "sparse", "finishCheck"]);
    for (const key of Object.keys(raw.sidequest)) {
      if (!allowedSidequest.has(key)) {
        throw new Error(`config file ${sourcePath} has unknown sidequest key "${key}".`);
      }
    }
    out.sidequest = {};
    if (raw.sidequest.enabled !== undefined) {
      out.sidequest.enabled = parseBooleanString(raw.sidequest.enabled, sourcePath, "sidequest.enabled");
    }
    if (raw.sidequest.root !== undefined) {
      out.sidequest.root = parseString(raw.sidequest.root, sourcePath, "sidequest.root");
    }
    if (raw.sidequest.setup !== undefined) {
      out.sidequest.setup = parseString(raw.sidequest.setup, sourcePath, "sidequest.setup");
    }
    if (raw.sidequest.sparse !== undefined) {
      out.sidequest.sparse = parseString(raw.sidequest.sparse, sourcePath, "sidequest.sparse");
    }
    if (raw.sidequest.finishCheck !== undefined) {
      out.sidequest.finishCheck = parseString(raw.sidequest.finishCheck, sourcePath, "sidequest.finishCheck");
    }
  }
  if (raw.journal !== undefined) {
    if (!isRecord(raw.journal)) {
      throw new Error(`config file ${sourcePath} field "journal" must be an object.`);
    }    const allowedJournal = new Set(["ringMaxBytes", "segmentMaxBytes", "outputPreviewCapBytes", "undo"]);
    for (const key of Object.keys(raw.journal)) {
      if (!allowedJournal.has(key)) {
        throw new Error(`config file ${sourcePath} has unknown journal key "${key}".`);
      }
    }
    out.journal = {};
    if (raw.journal.ringMaxBytes !== undefined) {
      out.journal.ringMaxBytes = parseString(raw.journal.ringMaxBytes, sourcePath, "journal.ringMaxBytes");
    }
    if (raw.journal.segmentMaxBytes !== undefined) {
      out.journal.segmentMaxBytes = parseString(
        raw.journal.segmentMaxBytes,
        sourcePath,
        "journal.segmentMaxBytes",
      );
    }
    if (raw.journal.outputPreviewCapBytes !== undefined) {
      out.journal.outputPreviewCapBytes = parseString(
        raw.journal.outputPreviewCapBytes,
        sourcePath,
        "journal.outputPreviewCapBytes",
      );
    }
    if (raw.journal.undo !== undefined) {
      if (!isRecord(raw.journal.undo)) {
        throw new Error(`config file ${sourcePath} field "journal.undo" must be an object.`);
      }
      const allowedUndo = new Set(["maxEntries", "maxBytes", "minEntries"]);
      for (const key of Object.keys(raw.journal.undo)) {
        if (!allowedUndo.has(key)) {
          throw new Error(`config file ${sourcePath} has unknown journal.undo key "${key}".`);
        }
      }
      out.journal.undo = {};
      if (raw.journal.undo.maxEntries !== undefined) {
        out.journal.undo.maxEntries = parseString(
          raw.journal.undo.maxEntries,
          sourcePath,
          "journal.undo.maxEntries",
        );
      }
      if (raw.journal.undo.maxBytes !== undefined) {
        out.journal.undo.maxBytes = parseString(raw.journal.undo.maxBytes, sourcePath, "journal.undo.maxBytes");
      }
      if (raw.journal.undo.minEntries !== undefined) {
        out.journal.undo.minEntries = parseString(
          raw.journal.undo.minEntries,
          sourcePath,
          "journal.undo.minEntries",
        );
      }
    }
  }
  if (raw.lifecycleHooks !== undefined) {
    if (!isRecord(raw.lifecycleHooks)) {
      throw new Error(`config file ${sourcePath} field "lifecycleHooks" must be an object.`);
    }
    const allowedLifecycleHooks = new Set(["enabled"]);
    for (const key of Object.keys(raw.lifecycleHooks)) {
      if (!allowedLifecycleHooks.has(key)) {
        throw new Error(`config file ${sourcePath} has unknown lifecycleHooks key "${key}".`);
      }
    }
    out.lifecycleHooks = {};
    if (raw.lifecycleHooks.enabled !== undefined) {
      out.lifecycleHooks.enabled = parseString(raw.lifecycleHooks.enabled, sourcePath, "lifecycleHooks.enabled");
    }
  }
  return pruneConfig(out);
}

function parseString<TUnparsed>(value: TUnparsed, sourcePath: string, key: string): string {
  if (!isRuntimeString(value)) {
    throw new Error(`config file ${sourcePath} field "${key}" must be a string.`);
  }
  if (value.trim().length === 0) {
    throw new Error(`config file ${sourcePath} field "${key}" must not be empty.`);
  }
  return value;
}

function parseBooleanString<TUnparsed>(value: TUnparsed, sourcePath: string, key: string): string {
  const parsed = parseString(value, sourcePath, key);
  if (parsed !== "true" && parsed !== "false") {
    throw new Error(`config file ${sourcePath} field "${key}" must be true or false.`);
  }
  return parsed;
}

function parseRepoDefaultConfigEntry<TUnparsed>(value: TUnparsed, sourcePath: string, index: number): RepoDefaultConfigEntry {
  const prefix = `repoDefaults[${index}]`;
  if (!isRecord(value)) {
    throw new Error(`config file ${sourcePath} field "${prefix}" must be an object.`);
  }
  const allowedEntry = new Set(["match", "values"]);
  for (const key of Object.keys(value)) {
    if (!allowedEntry.has(key)) {
      throw new Error(`config file ${sourcePath} has unknown ${prefix} key "${key}".`);
    }
  }
  const match = parseString(value.match, sourcePath, `${prefix}.match`);
  if (!isRecord(value.values)) {
    throw new Error(`config file ${sourcePath} field "${prefix}.values" must be an object.`);
  }
  const valueKeys = Object.keys(value.values);
  if (valueKeys.length === 0) {
    throw new Error(`config file ${sourcePath} field "${prefix}.values" must not be empty.`);
  }
  const allowedValues = new Set<string>(REPO_DEFAULT_CONFIG_KEYS);
  const values: Partial<Record<RepoDefaultConfigKey, string>> = {};
  for (const key of valueKeys) {
    if (!allowedValues.has(key)) {
      throw new Error(`config file ${sourcePath} ${prefix}.values cannot set "${key}".`);
    }
    values[/* SAFETY: asserted as RepoDefaultConfigKey. */ key as RepoDefaultConfigKey] = parseString(value.values[key], sourcePath, `${prefix}.values.${key}`);
  }
  return { match, values };
}

/**
 * Deep-copy the whole config document.
 *
 * This used to copy section by section, which silently dropped any section the
 * copy did not enumerate. Because every write goes through here, a newly added
 * section vanished before the file was written while `sd config set` still
 * reported success and echoed the value back. Cloning the document wholesale
 * removes that failure mode for every future section.
 */
function cloneConfig(config: SodaConfigFile): SodaConfigFile {
  return { ...structuredClone(config), version: CONFIG_VERSION };
}
function pruneConfig(config: SodaConfigFile): SodaConfigFile {
  const next = cloneConfig(config);
  if (next.user && next.user.name === undefined && next.user.email === undefined) {
    delete next.user;
  }
  if (next.pack && next.pack.client === undefined) {
    delete next.pack;
  }
  if (next.grits && next.grits.enabled === undefined) {
    delete next.grits;
  }
  if (next.lifecycleHooks && next.lifecycleHooks.enabled === undefined) {
    delete next.lifecycleHooks;
  }
  if (
    next.sidequest &&
    next.sidequest.enabled === undefined &&
    next.sidequest.root === undefined &&
    next.sidequest.setup === undefined &&
    next.sidequest.sparse === undefined &&
    next.sidequest.finishCheck === undefined
  ) {
    delete next.sidequest;
  }
  if (
    next.journal &&
    next.journal.ringMaxBytes === undefined &&
    next.journal.segmentMaxBytes === undefined &&
    next.journal.outputPreviewCapBytes === undefined &&
    next.journal.undo?.maxEntries === undefined &&
    next.journal.undo?.maxBytes === undefined &&
    next.journal.undo?.minEntries === undefined
  ) {
    delete next.journal;
  }
  if (
    next.journal?.undo &&
    next.journal.undo.maxEntries === undefined &&
    next.journal.undo.maxBytes === undefined &&
    next.journal.undo.minEntries === undefined
  ) {
    delete next.journal.undo;
  }
  return next;
}

function isRecord<TUnparsed>(value: TUnparsed): value is TUnparsed & JsonObject {
  return isObjectOrNull(value) && value !== null && !Array.isArray(value);
}

export const CONFIG_VERSION = 1;

export const CONFIG_KEYS = [
  "user.name",
  "user.email",
  "pack.client",
  "sidequest.root",
  "journal.ringMaxBytes",
  "journal.segmentMaxBytes",
  "journal.outputPreviewCapBytes",
] as const;

export type ConfigKey = typeof CONFIG_KEYS[number];
export type ConfigScope = "profile" | "workspace";
export type ConfigSourceType = ConfigScope | "git" | "default" | "cli";

export interface SodaConfigFile {
  version: 1;
  user?: {
    name?: string;
    email?: string;
  };
  pack?: {
    client?: string;
  };
  sidequest?: {
    root?: string;
  };
  journal?: {
    ringMaxBytes?: string;
    segmentMaxBytes?: string;
    outputPreviewCapBytes?: string;
  };
}

export interface ConfigEntry {
  key: ConfigKey;
  value: string;
  sourceType: ConfigSourceType;
  sourcePath: string;
  scope: ConfigSourceType;
}

export const CONFIG_DEFAULTS: Partial<Record<ConfigKey, string>> = {
  "user.name": "soda",
  "pack.client": "SODA-CLIENT",
};

export function isConfigKey(key: string): key is ConfigKey {
  return (CONFIG_KEYS as readonly string[]).includes(key);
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
    case "sidequest.root":
      return config.sidequest?.root;
    case "journal.ringMaxBytes":
      return config.journal?.ringMaxBytes;
    case "journal.segmentMaxBytes":
      return config.journal?.segmentMaxBytes;
    case "journal.outputPreviewCapBytes":
      return config.journal?.outputPreviewCapBytes;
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
    case "sidequest.root":
      next.sidequest = { ...(next.sidequest ?? {}), root: value };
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
    case "sidequest.root":
      if (next.sidequest) {
        delete next.sidequest.root;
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
  }
  return pruneConfig(next);
}

export function parseConfigFile(raw: unknown, sourcePath: string): SodaConfigFile {
  if (!isRecord(raw)) {
    throw new Error(`config file ${sourcePath} must contain a JSON object.`);
  }
  if (raw.version !== CONFIG_VERSION) {
    throw new Error(`config file ${sourcePath} has unsupported version ${String(raw.version)}.`);
  }
  const out: SodaConfigFile = { version: CONFIG_VERSION };
  const allowedRoot = new Set(["version", "user", "pack", "sidequest", "journal", "blackbox"]);
  for (const key of Object.keys(raw)) {
    if (!allowedRoot.has(key)) {
      throw new Error(`config file ${sourcePath} has unknown root key "${key}".`);
    }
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
  if (raw.sidequest !== undefined) {
    if (!isRecord(raw.sidequest)) {
      throw new Error(`config file ${sourcePath} field "sidequest" must be an object.`);
    }
    const allowedSidequest = new Set(["root"]);
    for (const key of Object.keys(raw.sidequest)) {
      if (!allowedSidequest.has(key)) {
        throw new Error(`config file ${sourcePath} has unknown sidequest key "${key}".`);
      }
    }
    out.sidequest = {};
    if (raw.sidequest.root !== undefined) {
      out.sidequest.root = parseString(raw.sidequest.root, sourcePath, "sidequest.root");
    }
  }
  if (raw.journal !== undefined) {
    if (!isRecord(raw.journal)) {
      throw new Error(`config file ${sourcePath} field "journal" must be an object.`);
    }
    const allowedJournal = new Set(["ringMaxBytes", "segmentMaxBytes", "outputPreviewCapBytes"]);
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
  }
  if (raw.blackbox !== undefined) {
    if (!isRecord(raw.blackbox)) {
      throw new Error(`config file ${sourcePath} field "blackbox" must be an object.`);
    }
    const allowedBlackbox = new Set(["ringMaxBytes", "segmentMaxBytes", "outputPreviewCapBytes"]);
    for (const key of Object.keys(raw.blackbox)) {
      if (!allowedBlackbox.has(key)) {
        throw new Error(`config file ${sourcePath} has unknown blackbox key "${key}".`);
      }
    }
    const valueMatches = {
      ringMaxBytes: raw.blackbox.ringMaxBytes !== undefined
        ? parseString(raw.blackbox.ringMaxBytes, sourcePath, "blackbox.ringMaxBytes")
        : undefined,
      segmentMaxBytes: raw.blackbox.segmentMaxBytes !== undefined
        ? parseString(raw.blackbox.segmentMaxBytes, sourcePath, "blackbox.segmentMaxBytes")
        : undefined,
      outputPreviewCapBytes: raw.blackbox.outputPreviewCapBytes !== undefined
        ? parseString(raw.blackbox.outputPreviewCapBytes, sourcePath, "blackbox.outputPreviewCapBytes")
        : undefined,
    };
    if (out.journal === undefined) {
      out.journal = {};
    }
    if (out.journal.ringMaxBytes === undefined && valueMatches.ringMaxBytes !== undefined) {
      out.journal.ringMaxBytes = valueMatches.ringMaxBytes;
    }
    if (out.journal.segmentMaxBytes === undefined && valueMatches.segmentMaxBytes !== undefined) {
      out.journal.segmentMaxBytes = valueMatches.segmentMaxBytes;
    }
    if (out.journal.outputPreviewCapBytes === undefined && valueMatches.outputPreviewCapBytes !== undefined) {
      out.journal.outputPreviewCapBytes = valueMatches.outputPreviewCapBytes;
    }
  }
  return pruneConfig(out);
}

function parseString(value: unknown, sourcePath: string, key: string): string {
  if (typeof value !== "string") {
    throw new Error(`config file ${sourcePath} field "${key}" must be a string.`);
  }
  if (value.trim().length === 0) {
    throw new Error(`config file ${sourcePath} field "${key}" must not be empty.`);
  }
  return value;
}

function cloneConfig(config: SodaConfigFile): SodaConfigFile {
  const next: SodaConfigFile = { version: CONFIG_VERSION };
  if (config.user !== undefined) {
    next.user = config.user ? { ...config.user } : undefined;
  }
  if (config.pack !== undefined) {
    next.pack = config.pack ? { ...config.pack } : undefined;
  }
  if (config.sidequest !== undefined) {
    next.sidequest = config.sidequest ? { ...config.sidequest } : undefined;
  }
  if (config.journal !== undefined) {
    next.journal = config.journal ? { ...config.journal } : undefined;
  }
  return next;
}

function pruneConfig(config: SodaConfigFile): SodaConfigFile {
  const next = cloneConfig(config);
  if (next.user && next.user.name === undefined && next.user.email === undefined) {
    delete next.user;
  }
  if (next.pack && next.pack.client === undefined) {
    delete next.pack;
  }
  if (next.sidequest && next.sidequest.root === undefined) {
    delete next.sidequest;
  }
  if (
    next.journal &&
    next.journal.ringMaxBytes === undefined &&
    next.journal.segmentMaxBytes === undefined &&
    next.journal.outputPreviewCapBytes === undefined
  ) {
    delete next.journal;
  }
  return next;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

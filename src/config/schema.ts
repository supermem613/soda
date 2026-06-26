export const CONFIG_VERSION = 1;

export const CONFIG_KEYS = [
  "user.name",
  "user.email",
  "pack.client",
  "sidequest.root",
  "blackbox.ringMaxBytes",
  "blackbox.segmentMaxBytes",
  "blackbox.outputPreviewCapBytes",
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
  blackbox?: {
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
    case "blackbox.ringMaxBytes":
      return config.blackbox?.ringMaxBytes;
    case "blackbox.segmentMaxBytes":
      return config.blackbox?.segmentMaxBytes;
    case "blackbox.outputPreviewCapBytes":
      return config.blackbox?.outputPreviewCapBytes;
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
    case "blackbox.ringMaxBytes":
      next.blackbox = { ...(next.blackbox ?? {}), ringMaxBytes: value };
      break;
    case "blackbox.segmentMaxBytes":
      next.blackbox = { ...(next.blackbox ?? {}), segmentMaxBytes: value };
      break;
    case "blackbox.outputPreviewCapBytes":
      next.blackbox = { ...(next.blackbox ?? {}), outputPreviewCapBytes: value };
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
    case "blackbox.ringMaxBytes":
      if (next.blackbox) {
        delete next.blackbox.ringMaxBytes;
      }
      break;
    case "blackbox.segmentMaxBytes":
      if (next.blackbox) {
        delete next.blackbox.segmentMaxBytes;
      }
      break;
    case "blackbox.outputPreviewCapBytes":
      if (next.blackbox) {
        delete next.blackbox.outputPreviewCapBytes;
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
  const allowedRoot = new Set(["version", "user", "pack", "sidequest", "blackbox"]);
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
    out.blackbox = {};
    if (raw.blackbox.ringMaxBytes !== undefined) {
      out.blackbox.ringMaxBytes = parseString(raw.blackbox.ringMaxBytes, sourcePath, "blackbox.ringMaxBytes");
    }
    if (raw.blackbox.segmentMaxBytes !== undefined) {
      out.blackbox.segmentMaxBytes = parseString(
        raw.blackbox.segmentMaxBytes,
        sourcePath,
        "blackbox.segmentMaxBytes",
      );
    }
    if (raw.blackbox.outputPreviewCapBytes !== undefined) {
      out.blackbox.outputPreviewCapBytes = parseString(
        raw.blackbox.outputPreviewCapBytes,
        sourcePath,
        "blackbox.outputPreviewCapBytes",
      );
    }
  }
  return pruneConfig(out);
}

function parseString(value: unknown, sourcePath: string, key: ConfigKey): string {
  if (typeof value !== "string") {
    throw new Error(`config file ${sourcePath} field "${key}" must be a string.`);
  }
  if (value.trim().length === 0) {
    throw new Error(`config file ${sourcePath} field "${key}" must not be empty.`);
  }
  return value;
}

function cloneConfig(config: SodaConfigFile): SodaConfigFile {
  return {
    version: CONFIG_VERSION,
    user: config.user ? { ...config.user } : undefined,
    pack: config.pack ? { ...config.pack } : undefined,
    sidequest: config.sidequest ? { ...config.sidequest } : undefined,
    blackbox: config.blackbox ? { ...config.blackbox } : undefined,
  };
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
    next.blackbox &&
    next.blackbox.ringMaxBytes === undefined &&
    next.blackbox.segmentMaxBytes === undefined &&
    next.blackbox.outputPreviewCapBytes === undefined
  ) {
    delete next.blackbox;
  }
  return next;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

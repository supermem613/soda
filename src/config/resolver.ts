import { fs } from "../platform/hostFs.js";
import path from "node:path";

import { SodaError } from "../errors.js";
import { bootstrapConfigEntry } from "../git/configCache.js";
import { ensureDir } from "../workspace/paths.js";
import { withLock } from "../workspace/locks.js";
import { matchRepoDefaults, matchingRepoDefaults } from "./repoDefaults.js";
import {
  CONFIG_DEFAULTS,
  CONFIG_KEYS,
  configValue,
  emptyConfig,
  isConfigKey,
  parseConfigFile,
  setConfigValue,
  unsetConfigValue,
  type ConfigEntry,
  type ConfigKey,
  type ConfigScope,
  isRepoDefaultConfigKey,
  REPO_DEFAULT_CONFIG_KEYS,
  type RepoDefaultConfigEntry,
  type RepoDefaultConfigKey,
  type SodaConfigFile,
} from "./schema.js";
import { profileDir, workspaceConfigPath } from "./paths.js";

export interface ConfigResolverOptions {
  repoRoot?: string;
  workspaceDir?: string;
  profileRoot?: string;
  homeDir?: string;
  cliOverrides?: Partial<Record<ConfigKey, string>>;
}

export interface RepoDefaultConfigRecord {
  match: string;
  key: RepoDefaultConfigKey;
  value: string;
  scope: "profile";
  sourcePath: string;
}

export interface RepoDefaultApplyRecord {
  match: string;
  key: RepoDefaultConfigKey;
  value: string;
  action: "would-apply" | "applied" | "skip-existing";
  scope: "workspace";
  sourcePath: string;
}

export class ConfigResolver {
  readonly repoRoot?: string;
  readonly workspaceDir?: string;
  readonly profileRoot: string;
  readonly cliOverrides: Partial<Record<ConfigKey, string>>;

  constructor(opts: ConfigResolverOptions = {}) {
    this.repoRoot = opts.repoRoot;
    this.workspaceDir = opts.workspaceDir;
    this.profileRoot = opts.profileRoot ?? profileDir(opts.homeDir);
    this.cliOverrides = opts.cliOverrides ?? {};
  }

  pathFor(scope: ConfigScope): string {
    if (scope === "profile") {
      return path.join(this.profileRoot, "config.json");
    }
    if (!this.workspaceDir) {
      throw new SodaError({
        sdMessage: "soda: workspace config requires a git repository.",
        hint: "Run from inside a repo, or pass -p for user-level config.",
      });
    }
    return workspaceConfigPath(this.workspaceDir);
  }

  resolve(key: ConfigKey): ConfigEntry | null {
    if (key === "grits.enabled") {
      const profile = this.valueFromScope("profile", key);
      if (profile) {
        return profile;
      }
      return { key, value: CONFIG_DEFAULTS[key], sourceType: "default", sourcePath: "", scope: "default" };
    }

    const override = this.cliOverrides[key];
    if (override !== undefined) {
      return { key, value: override, sourceType: "cli", sourcePath: "", scope: "cli" };
    }

    const workspace = this.valueFromScope("workspace", key);
    if (workspace) {
      return workspace;
    }

    const profile = this.valueFromScope("profile", key);
    if (profile) {
      return profile;
    }

    const bootstrapped = this.valueFromGit(key);
    if (bootstrapped) {
      return bootstrapped;
    }

    const defaults: Partial<{ [K in ConfigKey]: string }> = CONFIG_DEFAULTS;
    const def = defaults[key];
    if (def !== undefined) {
      return { key, value: def, sourceType: "default", sourcePath: "", scope: "default" };
    }

    return null;
  }

  listEffective(): ConfigEntry[] {
    return CONFIG_KEYS.flatMap((key) => {
      const entry = this.resolve(key);
      return entry ? [entry] : [];
    });
  }

  listScope(scope: ConfigScope): ConfigEntry[] {
    const p = this.pathFor(scope);
    const config = readConfigFile(p);
    return CONFIG_KEYS.flatMap((key) => {
      if (scope === "workspace" && key === "grits.enabled") {
        return [];
      }
      const value = configValue(config, key);
      return value === undefined ? [] : [{ key, value, sourceType: scope, sourcePath: p, scope }];
    });
  }

  getScope(scope: ConfigScope, key: ConfigKey): ConfigEntry | null {
    if (scope === "workspace" && key === "grits.enabled") {
      return null;
    }
    return this.valueFromScope(scope, key);
  }

  async set(scope: ConfigScope, key: ConfigKey, value: string): Promise<ConfigEntry> {
    if (value.trim().length === 0) {
      throw new SodaError({ sdMessage: `soda: config key ${key} cannot be empty.` });
    }
    if (key === "grits.enabled" && scope !== "profile") {
      throw new SodaError({
        sdMessage: "soda: config key grits.enabled is profile-only.",
        hint: "Pass -p to update ~/.sd/config.json.",
      });
    }
    if ((key === "grits.enabled" || key === "sidequest.enabled") && value !== "true" && value !== "false") {
      throw new SodaError({ sdMessage: `soda: config key ${key} must be true or false.` });
    }
    await this.mutate(scope, (config) => setConfigValue(config, key, value));
    return { key, value, sourceType: scope, sourcePath: this.pathFor(scope), scope };
  }

  async unset(scope: ConfigScope, key: ConfigKey): Promise<void> {
    if (key === "grits.enabled" && scope !== "profile") {
      throw new SodaError({
        sdMessage: "soda: config key grits.enabled is profile-only.",
        hint: "Pass -p to update ~/.sd/config.json.",
      });
    }
    await this.mutate(scope, (config) => unsetConfigValue(config, key));
  }

  listRepoDefaults(): RepoDefaultConfigRecord[] {
    const sourcePath = this.pathFor("profile");
    const config = readConfigFile(sourcePath);
    return (config.repoDefaults ?? []).flatMap((entry) =>
      Object.entries(entry.values).map(([key, value]) => ({
        match: entry.match,
        key: /* SAFETY: asserted as RepoDefaultConfigKey. */ key as RepoDefaultConfigKey,
        value,
        scope: "profile" as const,
        sourcePath,
      })),
    );
  }

  async setRepoDefault(match: string, key: string, value: string): Promise<RepoDefaultConfigRecord> {
    const repoDefaultKey = parseRepoDefaultConfigKey(key);
    if (match.trim().length === 0) {
      throw new SodaError({ sdMessage: "soda: repo default match cannot be empty." });
    }
    if (value.trim().length === 0) {
      throw new SodaError({ sdMessage: `soda: repo default ${repoDefaultKey} cannot be empty.` });
    }

    await this.mutate("profile", (config) => {
      const repoDefaults = cloneRepoDefaults(config.repoDefaults);
      let entry = repoDefaults.find((candidate) => candidate.match === match);
      if (!entry) {
        entry = { match, values: {} };
        repoDefaults.push(entry);
      }
      entry.values[repoDefaultKey] = value;
      return { ...config, repoDefaults };
    });

    return { match, key: repoDefaultKey, value, scope: "profile", sourcePath: this.pathFor("profile") };
  }

  async unsetRepoDefault(match: string, key: string): Promise<RepoDefaultConfigRecord> {
    const repoDefaultKey = parseRepoDefaultConfigKey(key);
    const sourcePath = this.pathFor("profile");
    await this.mutate("profile", (config) => {
      const repoDefaults = cloneRepoDefaults(config.repoDefaults);
      const entry = repoDefaults.find((candidate) => candidate.match === match);
      if (entry) {
        delete entry.values[repoDefaultKey];
      }
      return withRepoDefaults(config, repoDefaults);
    });
    return { match, key: repoDefaultKey, value: "", scope: "profile", sourcePath };
  }

  async removeRepoDefault(match: string): Promise<{ match: string; action: "removed"; scope: "profile"; sourcePath: string }> {
    const sourcePath = this.pathFor("profile");
    await this.mutate("profile", (config) => withRepoDefaults(config, cloneRepoDefaults(config.repoDefaults).filter((entry) => entry.match !== match)));
    return { match, action: "removed", scope: "profile", sourcePath };
  }

  async applyRepoDefaults(repoUri: string | null, dryRun: boolean): Promise<RepoDefaultApplyRecord[]> {
    if (!repoUri || !this.workspaceDir) {
      return [];
    }
    const profileConfig = readConfigFile(this.pathFor("profile"));
    const merged = new Map<RepoDefaultConfigKey, { match: string; value: string }>();
    for (const entry of matchingRepoDefaults(profileConfig.repoDefaults, repoUri)) {
      for (const key of REPO_DEFAULT_CONFIG_KEYS) {
        const value = entry.values[key];
        if (value !== undefined) {
          merged.set(key, { match: entry.match, value });
        }
      }
    }

    const workspacePath = this.pathFor("workspace");
    let next = readConfigFile(workspacePath);
    const records: RepoDefaultApplyRecord[] = [];
    for (const key of REPO_DEFAULT_CONFIG_KEYS) {
      const candidate = merged.get(key);
      if (!candidate) {
        continue;
      }
      const existing = configValue(next, key);
      if (existing !== undefined) {
        records.push({ match: candidate.match, key, value: candidate.value, action: "skip-existing", scope: "workspace", sourcePath: workspacePath });
        continue;
      }
      records.push({
        match: candidate.match,
        key,
        value: candidate.value,
        action: dryRun ? "would-apply" : "applied",
        scope: "workspace",
        sourcePath: workspacePath,
      });
      if (!dryRun) {
        next = setConfigValue(next, key, candidate.value);
      }
    }
    if (!dryRun && records.some((record) => record.action === "applied")) {
      writeConfigFile(workspacePath, next);
    }
    return records;
  }

  async migrateGit(scope: ConfigScope): Promise<ConfigEntry[]> {
    const imports: Array<[ConfigKey, string]> = [];
    for (const key of CONFIG_KEYS) {
      const value = this.gitBootstrapValue(key);
      if (value) {
        imports.push([key, value]);
      }
    }
    await this.mutate(scope, (config) => {
      let next = config;
      for (const [key, value] of imports) {
        next = setConfigValue(next, key, value);
      }
      return next;
    });
    const sourcePath = this.pathFor(scope);
    return imports.map(([key, value]) => ({ key, value, sourceType: scope, sourcePath, scope }));
  }

  async materializeRepoDefaults(repoUri: string | null): Promise<ConfigEntry[]> {
    if (!repoUri || !this.workspaceDir) {
      return [];
    }
    const profileConfig = readConfigFile(this.pathFor("profile"));
    const defaults = matchRepoDefaults(profileConfig.repoDefaults, repoUri);
    const imports = /* SAFETY: asserted as Array<[RepoDefaultConfigKey, string]>. */ Object.entries(defaults) as Array<[RepoDefaultConfigKey, string]>;
    if (imports.length === 0) {
      return [];
    }

    const applied: ConfigEntry[] = [];
    const workspacePath = this.pathFor("workspace");
    let next = readConfigFile(workspacePath);
    for (const [key, value] of imports) {
      if (configValue(next, key) !== undefined) {
        continue;
      }
      next = setConfigValue(next, key, value);
      applied.push({ key, value, sourceType: "workspace", sourcePath: workspacePath, scope: "workspace" });
    }
    if (applied.length > 0) {
      writeConfigFile(workspacePath, next);
    }
    return applied;
  }

  gitConfigArgs(): string[] {
    const args: string[] = [];
    for (const key of ["user.name", "user.email"] as const) {
      const entry = this.resolve(key);
      if (entry && entry.sourceType !== "default") {
        args.push("-c", `${key}=${entry.value}`);
      }
    }
    return args;
  }

  private async mutate(scope: ConfigScope, fn: (config: SodaConfigFile) => SodaConfigFile): Promise<void> {
    const dir = scope === "profile" ? this.profileRoot : this.workspaceDir;
    if (!dir) {
      throw new SodaError({
        sdMessage: "soda: workspace config requires a git repository.",
        hint: "Run from inside a repo, or pass -p for user-level config.",
      });
    }
    await withLock(dir, async () => {
      const p = this.pathFor(scope);
      const cur = readConfigFile(p);
      writeConfigFile(p, fn(cur));
    });
  }

  private valueFromScope(scope: ConfigScope, key: ConfigKey): ConfigEntry | null {
    if (scope === "workspace" && !this.workspaceDir) {
      return null;
    }
    const p = this.pathFor(scope);
    const value = configValue(readConfigFile(p), key);
    if (value === undefined) {
      return null;
    }
    return { key, value, sourceType: scope, sourcePath: p, scope };
  }

  private valueFromGit(key: ConfigKey): ConfigEntry | null {
    const bootstrapped = this.gitBootstrap(key);
    if (!bootstrapped) {
      return null;
    }
    return { key, value: bootstrapped.value, sourceType: "git", sourcePath: bootstrapped.sourcePath, scope: "git" };
  }

  private gitBootstrapValue(key: ConfigKey): string {
    return this.gitBootstrap(key)?.value ?? "";
  }

  private gitBootstrap(key: ConfigKey): { value: string; sourcePath: string } | null {
    if (!this.repoRoot) {
      return null;
    }
    const gitKey = key === "pack.client" ? "soda.client" : key;
    const entry = bootstrapConfigEntry(this.repoRoot, gitKey);
    if (!entry) {
      return null;
    }
    if (entry.value.trim().length === 0) {
      return null;
    }
    return { value: entry.value, sourcePath: entry.sourcePath };
  }
}

export function parseConfigKey(raw: string): ConfigKey {
  if (isConfigKey(raw)) {
    return raw;
  }
  throw new SodaError({
    sdMessage: `soda: unknown config key "${raw}".`,
    hint: `Known keys: ${CONFIG_KEYS.join(", ")}.`,
  });
}

export function parseRepoDefaultConfigKey(raw: string): RepoDefaultConfigKey {
  if (isRepoDefaultConfigKey(raw)) {
    return raw;
  }
  throw new SodaError({
    sdMessage: `soda: repo defaults cannot set "${raw}".`,
    hint: `Allowed repo default keys: ${REPO_DEFAULT_CONFIG_KEYS.join(", ")}.`,
  });
}

export function readConfigFile(p: string): SodaConfigFile {
  if (!fs.existsSync(p)) {
    return emptyConfig();
  }
  let raw: string;
  try {
    raw = fs.readFileSync(p, "utf8");
  } catch (err) {
    throw new SodaError({
      sdMessage: `soda: config file ${p} could not be read: ${(/* SAFETY: asserted as Error. */ err as Error).message}.`,
      hint: "Fix the file permissions and retry.",
    });
  }
  try {
    return parseConfigFile(JSON.parse(raw), p);
  } catch (err) {
    throw new SodaError({
      sdMessage: `soda: config file ${p} is invalid: ${(/* SAFETY: asserted as Error. */ err as Error).message}`,
      hint: "Fix the JSON config before re-running soda.",
    });
  }
}

function writeConfigFile(p: string, config: SodaConfigFile): void {
  ensureDir(path.dirname(p));
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(config, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}

function cloneRepoDefaults(entries: RepoDefaultConfigEntry[] | undefined): RepoDefaultConfigEntry[] {
  return (entries ?? []).map((entry) => ({ match: entry.match, values: { ...entry.values } }));
}

function withRepoDefaults(config: SodaConfigFile, repoDefaults: RepoDefaultConfigEntry[]): SodaConfigFile {
  const kept = repoDefaults.filter((entry) => Object.keys(entry.values).length > 0);
  const next = { ...config };
  if (kept.length === 0) {
    delete next.repoDefaults;
  } else {
    next.repoDefaults = kept;
  }
  return next;
}

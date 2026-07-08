import type { RepoDefaultConfigEntry, RepoDefaultConfigKey } from "./schema.js";

export type RepoDefaultValues = Partial<Record<RepoDefaultConfigKey, string>>;

export function normalizeRepoUri(uri: string): string {
  const trimmed = uri.trim();
  if (/^[a-zA-Z]:[\\/]/.test(trimmed) || trimmed.startsWith("/") || trimmed.startsWith("\\\\")) {
    return normalizeLocalPath(trimmed);
  }
  const scpLike = trimmed.match(/^(?:[^@]+@)?([^:]+):(.+)$/);
  if (scpLike && !trimmed.includes("://")) {
    return normalizeHostAndPath(scpLike[1], scpLike[2].split("/"));
  }

  try {
    const parsed = new URL(trimmed);
    return normalizeHostAndPath(parsed.hostname, parsed.pathname.split("/"));
  } catch {
    const parts = trimmed.replace(/\\/g, "/").split("/");
    const host = parts.shift() ?? "";
    return normalizeHostAndPath(host, parts);
  }
}

export function matchRepoDefaults(entries: readonly RepoDefaultConfigEntry[] | undefined, repoUri: string): RepoDefaultValues {
  if (!entries || entries.length === 0) {
    return {};
  }

  const repo = normalizeRepoUri(repoUri);
  const merged: RepoDefaultValues = {};
  for (const entry of matchingRepoDefaults(entries, repo)) {
    Object.assign(merged, entry.values);
  }
  return merged;
}

export function matchingRepoDefaults(
  entries: readonly RepoDefaultConfigEntry[] | undefined,
  repoUri: string,
): RepoDefaultConfigEntry[] {
  if (!entries || entries.length === 0) {
    return [];
  }

  const repo = normalizeRepoUri(repoUri);
  return entries.filter((entry) => matchesRepoPattern(normalizeRepoUri(entry.match), repo));
}

function matchesRepoPattern(pattern: string, repo: string): boolean {
  const patternSegments = pattern.split("/");
  const repoSegments = repo.split("/");
  if (patternSegments.length !== repoSegments.length) {
    return false;
  }
  return patternSegments.every((segment, index) => segment === "*" || segment === repoSegments[index]);
}

function normalizeHostAndPath(host: string, rawSegments: readonly string[]): string {
  const normalizedHost = host.toLowerCase();
  let segments = rawSegments.map((segment) => segment.trim()).filter(Boolean);
  let comparableHost = normalizedHost;

  if (comparableHost === "ssh.dev.azure.com" && segments[0] === "v3") {
    comparableHost = "dev.azure.com";
    segments = segments.slice(1);
  }
  if (comparableHost === "dev.azure.com") {
    segments = segments.filter((segment) => segment !== "_git");
  }

  const last = segments.at(-1);
  if (last?.endsWith(".git")) {
    segments = [...segments.slice(0, -1), last.slice(0, -4)];
  }
  return [comparableHost, ...segments].join("/");
}

function normalizeLocalPath(value: string): string {
  const normalized = value.replace(/\\/g, "/").replace(/\/+/g, "/");
  return normalized.endsWith(".git") ? normalized.slice(0, -4) : normalized;
}

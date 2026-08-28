import { existsSync, mkdirSync, mkdtempSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

function anchorPath(anchor: string | URL): string {
  return anchor instanceof URL ? fileURLToPath(anchor) : anchor;
}

function isRepositoryRoot(directory: string): boolean {
  const resolved = path.resolve(directory);
  if (
    resolved
      .split(path.sep)
      .some((part) => part.toLowerCase() === "test-results")
  ) {
    return false;
  }
  return (
    existsSync(path.join(resolved, "package.json")) &&
    existsSync(path.join(resolved, "src")) &&
    existsSync(path.join(resolved, "test"))
  );
}

export function resolveRepositoryRoot(
  anchor: string | URL = import.meta.url,
): string {
  const original = anchorPath(anchor);
  let current = path.resolve(
    existsSync(original) ? original : path.dirname(original),
  );
  if (existsSync(current) && path.extname(current)) {
    current = path.dirname(current);
  }

  while (true) {
    if (isRepositoryRoot(current)) {
      return current;
    }
    const parent = path.dirname(current);
    if (parent === current) {
      break;
    }
    current = parent;
  }
  throw new Error(`repository root not found from ${original}`);
}

export function getRepositoryRoot(anchor: string | URL = import.meta.url): string {
  return resolveRepositoryRoot(anchor);
}

function pathFailure(message: string): never {
  const error = new TypeError(`CAPTURE_PATH: ${message}`);
  Object.defineProperty(error, "code", { value: "CAPTURE_PATH" });
  throw error;
}

export function assertSafeRepoRelativePath<TUnparsed>(
  value: TUnparsed,
  label = "repository path",
): string {
  if (!isRuntimeString(value) || value.length === 0) {
    return pathFailure(
      `${label} must be a non-empty repository-relative path`,
    );
  }
  if (
    value.includes("\u0000") ||
    path.isAbsolute(value) ||
    path.win32.isAbsolute(value) ||
    /^[A-Za-z]:/.test(value) ||
    value.startsWith("/") ||
    value.startsWith("\\")
  ) {
    return pathFailure(`${label} must be repository-relative: ${value}`);
  }

  const slashPath = value.replaceAll("\\", "/");
  const segments = slashPath.split("/");
  if (
    segments.some(
      (segment) =>
        segment.length === 0 || segment === "." || segment === "..",
    )
  ) {
    return pathFailure(`${label} contains an unsafe segment: ${value}`);
  }
  const normalized = path.posix.normalize(slashPath);
  if (
    normalized === "." ||
    normalized === ".." ||
    normalized.startsWith("../") ||
    normalized.startsWith("/")
  ) {
    return pathFailure(`${label} escapes the repository: ${value}`);
  }
  return normalized;
}

export function resolveRepositoryPath<TUnparsed>(
  repositoryPath: TUnparsed,
  root = getRepositoryRoot(),
): string {
  const safePath = assertSafeRepoRelativePath(repositoryPath);
  return path.resolve(root, ...safePath.split("/"));
}

export function createScratchRoot(label = "capture"): string {
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(label)) {
    throw new TypeError(`CAPTURE_PATH: invalid scratch label: ${label}`);
  }
  const root = getRepositoryRoot();
  const testResults = path.join(root, "test-results");
  mkdirSync(testResults, { recursive: true });
  return mkdtempSync(path.join(testResults, `${label}-`));
}

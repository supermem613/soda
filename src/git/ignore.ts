import path from "node:path";

import { fs } from "../platform/hostFs.js";

interface IgnorePattern {
  directoryOnly: boolean;
  match: (relPath: string) => boolean;
}

export interface GitIgnoreMatcher {
  isIgnored(relPath: string, isDirectory: boolean): boolean;
}

function isEscapedAt(value: string, index: number): boolean {
  let backslashes = 0;
  for (let i = index - 1; i >= 0 && value[i] === "\\"; i -= 1) {
    backslashes += 1;
  }
  return backslashes % 2 === 1;
}

function hasUnescapedSlash(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    if (value[i] === "/" && !isEscapedAt(value, i)) {
      return true;
    }
  }
  return false;
}

function globToRegExp(value: string): RegExp {
  let source = "^";
  for (let i = 0; i < value.length; i += 1) {
    const char = value[i];
    if (char === "\\") {
      if (i + 1 < value.length) {
        source += `\\${value[i + 1]}`;
        i += 1;
      } else {
        source += "\\\\";
      }
    } else if (char === "*") {
      source += "[^/]*";
    } else {
      source += /[\\^$.*+?()[\]{}|]/.test(char) ? `\\${char}` : char;
    }
  }
  return new RegExp(`${source}$`);
}

function parsePattern(rawLine: string): IgnorePattern | null {
  const line = rawLine.endsWith("\r") ? rawLine.slice(0, -1) : rawLine;
  if (line.trim() === "" || line.startsWith("#")) {
    return null;
  }

  const directoryOnly = line.endsWith("/") && !isEscapedAt(line, line.length - 1);
  const withoutTrailingSlash = directoryOnly ? line.slice(0, -1) : line;
  const anchored = withoutTrailingSlash.startsWith("/") && !isEscapedAt(withoutTrailingSlash, 0);
  const pattern = anchored ? withoutTrailingSlash.slice(1) : withoutTrailingSlash;
  if (pattern.length === 0) {
    return null;
  }

  const hasSlash = hasUnescapedSlash(pattern);
  const match = globToRegExp(pattern);
  if (hasSlash || anchored) {
    return { directoryOnly, match: (relPath) => match.test(relPath) };
  }

  return {
    directoryOnly,
    match: (relPath) => relPath.split("/").some((segment) => match.test(segment)),
  };
}

function readPatterns(filePath: string): IgnorePattern[] {
  try {
    return fs
      .readFileSync(filePath, "utf8")
      .split("\n")
      .map(parsePattern)
      .filter((pattern): pattern is IgnorePattern => pattern !== null);
  } catch (error) {
    if (error instanceof Error && "code" in error && error.code === "ENOENT") {
      return [];
    }
    throw error;
  }
}

export function createGitIgnoreMatcher(worktreeRoot: string, gitDir: string): GitIgnoreMatcher {
  const patterns = [
    ...readPatterns(path.join(worktreeRoot, ".gitignore")),
    ...readPatterns(path.join(gitDir, "info", "exclude")),
  ];

  return {
    isIgnored(relPath, isDirectory) {
      const parts = relPath.split("/");
      for (let end = parts.length; end > 0; end -= 1) {
        const candidate = parts.slice(0, end).join("/");
        const candidateIsDirectory = end < parts.length || isDirectory;
        for (const pattern of patterns) {
          if (pattern.directoryOnly && !candidateIsDirectory) {
            continue;
          }
          if (pattern.match(candidate)) {
            return true;
          }
        }
      }
      return false;
    },
  };
}

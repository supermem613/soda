import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  globToRegex
} from "./chunk-RU7DOJJ5.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";

// src/commands/pathargs.ts
import path from "node:path";
function hasWildcard(arg) {
  return arg.includes("*") || arg.includes("?") || arg.includes("...");
}
function expandPathArgs(args, opened, cwdAbs) {
  const expanded = [];
  const unmatched = [];
  for (const arg of args) {
    if (arg === ".") {
      const matches2 = opened.filter((o) => isPathWithin(o.abs, cwdAbs));
      if (matches2.length === 0) {
        unmatched.push(arg);
        continue;
      }
      for (const m of matches2) {
        expanded.push(m.abs);
      }
      continue;
    }
    if (!hasWildcard(arg)) {
      const depotRel = depotLiteralRel(arg);
      if (depotRel !== null) {
        if (opened.some((o) => normalizeRel(o.rel) === normalizeRel(depotRel))) {
          expanded.push(arg);
          continue;
        }
        if (opened.some((o) => normalizeRel(o.rel) !== normalizeRel(depotRel) && isRelWithin(o.rel, depotRel))) {
          throwDirectorySelectorError(arg);
        }
        expanded.push(arg);
        continue;
      }
      const argAbs = path.resolve(cwdAbs, arg);
      if (opened.some((o) => normalizePath(o.abs) === normalizePath(argAbs))) {
        expanded.push(arg);
        continue;
      }
      const openedUnderArg = opened.some((o) => normalizePath(o.abs) !== normalizePath(argAbs) && isPathWithin(o.abs, argAbs));
      let argStats;
      if (!openedUnderArg) {
        try {
          argStats = fs.statSync(argAbs, { throwIfNoEntry: false });
        } catch {
          argStats = void 0;
        }
      }
      if (openedUnderArg || argStats?.isDirectory()) {
        throwDirectorySelectorError(arg);
      }
      expanded.push(arg);
      continue;
    }
    const pattern = arg.replace(/^\/\/depot\//, "");
    const re = globToRegex(pattern);
    const matches = opened.filter((o) => re.test(o.rel));
    if (matches.length === 0) {
      unmatched.push(arg);
      continue;
    }
    for (const m of matches) {
      expanded.push(m.abs);
    }
  }
  return { expanded, unmatched };
}
function isPathWithin(abs, cwdAbs) {
  const rel = path.relative(cwdAbs, abs);
  return rel === "" || !rel.startsWith("..") && !path.isAbsolute(rel);
}
function isRelWithin(relPath, parentRel) {
  const child = normalizeRel(relPath);
  const parent = normalizeRel(parentRel);
  return child.startsWith(`${parent}/`);
}
function depotLiteralRel(arg) {
  if (!arg.startsWith("//depot/")) {
    return null;
  }
  return arg.slice("//depot/".length);
}
function selectorHint(arg) {
  const depotRel = depotLiteralRel(arg);
  const raw = depotRel ?? arg;
  const normalized = raw.replace(/\\/g, "/").replace(/\/+$/g, "");
  return `${normalized}/...`;
}
function throwDirectorySelectorError(arg) {
  throw new SodaError({
    sdMessage: `soda: ${arg} is a directory, not a file selector.`,
    hint: `Use ${selectorHint(arg)} to select files under it, or name a file.`
  });
}
function normalizeRel(relPath) {
  const canonical = relPath.replace(/\\/g, "/").replace(/^\/+/, "").replace(/\/+$/g, "").normalize("NFC");
  return process.platform === "win32" ? canonical.toLowerCase() : canonical;
}
function normalizePath(abs) {
  const canonical = abs.split("\\").join("/").normalize("NFC");
  return process.platform === "win32" ? canonical.toLowerCase() : canonical;
}

export {
  expandPathArgs
};

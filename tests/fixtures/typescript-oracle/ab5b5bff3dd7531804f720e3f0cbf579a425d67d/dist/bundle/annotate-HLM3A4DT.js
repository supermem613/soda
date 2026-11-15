import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  parsePorcelainBlame
} from "./chunk-FNPWLETH.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  repoRelative,
  resolveFileArg,
  runReadCommand
} from "./chunk-IPXSZ7BA.js";
import {
  pal,
  resolveRev,
  splitPathRev
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/annotate.ts
function registerAnnotate(globals) {
  return async (target) => {
    return runReadCommand("annotate", globals, async (ctx) => {
      const rs = new ResultSet("annotate");
      const { path: pathPart, rev } = splitPathRev(target);
      const rel = repoRelative(resolveFileArg(pathPart, ctx), ctx);
      let resolvedRev;
      if (rev) {
        const sha = resolveRev(rev, ctx.repoRoot);
        if (!sha) {
          throw new SodaError({ sdMessage: `soda: cannot resolve revision @${rev}` });
        }
        resolvedRev = sha;
      }
      const result = pal.blame.revPath({ cwd: ctx.repoRoot, repoRelPath: rel, rev: resolvedRev });
      if (result.status !== 0) {
        const detail = (result.stderr || result.stdout || "unknown git blame error").trim();
        throw new SodaError({ sdMessage: `soda: cannot annotate ${rel}: ${detail}` });
      }
      for (const rec of parsePorcelainBlame(result.stdout)) {
        rs.addRecord(
          [
            { tag: "line", value: rec.line },
            { tag: "sha", value: rec.commit },
            { tag: "author", value: rec.author },
            { tag: "email", value: rec.email },
            { tag: "date", value: toIsoDate(rec.date) },
            { tag: "summary", value: rec.summary }
          ],
          `${rec.commit.substring(0, 8)} ${String(rec.line).padStart(4)} ${rec.author}`
        );
      }
      return rs;
    });
  };
}
function toIsoDate(authorTime) {
  if (!authorTime) {
    return "";
  }
  const seconds = Number(authorTime);
  if (!Number.isFinite(seconds)) {
    return authorTime;
  }
  return new Date(seconds * 1e3).toISOString();
}
export {
  registerAnnotate
};

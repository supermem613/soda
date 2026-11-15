import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  runReadCommand
} from "./chunk-IPXSZ7BA.js";
import {
  pal,
  resolveCommit
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/describe.ts
function registerDescribe(globals) {
  return async (cls) => {
    return runReadCommand("describe", globals, async (ctx) => {
      const rs = new ResultSet("describe");
      for (const cl of cls) {
        const sha = resolveCommit(cl, ctx.repoRoot);
        if (!sha) {
          rs.addRecord(
            [{ tag: "error", value: `unknown changelist ${cl}` }],
            `Change ${cl} unknown.`
          );
          continue;
        }
        const r = pal.commit.show(["--no-color", "--name-status", "--patch", sha], ctx.repoRoot);
        if (r.status !== 0) {
          rs.addRecord(
            [{ tag: "error", value: `unknown changelist ${cl}` }],
            `Change ${cl} unknown.`
          );
          continue;
        }
        const text = `Change ${sha} by soda on ${(/* @__PURE__ */ new Date()).toISOString()}

${r.stdout}`;
        rs.addRecord(
          [
            { tag: "cl", value: sha },
            { tag: "commit", value: sha },
            { tag: "body", value: r.stdout }
          ],
          text
        );
      }
      return rs;
    });
  };
}
export {
  registerDescribe
};

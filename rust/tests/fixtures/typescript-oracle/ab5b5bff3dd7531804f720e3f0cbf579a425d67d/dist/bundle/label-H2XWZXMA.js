import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  runCommand,
  runReadCommand
} from "./chunk-IPXSZ7BA.js";
import {
  pal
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

// src/commands/label.ts
function registerLabel(globals) {
  return async (name, cmdOpts) => {
    return runCommand("label", globals, async (ctx) => {
      if (!name) {
        throw new SodaError({ sdMessage: "Usage: label [delete] <name> [-d <annotated-msg>]" });
      }
      const rs = new ResultSet("label");
      if (cmdOpts.delete) {
        const r2 = pal.refs.tagDelete(name, ctx.repoRoot);
        if (r2.status !== 0) {
          throw new SodaError({ sdMessage: `soda: could not delete label ${name}: ${r2.stderr.trim()}` });
        }
        rs.addRecord(
          [{ tag: "label", value: name }, { tag: "action", value: "deleted" }],
          `Label ${name} deleted.`
        );
        return rs;
      }
      const r = cmdOpts.message ? pal.refs.tagAnnotated(name, cmdOpts.message, ctx.repoRoot) : pal.refs.tagCreate(name, ctx.repoRoot);
      if (r.status !== 0) {
        throw new SodaError({ sdMessage: `soda: could not create label ${name}: ${r.stderr.trim()}` });
      }
      rs.addRecord(
        [
          { tag: "label", value: name },
          { tag: "action", value: cmdOpts.message ? "created-annotated" : "created" }
        ],
        `Label ${name} created.`
      );
      return rs;
    });
  };
}
function registerLabels(globals) {
  return async (pattern) => {
    return runReadCommand("labels", globals, async (ctx) => {
      const rs = new ResultSet("labels");
      const r = pal.refs.tagList(pattern, ctx.repoRoot);
      if (r.status !== 0) {
        throw new SodaError({ sdMessage: `soda: could not list labels: ${r.stderr.trim()}` });
      }
      for (const line of r.stdout.split(/\r?\n/)) {
        const name = line.trim();
        if (!name) {
          continue;
        }
        rs.addRecord([{ tag: "label", value: name }], `Label ${name} ''`);
      }
      return rs;
    });
  };
}
export {
  registerLabel,
  registerLabels
};

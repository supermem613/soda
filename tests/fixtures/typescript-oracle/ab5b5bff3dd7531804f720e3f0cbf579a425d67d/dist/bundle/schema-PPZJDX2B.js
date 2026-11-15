import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  buildSchema
} from "./chunk-KDEFQEAM.js";
import "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-HXGHUAAV.js";

// src/commands/schema.ts
async function schemaCommand(pathArgs, opts, cliVersion, host) {
  const catalog = buildSchema(cliVersion, pathArgs, opts.summary ?? false);
  host.out(JSON.stringify({ ...catalog, timingMs: Math.round(performance.now()) }) + "\n");
}
export {
  schemaCommand
};

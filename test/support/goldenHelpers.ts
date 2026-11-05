import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..", "..");
const DIST_CLI = path.join(REPO_ROOT, "dist", "cli.js");

export function distAvailable(): boolean {
  return fs.existsSync(DIST_CLI);
}

export interface NormalizeContext {
  cwd: string;
  home?: string;
  user?: string;
  host?: string;
}

export function normalize(s: string, ctx: NormalizeContext): string {
  let out = s;
  for (const [needle, token] of [
    ...(ctx.home ? [[ctx.home, "<HOME>"] as const] : []),
    [ctx.cwd, "<CWD>"] as const,
  ]) {
    out = replaceAll(out, needle, token);
    out = replaceAll(out, needle.replace(/\\/g, "/"), token);
    out = replaceAll(out, needle.replace(/\\/g, "\\\\"), token);
  }
  out = out.replace(/<CWD>([\\/][^\s"']*)/g, (_m, rest: string) => "<CWD>" + rest.replace(/\\/g, "/").replace(/\/+/g, "/"));
  out = out.replace(/<HOME>([\\/][^\s"']*)/g, (_m, rest: string) => "<HOME>" + rest.replace(/\\/g, "/").replace(/\/+/g, "/"));
  out = replaceAll(out, `"name":"${path.basename(ctx.cwd)}"`, '"name":"<CWD_BASENAME>"');
  const user = ctx.user ?? os.userInfo().username;
  const host = ctx.host ?? os.hostname();
  if (user) {
    out = replaceAll(out, `"user":"${user}"`, '"user":"<USER>"');
    out = out.replace(/^(User:)\s+.+$/m, "$1 <USER>");
  }
  if (host) {
    out = replaceAll(out, `"host":"${host}"`, '"host":"<HOST>"');
    out = out.replace(/^(Host:)\s+.+$/m, "$1 <HOST>");
  }
  out = out.replace(/^(Server date:)\s+.+$/m, "$1 <TS>");
  out = out.replace(/"serverDate":"[^"]+"/g, '"serverDate":"<TS>"');
  out = out.replace(/"timingMs":\d+/g, '"timingMs":<MS>');
  out = out.replace(/"id":"s-[0-9a-hjkmnp-tv-z]{10}"/g, '"id":"<SHELFID>"');
  out = out.replace(/"cliVersion":"\d+\.\d+\.\d+[^"]*"/g, '"cliVersion":"<VER>"');
  out = out.replace(/Node \d+\.\d+\.\d+/g, "Node <VER>");
  out = out.replace(/"(snapshotToken|sodaStateToken)":"[0-9a-f]+"/g, '"$1":"<TOKEN>"');
  out = out.replace(/"(sourceToken|regionId|regionRef)":"[0-9a-f]{64}"/g, '"$1":"<TOKEN>"');
  out = out.replace(/"id":"[0-9a-f]{64}"/g, '"id":"<ID64>"');
  out = out.replace(/\b([Cc]hange\s+)[0-9a-f]{4,12}(\.\d+)/g, "$1<CL>$2");
  out = out.replace(/"[0-9a-f]{4}\.\d+"/g, '"<CL>"');
  out = out.replace(/\b[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\b/gi, "<UUID>");
  out = out.replace(/\b[0-9a-f]{40}\b/g, "<SHA40>");
  out = out.replace(/\b[0-9a-f]{12}\b/g, "<SHA12>");
  out = out.replace(/\b[0-9a-f]{7,11}\b/g, "<SHA>");
  out = out.replace(/\b\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?\b/g, "<TS>");
  out = out.replace(/\b\d{4}\/\d{2}\/\d{2} \d{2}:\d{2}:\d{2}\b/g, "<TS>");
  out = out.replace(
    /(?:Sun|Mon|Tue|Wed|Thu|Fri|Sat) \w{3} \d{2} \d{4} \d{2}:\d{2}:\d{2} GMT[+-]\d{4}(?: \([^)]+\))?/g,
    "<TS>",
  );
  out = out.replace(
    /(?:Sun|Mon|Tue|Wed|Thu|Fri|Sat) \w{3} +\d{1,2} \d{2}:\d{2}:\d{2} \d{4} [+-]\d{4}/g,
    "<TS>",
  );
  out = out.replace(/\r\n/g, "\n");
  return out;
}

function replaceAll(s: string, from: string, to: string): string {
  if (from === "") {
    return s;
  }
  return s.split(from).join(to);
}

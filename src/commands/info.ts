import os from "node:os";
import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { readHeadDirect } from "../git/head.js";
import { sodaHome } from "../sidecar/paths.js";

/**
 * sd info — print client / server / user info. We synthesize fields that map
 * cleanly to a git repo. Server-side fields (Server address, Server version,
 * Server license) are reported as "soda-on-git/<version>" surrogates.
 */
export function registerInfo(globals: SdGlobalOpts) {
  return async () => {
    return runCommand("info", globals, async (ctx) => {
      const head = readHeadDirect(ctx.repoRoot);
      const lines: string[] = [];
      lines.push(`User name: ${os.userInfo().username}`);
      lines.push(`Client name: ${ctx.wtName}`);
      lines.push(`Client host: ${os.hostname()}`);
      lines.push(`Client root: ${ctx.repoRoot}`);
      lines.push(`Current directory: ${process.cwd()}`);
      lines.push(`Client address: 127.0.0.1`);
      lines.push(`Server address: soda-on-git`);
      lines.push(`Server root: ${sodaHome()}`);
      lines.push(`Server date: ${new Date().toString()}`);
      lines.push(`Server version: soda-on-git/${ctx.meta.version}`);
      lines.push(`Server license: internal use`);
      lines.push(`Case Handling: ${process.platform === "win32" ? "insensitive" : "sensitive"}`);
      lines.push(`Repo origin: ${ctx.meta.originUrl ?? "<none>"}`);
      lines.push(`HEAD: ${head.sha ?? "<unborn>"}`);
      lines.push(`HEAD ref: ${head.ref ?? "<detached>"}`);

      const rs = new ResultSet("info");
      rs.addRecord(
        [
          { tag: "userName", value: os.userInfo().username },
          { tag: "clientName", value: ctx.wtName },
          { tag: "clientHost", value: os.hostname() },
          { tag: "clientRoot", value: ctx.repoRoot },
          { tag: "currentDirectory", value: process.cwd() },
          { tag: "serverAddress", value: "soda-on-git" },
          { tag: "serverRoot", value: sodaHome() },
          { tag: "serverVersion", value: `soda-on-git/${ctx.meta.version}` },
          { tag: "caseHandling", value: process.platform === "win32" ? "insensitive" : "sensitive" },
          { tag: "repoOrigin", value: ctx.meta.originUrl ?? "" },
          { tag: "head", value: head.sha ?? "" },
          { tag: "headRef", value: head.ref ?? "" },
        ],
        lines.join("\n"),
      );
      return rs;
    });
  };
}

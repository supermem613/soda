import os from "node:os";
import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { readHeadDirect } from "../git/head.js";
import { sodaHome } from "../sidecar/paths.js";

/**
 * sd info — report the git-native workspace context: user identity, workspace
 * and repo root, the soda sidecar home, and current HEAD. Every field maps
 * directly to the git repo in the current working directory. There is no
 * Source Depot server behind soda, so no server address/license is reported.
 */
export function registerInfo(globals: SdGlobalOpts) {
  return async () => {
    return runCommand("info", globals, async (ctx) => {
      const head = readHeadDirect(ctx.repoRoot);
      const user = os.userInfo().username;
      const host = os.hostname();
      const caseHandling = process.platform === "win32" ? "insensitive" : "sensitive";
      const version = `soda/${ctx.meta.version}`;

      const lines: string[] = [];
      lines.push(`User: ${user}`);
      lines.push(`Workspace: ${ctx.wtName}`);
      lines.push(`Host: ${host}`);
      lines.push(`Repo root: ${ctx.repoRoot}`);
      lines.push(`Current directory: ${process.cwd()}`);
      lines.push(`soda home: ${sodaHome()}`);
      lines.push(`soda version: ${version}`);
      lines.push(`Case Handling: ${caseHandling}`);
      lines.push(`Repo origin: ${ctx.meta.originUrl ?? "<none>"}`);
      lines.push(`HEAD: ${head.sha ?? "<unborn>"}`);
      lines.push(`HEAD ref: ${head.ref ?? "<detached>"}`);

      const rs = new ResultSet("info");
      rs.addRecord(
        [
          { tag: "user", value: user },
          { tag: "workspace", value: ctx.wtName },
          { tag: "host", value: host },
          { tag: "repoRoot", value: ctx.repoRoot },
          { tag: "currentDirectory", value: process.cwd() },
          { tag: "sodaHome", value: sodaHome() },
          { tag: "sodaVersion", value: version },
          { tag: "caseHandling", value: caseHandling },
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

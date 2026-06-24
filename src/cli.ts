#!/usr/bin/env node

import { classifyCliDispatch, loadCliRoute } from "./cli/dispatch.js";

const dispatch = classifyCliDispatch(process.argv.slice(2));

if (dispatch.kind === "route") {
  const { runCliRoute } = await loadCliRoute(dispatch.route);
  await runCliRoute(dispatch.globals, dispatch.remaining);
} else {
  const { runMainCli } = await import("./cli-main.js");
  await runMainCli(dispatch.globals, dispatch.remaining);
}

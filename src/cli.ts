#!/usr/bin/env node

import { runCli } from "./cli/runCli.js";
import { productionHost } from "./platform/host.js";

const code = await runCli(process.argv.slice(2), productionHost);
process.exitCode = code;

#!/usr/bin/env node

import { runCli } from "./cli/runCli.js";
import { productionHost } from "./platform/host.js";
import { installRealGitBackend } from "./platform/realGitBackend.js";

// The git boundary requires an explicit backend. Install the real one before
// any command runs so production never depends on a silent real-git fallback.
installRealGitBackend();

const code = await runCli(process.argv.slice(2), productionHost, {}, { exclusiveProcess: true });
process.exitCode = code;

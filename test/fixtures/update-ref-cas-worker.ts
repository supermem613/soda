import { parentPort, workerData } from "node:worker_threads";
import { pal } from "../../src/git/pal.js";
import { installRealGitBackend } from "../../src/platform/realGitBackend.js";

interface UpdateRefWorkerData {
  repo: string;
  ref: string;
  newTip: string;
  oldTip: string;
}

const port = parentPort;
if (!port) {
  throw new Error("update-ref CAS worker requires a parent port");
}

const data: UpdateRefWorkerData = workerData;
installRealGitBackend();
port.postMessage({ ready: true });
port.once("message", () => {
  try {
    pal.refs.updateRefCas(data.ref, data.newTip, data.oldTip, data.repo);
    port.postMessage({ ok: true });
  } catch (error) {
    port.postMessage({
      ok: false,
      error: error instanceof Error ? error.message : String(error),
    });
  }
});

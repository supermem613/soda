import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  depotToRepoRel
} from "./chunk-IPXSZ7BA.js";

// src/commands/conflictView.ts
function liveOwners(pending, path) {
  const owners = [];
  for (const [cl, ch] of Object.entries(pending.changelists)) {
    if (ch.files.some((f) => depotToRepoRel(f.depotPath) === path)) {
      owners.push(cl);
    }
  }
  return owners;
}
function conflictOwners(pending, c) {
  const live = liveOwners(pending, c.path);
  return live.length > 0 ? live : c.cls;
}

export {
  conflictOwners
};

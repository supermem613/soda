import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  isRuntimeFunction
} from "./chunk-2XO6535U.js";

// src/platform/hostFs.ts
import nodeFs from "node:fs";
var activeFs = nodeFs;
function getHostFs() {
  return activeFs;
}
function isRealHostFs() {
  return activeFs === nodeFs;
}
var fs = (
  /* SAFETY: asserted as HostFs. */
  new Proxy(
    /* SAFETY: asserted as HostFs. */
    {},
    {
      get(_t, prop) {
        const value = activeFs[
          /* SAFETY: asserted as keyof HostFs. */
          prop
        ];
        if (!isRuntimeFunction(value)) {
          return value;
        }
        return Function.prototype.bind.call(value, activeFs);
      }
    }
  )
);

export {
  getHostFs,
  isRealHostFs,
  fs
};

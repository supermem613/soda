import nodeFs from "node:fs";
import { isRuntimeFunction } from "../domain/runtime-type.js";

export type HostFs = typeof nodeFs;

let activeFs: HostFs = nodeFs;

export function setHostFs(backend: HostFs | null): void {
  activeFs = backend ?? nodeFs;
}

export function getHostFs(): HostFs {
  return activeFs;
}

/**
 * True when the active backend is node's real filesystem.
 *
 * Callers that want descriptor-level reads must gate on this rather than
 * probing for `openSync`/`readSync`. A test backend can inherit node's own fd
 * functions while holding file contents virtually, so those functions being
 * present does not mean a descriptor read would find the file.
 */
export function isRealHostFs(): boolean {
  return activeFs === nodeFs;
}

export const fs: HostFs = /* SAFETY: asserted as HostFs. */ new Proxy(/* SAFETY: asserted as HostFs. */ {} as HostFs, {
  get(_t, prop) {
    const value = activeFs[/* SAFETY: asserted as keyof HostFs. */ prop as keyof HostFs];
    if (!isRuntimeFunction(value)) {
      return value;
    }
    return Function.prototype.bind.call(value, activeFs);
  },
}) as HostFs;

import nodeFs from "node:fs";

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

export const fs: HostFs = new Proxy({} as HostFs, {
  get(_t, prop) {
    const value = Reflect.get(activeFs as object, prop);
    return typeof value === "function" ? value.bind(activeFs) : value;
  },
}) as HostFs;

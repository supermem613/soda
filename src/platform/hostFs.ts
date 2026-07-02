import nodeFs from "node:fs";

export type HostFs = typeof nodeFs;

let activeFs: HostFs = nodeFs;

export function setHostFs(backend: HostFs | null): void {
  activeFs = backend ?? nodeFs;
}

export function getHostFs(): HostFs {
  return activeFs;
}

export const fs: HostFs = new Proxy({} as HostFs, {
  get(_t, prop) {
    const value = Reflect.get(activeFs as object, prop);
    return typeof value === "function" ? value.bind(activeFs) : value;
  },
}) as HostFs;

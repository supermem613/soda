import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { commandNotImplemented } from "../errors.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * Generic stub for commands soda intentionally does not implement.
 * Always throws commandNotImplemented so callers detect missing capability.
 */
export function registerStubRefuse(name: string, globals: SdGlobalOpts) {
  return async () => {
    return runCommand(name, globals, async () => {
      throw commandNotImplemented(name);
    });
  };
}

void ResultSet;

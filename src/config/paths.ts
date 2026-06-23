import os from "node:os";
import path from "node:path";

export function profileDir(homeDir = os.homedir()): string {
  if (!homeDir) {
    throw new Error("soda: cannot resolve the user profile directory.");
  }
  return path.join(homeDir, ".sd");
}

export function profileConfigPath(homeDir?: string): string {
  return path.join(profileDir(homeDir), "config.json");
}

export function workspaceConfigPath(workspaceDir: string): string {
  return path.join(workspaceDir, "config.json");
}

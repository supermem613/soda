export type OpenAction = "edit" | "add" | "delete" | "branch" | "integrate";

export type OutputFormat = "text" | "ztag" | "json" | "marshal";

export interface OpenedFile {
  workspacePath: string;
  depotPath: string;
  action: OpenAction;
  type: string;
  haveRev: string;
  openedAt: string;
  /**
   * True when this entry was created by auto-discovery from git status,
   * not by an explicit sd edit/add/delete. Auto entries live exclusively
   * in the default changelist and are cleaned up when the underlying git
   * change disappears. Promoted to false the moment the user makes any
   * explicit move ("sd edit -c 123 file" or "sd reopen -c 123 file").
   */
  auto?: boolean;
}

export interface PendingChangelist {
  description: string;
  files: OpenedFile[];
  createdAt: string;
  updatedAt: string;
}

export interface PendingState {
  version: 1;
  changelists: Record<string, PendingChangelist>;
}

export interface SidecarState {
  version: 1;
  lastKnownHEAD: string | null;
  lastReconcileAt: string | null;
}

export interface RevmapState {
  version: 1;
  clToSha: Record<string, string>;
  shaToCl: Record<string, string>;
}

export interface RepoMeta {
  version: 1;
  repoId: string;
  repoPath: string;
  originUrl: string | null;
  firstCommitSha: string | null;
  createdAt: string;
  lastUsed: string;
  clonePrefix: string;
}

export interface ShelfMeta {
  version: 1;
  cl: string;
  description: string;
  shelvedAt: string;
  files: { workspacePath: string; depotPath: string; action: OpenAction; type: string }[];
}

export interface SdGlobalOpts {
  outputFormat: OutputFormat;
  client?: string;
  user?: string;
  port?: string;
  password?: string;
  workingDir?: string;
  iniFile?: string;
  maxResults?: number;
  verbose?: boolean;
}

export const DEFAULT_CL = "default";

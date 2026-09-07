/** Context soda sends to the published grits `git` PAL. Matches PalSlotContext. */
export type GritsPalContext = {
  repositoryPath?: string;
  stdin?: string;
  path?: string;
  paths?: readonly string[];
  ref?: string;
  rev?: string;
  otherRev?: string;
  name?: string;
  message?: string;
  oldId?: string;
  newId?: string;
  tree?: string;
  parents?: readonly string[];
  target?: string;
  dest?: string;
};

export type GritsGitSlot = (context?: GritsPalContext) => Promise<string>;

export type GritsGit = {
  readonly [slot: string]: GritsGitSlot | undefined;
};

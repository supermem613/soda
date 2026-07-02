import { SodaError } from "../errors.js";
import { pal } from "../git/pal.js";

export function assertNoStagedIndexChange(depot: string, rel: string, repoRoot: string): void {
  const staged = pal.diff.cachedQuiet(rel, repoRoot);
  if (staged.status === 1) {
    throw new SodaError({
      sdMessage: `${depot} - has staged changes in the git index.`,
      hint: `git reset HEAD ${rel} first.`,
    });
  }
}

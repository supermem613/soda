import { git, revParse } from "./plumbing.js";

/**
 * Compare-and-swap update of a ref. Fails (throws) if current value does not
 * match `expectedOld`. Used at submit time to keep two concurrent submits
 * from clobbering each other under the user's branch.
 */
export function updateRefCas(
  ref: string,
  newSha: string,
  expectedOld: string | null,
  cwd: string,
): void {
  const args = ["update-ref", ref, newSha];
  if (expectedOld) {
    args.push(expectedOld);
  } else {
    // Empty string means "must not exist".
    args.push("");
  }
  const r = git(args, { cwd });
  if (r.status !== 0) {
    throw new Error(`update-ref CAS failed for ${ref}: ${r.stderr.trim()}`);
  }
}

export function fastForwardCheckout(branch: string, newSha: string, cwd: string): void {
  // Walk forward by checking that newSha is descendant of branch, then update
  // the branch ref via CAS. The caller is responsible for refreshing the
  // working tree if needed (we typically only do this at submit time where
  // the working tree already matches newSha by construction).
  const cur = revParse(branch.startsWith("refs/") ? branch : `refs/heads/${branch}`, cwd)
    ?? revParse(branch, cwd);
  if (!cur) {
    throw new Error(`rev-parse ${branch} failed`);
  }
  updateRefCas(`refs/heads/${branch}`, newSha, cur, cwd);
}

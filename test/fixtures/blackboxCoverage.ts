import { JOURNAL_CAPTURE_EXEMPT } from "../../src/journal/captureContract.js";

function normalizeCaptureExempt(value: string | readonly [string, string]): string {
  return typeof value === "string" ? value : value[0];
}

export const CAPTURE_EXEMPT = new Set<string>(
  [...JOURNAL_CAPTURE_EXEMPT]
    .map((value) => normalizeCaptureExempt(value))
    .filter((command) => command !== "blackbox"),
);

export const CAPTURED_SAMPLES: ReadonlyMap<string, readonly string[]> = new Map([
  ["abort", ["abort"]],
  ["apply", ["apply", "nonexistent.dpk"]],
  ["change", ["change", "tmp-cl"]],
  ["changes", ["changes"]],
  ["chunk", ["chunk", "README.md:1-1"]],
  ["chunks", ["chunks"]],
  ["config", ["config", "list"]],
  ["conflicts", ["conflicts"]],
  ["continue", ["continue"]],
  ["clone", ["clone", "missing-remote", "README.md"]],
  ["connect", ["connect", "missing-remote"]],
  ["describe", ["describe", "999"]],
  ["diff", ["diff"]],
  ["filelog", ["filelog", "README.md"]],
  ["files", ["files", "*"]],
  ["init", ["init", "blackbox-init-sample"]],
  ["label", ["label", "tmp-label"]],
  ["labels", ["labels"]],
  ["log", ["log"]],
  ["materialize", ["materialize", "README.md"]],
  ["merge", ["merge"]],
  ["opened", ["opened"]],
  ["recovery", ["recovery", "scan"]],
  ["pack", ["pack", "default"]],
  ["print", ["print", "nonexistent"]],
  ["pull", ["pull", "-n"]],
  ["push", ["push", "-n"]],
  ["reopen", ["reopen", "README.md"]],
  ["resolve", ["resolve", "README.md"]],
  ["restore", ["restore", "README.md@HEAD"]],
  ["revert", ["revert", "README.md"]],
  ["shelve", ["shelve"]],
  ["sidequest", ["sidequest"]],
  ["stream", ["stream"]],
  ["submit", ["submit"]],
  ["undo", ["undo", "missing-event"]],
  ["redo", ["redo", "missing-event"]],
  ["sync", ["sync", "-n"]],
  ["unshelve", ["unshelve"]],
  ["vdiff", ["vdiff", "--html", "vdiff-coverage.html"]],
]);

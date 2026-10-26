import { JOURNAL_CAPTURE_EXEMPT } from "../../src/journal/captureContract.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

function normalizeCaptureExempt(value: string | readonly [string, string]): string {
  return isRuntimeString(value) ? value : value[0];
}

export const CAPTURE_EXEMPT = new Set<string>(
  [...JOURNAL_CAPTURE_EXEMPT]
    .map((value) => normalizeCaptureExempt(value)),
);

export const CAPTURED_SAMPLES: ReadonlyMap<string, readonly string[]> = new Map([
  ["add", ["add", "README.md"]],
  ["abort", ["abort"]],
  ["apply", ["apply", "nonexistent.dpk"]],
  ["annotate", ["annotate", "README.md"]],
  ["change", ["change", "tmp-cl"]],
  ["chunk", ["chunk", "README.md:1-1"]],
  ["chunks", ["chunks"]],
  ["config", ["config", "list"]],
  ["conflicts", ["conflicts"]],
  ["continue", ["continue"]],
  ["clone", ["clone", "missing-remote", "README.md"]],
  ["clean", ["clean", "-n"]],
  ["connect", ["connect", "missing-remote"]],
  ["describe", ["describe", "999"]],
  ["filelog", ["filelog", "README.md"]],
  ["files", ["files", "*"]],
  ["init", ["init", "journal-init-sample"]],
  ["label", ["label", "tmp-label"]],
  ["labels", ["labels"]],
  ["history", ["history"]],
  ["hooks", ["hooks", "status"]],
  ["materialize", ["materialize", "README.md"]],
  ["merge", ["merge"]],
  ["recovery", ["recovery", "scan"]],
  ["repair", ["repair", "-n"]],
  ["report", ["report", "create"]],
  ["pack", ["pack", "default"]],
  ["print", ["print", "nonexistent"]],
  ["pull", ["pull", "-n"]],
  ["push", ["push", "-n"]],
  ["assign", ["assign", "README.md"]],
  ["resolve", ["resolve", "README.md"]],
  ["reword", ["reword", "-c", "default", "-d", "journal sample"]],
  ["rewind", ["rewind", "README.md@HEAD"]],
  ["revert", ["revert", "README.md"]],
  ["shelf", ["shelf", "list"]],
  ["sidequest", ["sidequest", "list"]],
  ["stream", ["stream"]],
  ["submit", ["submit"]],
  ["unsubmit", ["unsubmit"]],
  ["undo", ["undo", "missing-event"]],
  ["redo", ["redo", "missing-event"]],
  ["sync", ["sync", "-n"]],
  ["tdiff", ["tdiff"]],
  ["vdiff", ["vdiff", "-o", "vdiff-coverage.html"]],
]);

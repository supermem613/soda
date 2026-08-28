import { resolveContentReferences } from "../diff/bundleStore.js";
import type { DiffBundleStore } from "../diff/bundleStore.js";
import { expandVdiffRecords } from "../vdiff/expandDiff.js";
import type { NormalizedVdiffRecord, VdiffRecord } from "./records.js";

export function normalizeVdiffRecords(
  records: VdiffRecord[],
  bundleStore?: DiffBundleStore,
): NormalizedVdiffRecord[] {
  return /* SAFETY: asserted as NormalizedVdiffRecord[]. */ expandVdiffRecords(resolveContentReferences(records, bundleStore)) as NormalizedVdiffRecord[];
}

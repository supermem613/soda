export interface FingerprintDifference {
  added: string[];
  removed: string[];
}

export function diffFingerprints(
  before: readonly string[],
  after: readonly string[],
): FingerprintDifference;

export type TdiffCapabilityTier =
  | "parity-now"
  | "acceptable-degradation"
  | "browser-only"
  | "intentionally-deferred";

export interface TdiffCapability {
  capability: string;
  tier: TdiffCapabilityTier;
  detail: string;
}

export const TDIFF_CAPABILITIES: readonly TdiffCapability[] = [
  {
    capability: "sources",
    tier: "parity-now",
    detail: "Captured JSON, DPK, working tree, changelist, commit, stream, and history sources.",
  },
  {
    capability: "mutations",
    tier: "parity-now",
    detail: "The seven review actions use the same handleVdiffAction mutation funnel.",
  },
  {
    capability: "normalized-records",
    tier: "parity-now",
    detail: "Both renderers consume the same normalizeVdiffRecords output.",
  },
  {
    capability: "non-tty",
    tier: "acceptable-degradation",
    detail: "Piped and CI usage renders deterministic read-only text and exposes no mutation controls.",
  },
  {
    capability: "browser-layout",
    tier: "browser-only",
    detail: "Browser pane resizing and persisted browser layout are not terminal concepts.",
  },
];

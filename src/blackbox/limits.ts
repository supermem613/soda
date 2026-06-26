// These low-cost local defaults can move to user config without changing callers.
export const RING_MAX_BYTES = 64 * 1024 * 1024;

// Segment rotation stays small enough for quick reads and simple deletion.
export const SEGMENT_MAX_BYTES = 4 * 1024 * 1024;

// Command output previews must stay bounded so recording cannot dominate command cost.
export const OUTPUT_PREVIEW_CAP_BYTES = 32 * 1024;

export interface PersistentStoreAuditOptions {
  repoRoot?: string;
}

export interface PersistentStoreAuditFinding {
  expectedDescriptorId: string;
  resolvedDescriptorId?: string;
  candidatePath?: string;
  reason: "missing" | "mismatched";
  source: string;
  detail?: string;
}

export interface PersistentStoreAuditResult {
  ok: boolean;
  findings: PersistentStoreAuditFinding[];
  wallMs: number;
}

export function auditPersistentStores(options?: PersistentStoreAuditOptions): Promise<PersistentStoreAuditResult>;

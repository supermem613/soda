import path from "node:path";
import { z } from "zod";
import { fs } from "../platform/hostFs.js";
import { SodaError } from "../errors.js";
import { readJsonStrict, writeJsonAtomic } from "./pending.js";
import { worktreeDir } from "./paths.js";

const receiptSchema = z.object({
  version: z.literal(1),
  operationId: z.string().min(1),
  cl: z.string().min(1),
  args: z.array(z.string()),
  commit: z.string().regex(/^(?:[a-f0-9]{40}|[a-f0-9]{64})$/),
  files: z.array(z.string()),
}).strict();

export type OwnershipSubmitReceipt = z.infer<typeof receiptSchema>;
type ReceiptContext = { workspaceDir: string; wtName: string };

export function ownershipSubmitReceiptPath(ctx: ReceiptContext): string {
  return path.join(worktreeDir(ctx.workspaceDir, ctx.wtName), "submit-receipt.json");
}

export function readOwnershipSubmitReceipt(ctx: ReceiptContext): OwnershipSubmitReceipt | null {
  const file = ownershipSubmitReceiptPath(ctx);
  if (!fs.existsSync(file)) {
    return null;
  }
  const parsed = receiptSchema.safeParse(readJsonStrict(file, null));
  if (!parsed.success) {
    throw new SodaError({
      code: "SUBMIT_RECEIPT_INVALID", sdMessage: `Invalid submitted receipt: ${file}.`,
      hint: "Preserve the receipt and inspect sd doctor before retrying submit.",
    });
  }
  return parsed.data;
}

export function writeOwnershipSubmitReceipt(ctx: ReceiptContext, receipt: OwnershipSubmitReceipt): void {
  writeJsonAtomic(ownershipSubmitReceiptPath(ctx), receiptSchema.parse(receipt));
}

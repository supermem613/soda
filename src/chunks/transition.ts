import { createHash } from "node:crypto";
import { SodaError } from "../errors.js";
import { parseOwnershipCheckpoint, parseOwnershipTransition } from "./checkpoint.js";
import type {
  OwnershipCheckpoint,
  OwnershipIndexDelta,
  OwnershipTransition,
  OwnershipTransitionFile,
} from "./checkpoint.js";
import type { OpenedFile } from "../domain/types.js";

export type OwnershipTransitionPreparation = Omit<OwnershipTransition, "version" | "files"> & {
  files: Array<{
    path: string;
    depotPath: string;
    beforeCheckpoint: OwnershipCheckpoint | null;
    afterCheckpoint: OwnershipCheckpoint | null;
    beforeOwners: string[];
    afterOwners: string[];
    workBefore?: Buffer | null;
    workDigest?: string | null;
    afterFile?: OpenedFile;
    index?: OwnershipIndexDelta;
    write?: { before: Buffer | null; after: Buffer | null };
  }>;
};

export function prepareOwnershipTransition(input: OwnershipTransitionPreparation): OwnershipTransition {
  const files = input.files.map((file) => {
    const hasWorkBefore = file.workBefore !== undefined;
    const hasWorkDigest = file.workDigest !== undefined;
    if (hasWorkBefore === hasWorkDigest) {
      throw new SodaError({
        code: "OWNERSHIP_TRANSITION_INVALID",
        sdMessage: `${file.path}: provide exactly one of workBefore or workDigest.`,
      });
    }
    const images: Record<string, string> = {};
    const remember = (bytes: Buffer) => {
      const digest = createHash("sha256").update(bytes).digest("hex");
      images[digest] = bytes.toString("base64");
      return digest;
    };
    const frame = (checkpoint: OwnershipCheckpoint | null) => {
      if (checkpoint === null) {
        return null;
      }
      const parsed = parseOwnershipCheckpoint(checkpoint);
      if (parsed.kind === "text") {
        return { ...parsed, base: remember(Buffer.from(parsed.base, "base64")),
          work: remember(Buffer.from(parsed.work, "base64")) };
      }
      return { ...parsed,
        base: parsed.base === null ? null : remember(Buffer.from(parsed.base, "base64")),
        work: parsed.work === null ? null : remember(Buffer.from(parsed.work, "base64")),
      };
    };
    const prepared: OwnershipTransitionFile = {
      path: file.path, depotPath: file.depotPath, images,
      beforeCheckpoint: frame(file.beforeCheckpoint), afterCheckpoint: frame(file.afterCheckpoint),
      beforeOwners: file.beforeOwners, afterOwners: file.afterOwners,
      workBefore: hasWorkDigest
        ? file.workDigest!
        : file.workBefore === null ? null : createHash("sha256").update(file.workBefore!).digest("hex"),
    };
    if (file.afterFile !== undefined) {
      prepared.afterFile = file.afterFile;
    }
    if (file.index !== undefined) {
      prepared.index = file.index;
    }
    if (file.write !== undefined) {
      prepared.write = {
        before: file.write.before === null ? null : remember(file.write.before),
        after: file.write.after === null ? null : remember(file.write.after),
      };
    }
    return prepared;
  });
  const transition: OwnershipTransition = { ...input, version: 1, files };
  if (input.operation === undefined) {
    delete transition.operation;
  }
  return parseOwnershipTransition(transition);
}

import { fs } from "../platform/hostFs.js";
import { SodaError } from "../errors.js";
import type { VdiffRecord } from "./records.js";
import { isObjectOrNull } from "../domain/runtime-type.js";

export function readDiffFile(diffPath: string): VdiffRecord[] {
  let text: string;
  try {
    text = fs.readFileSync(diffPath, "utf8");
  } catch (err) {
    throw new SodaError({
      sdMessage: `soda: cannot read sd diff JSON ${diffPath}: ${(/* SAFETY: asserted as Error. */ err as Error).message}`,
    });
  }
  return readDiffJson(text, diffPath);
}

export function readDiffJson(text: string, source: string): VdiffRecord[] {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch (err) {
    throw new SodaError({
      sdMessage: `soda: cannot parse sd diff JSON from ${source}: ${(/* SAFETY: asserted as Error. */ err as Error).message}`,
    });
  }
  if (!isDiffEnvelope(parsed)) {
    throw new SodaError({
      sdMessage: `soda: ${source} is not sd diff JSON output.`,
      hint: "Capture one with: sd diff > diff.json",
    });
  }
  return parsed.data;
}

export function readStdin(stream: NodeJS.ReadableStream = process.stdin): Promise<string> {
  return new Promise((resolve, reject) => {
    let text = "";
    stream.setEncoding("utf8");
    stream.on("data", (chunk: string) => {
      text += chunk;
    });
    stream.on("error", reject);
    stream.on("end", () => {
      resolve(text);
    });
  });
}

function isDiffEnvelope<TUnparsed>(value: TUnparsed): value is TUnparsed & { ok: true; command: "diff"; data: VdiffRecord[] } {
  if (!isObjectOrNull(value) || value === null) {
    return false;
  }
  const envelope = /* SAFETY: asserted as { ok?: unknown; command?: unknown; data?: unknown }. */ value as { ok?: unknown; command?: unknown; data?: unknown };
  return envelope.ok === true
    && envelope.command === "diff"
    && Array.isArray(envelope.data)
    && envelope.data.every((record) => isObjectOrNull(record) && record !== null);
}

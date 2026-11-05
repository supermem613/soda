import { createHash } from "node:crypto";
import { isRuntimeString } from "../domain/runtime-type.js";
import { fs } from "../platform/hostFs.js";

function isErrnoException(error: Error): error is NodeJS.ErrnoException {
  return "code" in error && isRuntimeString(error.code);
}

export async function ownershipWorkDigest(path: string, metadataOnly = false): Promise<string | null> {
  const hash = createHash("sha256");
  let stream: ReturnType<typeof fs.createReadStream> | undefined;
  try {
    if (metadataOnly) {
      const stat = fs.lstatSync(path);
      if (stat.isSymbolicLink()) {
        return hash.update("symlink\0").update(fs.readlinkSync(path, { encoding: "buffer" })).digest("hex");
      }
      if (stat.isDirectory()) {
        return hash.update("directory\0").digest("hex");
      }
    }
    stream = fs.createReadStream(path);
    for await (const chunk of stream) {
      hash.update(chunk);
    }
    return hash.digest("hex");
  } catch (error) {
    stream?.destroy();
    if (error instanceof Error && isErrnoException(error) && error.code === "ENOENT") {
      try {
        fs.lstatSync(path);
      } catch (statError) {
        if (statError instanceof Error && isErrnoException(statError) && statError.code === "ENOENT") {
          return null;
        }
        throw statError;
      }
    }
    throw error;
  }
}

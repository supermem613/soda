/**
 * Byte-exact line splitting for chunk reconstruction.
 *
 * Each returned line INCLUDES its own trailing newline, so a CRLF stays a
 * CRLF and a final line with no newline stays terminator-free. The invariant
 * the rest of the chunk engine relies on is `joinLines(splitLines(b))` equals
 * `b` for ANY bytes. That is what lets per-changelist reconstruction stay
 * byte-for-byte faithful to the file on disk regardless of EOL style or a
 * missing final newline. Never normalize here.
 */
export function splitLines(buf: Buffer): Buffer[] {
  const lines: Buffer[] = [];
  let start = 0;
  for (let i = 0; i < buf.length; i++) {
    if (buf[i] === 0x0a) {
      lines.push(buf.subarray(start, i + 1));
      start = i + 1;
    }
  }
  if (start < buf.length) {
    lines.push(buf.subarray(start));
  }
  return lines;
}

export function joinLines(lines: readonly Buffer[]): Buffer {
  return Buffer.concat(/* SAFETY: asserted as Buffer[]. */ lines as Buffer[]);
}

import { randomBytes } from "node:crypto";
import { isRuntimeString } from "../domain/runtime-type.js";

const CROCKFORD_BASE32_ALPHABET = "0123456789abcdefghjkmnpqrstvwxyz";

export function generateShelfId(): string {
  const bytes = randomBytes(7);
  const groups: string[] = [];
  let bitIndex = 0;

  for (let i = 0; i < 10; i += 1) {
    const byteIndex = Math.floor(bitIndex / 8);
    const bitOffset = bitIndex % 8;
    let value = bytes[byteIndex] >> bitOffset;

    if (bitOffset > 0 && byteIndex + 1 < bytes.length) {
      value |= bytes[byteIndex + 1] << (8 - bitOffset);
    }

    groups.push(CROCKFORD_BASE32_ALPHABET[value & 0x1f]);
    bitIndex += 5;
  }

  return `s-${groups.join("")}`;
}

export function isValidShelfId(s: string): boolean {
  if (!isRuntimeString(s)) {
    return false;
  }

  return /^s-[0-9a-hjkmnp-tv-z]{10}$/.test(s);
}

export function mintShelfId(exists: (candidate: string) => boolean): string {
  const maxAttempts = 1000;

  for (let attempt = 0; attempt < maxAttempts; attempt += 1) {
    const candidate = generateShelfId();
    if (!exists(candidate)) {
      return candidate;
    }
  }

  throw new Error("Could not mint a unique shelf ID after 1000 attempts");
}

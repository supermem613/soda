export type EolPolicy = { convert: 'none' } | { convert: 'lf'; smudge: 'none' | 'crlf' };

export type EolPolicyInput = {
  autocrlf?: string;
  eol?: string;
  attributes?: { text?: string; eol?: string };
};

type InternalEolPolicy = EolPolicy & { __textAuto?: boolean };

const textAutoMarker = '__textAuto';

function makeConvertingPolicy(smudge: 'none' | 'crlf'): EolPolicy {
  return { convert: 'lf', smudge };
}

function markAutoText(policy: EolPolicy): EolPolicy {
  // Enumerable so a spread or JSON round trip preserves the auto/binary flag; a non-enumerable marker is silently dropped by copies and the binary short-circuit would then be lost.
  Object.defineProperty(/* SAFETY: asserted as InternalEolPolicy. */ policy as InternalEolPolicy, textAutoMarker, {
    value: true,
    enumerable: true,
    configurable: true,
    writable: false,
  });
  return policy;
}

function isAutoTextPolicy(policy: EolPolicy): boolean {
  return Boolean((/* SAFETY: asserted as InternalEolPolicy. */ policy as InternalEolPolicy)[textAutoMarker]);
}

function resolveSmudge(input: EolPolicyInput): 'none' | 'crlf' {
  if (input.eol === 'crlf') {
    return 'crlf';
  }
  if (input.eol === 'lf') {
    return 'none';
  }
  if (input.autocrlf === 'true') {
    return 'crlf';
  }
  return 'none';
}

function isBinary(bytes: Buffer): boolean {
  const limit = Math.min(bytes.length, 8000);
  for (let index = 0; index < limit; index += 1) {
    if (bytes[index] === 0) {
      return true;
    }
  }
  return false;
}

function transform(bytes: Buffer, direction: 'clean' | 'smudge'): Buffer {
  const out: number[] = [];
  if (direction === 'clean') {
    let index = 0;
    while (index < bytes.length) {
      const byte = bytes[index];
      if (byte === 0x0d && index + 1 < bytes.length && bytes[index + 1] === 0x0a) {
        out.push(0x0a);
        index += 2;
      } else {
        out.push(byte);
        index += 1;
      }
    }
    return Buffer.from(out);
  }

  let index = 0;
  while (index < bytes.length) {
    const byte = bytes[index];
    if (byte === 0x0a && (index === 0 || bytes[index - 1] !== 0x0d)) {
      out.push(0x0d, 0x0a);
    } else {
      out.push(byte);
    }
    index += 1;
  }
  return Buffer.from(out);
}

export function resolveEolPolicy(input: EolPolicyInput): EolPolicy {
  const attributes = input.attributes ?? {};

  if (attributes.eol === 'crlf' || attributes.eol === 'lf') {
    return makeConvertingPolicy(attributes.eol === 'crlf' ? 'crlf' : 'none');
  }

  if (attributes.text === 'unset') {
    return { convert: 'none' };
  }

  if (attributes.text === 'set' || attributes.text === 'auto') {
    const policy = makeConvertingPolicy(resolveSmudge(input));
    return attributes.text === 'auto' ? markAutoText(policy) : policy;
  }

  if (input.eol === 'crlf' || input.eol === 'lf') {
    return makeConvertingPolicy(input.eol === 'crlf' ? 'crlf' : 'none');
  }

  if (input.autocrlf === 'true') {
    return { convert: 'lf', smudge: 'crlf' };
  }

  if (input.autocrlf === 'input') {
    return { convert: 'lf', smudge: 'none' };
  }

  return { convert: 'none' };
}

export function cleanForIndex(bytes: Buffer, policy: EolPolicy): Buffer {
  if (policy.convert === 'none') {
    return bytes;
  }
  if (isAutoTextPolicy(policy) && isBinary(bytes)) {
    return bytes;
  }
  return transform(bytes, 'clean');
}

export function smudgeForWorktree(bytes: Buffer, policy: EolPolicy): Buffer {
  if (policy.convert === 'none' || policy.smudge !== 'crlf') {
    return bytes;
  }
  if (isAutoTextPolicy(policy) && isBinary(bytes)) {
    return bytes;
  }
  return transform(bytes, 'smudge');
}

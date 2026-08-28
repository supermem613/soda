import assert from 'node:assert/strict';
import test from 'node:test';
import {
  cleanForIndex,
  resolveEolPolicy,
  smudgeForWorktree,
  type EolPolicy,
  type EolPolicyInput,
} from '../support/memorypal/filters.js';

type ContentCase = { name: string; bytes: Buffer };
type PolicyCase = { name: string; input: EolPolicyInput; policy: EolPolicy };

const allCrlf = Buffer.from('a\r\nb\r\n');
const allLf = Buffer.from('a\nb\n');
const contents: ContentCase[] = [
  { name: 'allCrlf', bytes: allCrlf },
  { name: 'allLf', bytes: allLf },
  { name: 'mixed', bytes: Buffer.from('a\r\nb\nc\r\n') },
  { name: 'noTrailingNewline', bytes: Buffer.from('a\r\nb') },
  { name: 'loneCr', bytes: Buffer.from('a\rb\n') },
];

const policies: PolicyCase[] = [
  { name: 'core.autocrlf=true', input: { autocrlf: 'true' }, policy: { convert: 'lf', smudge: 'crlf' } },
  { name: 'core.autocrlf=input', input: { autocrlf: 'input' }, policy: { convert: 'lf', smudge: 'none' } },
  { name: 'core.autocrlf=false', input: { autocrlf: 'false' }, policy: { convert: 'none' } },
  { name: "core.eol=crlf with attributes.text='set'", input: { eol: 'crlf', attributes: { text: 'set' } }, policy: { convert: 'lf', smudge: 'crlf' } },
  { name: "core.eol=lf with attributes.text='set'", input: { eol: 'lf', attributes: { text: 'set' } }, policy: { convert: 'lf', smudge: 'none' } },
  { name: "attributes.text='set' with attributes.eol='crlf'", input: { autocrlf: 'false', eol: 'lf', attributes: { text: 'set', eol: 'crlf' } }, policy: { convert: 'lf', smudge: 'crlf' } },
  { name: "attributes.text='set' with attributes.eol='lf'", input: { autocrlf: 'true', eol: 'crlf', attributes: { text: 'set', eol: 'lf' } }, policy: { convert: 'lf', smudge: 'none' } },
  { name: "attributes.text='unset'", input: { autocrlf: 'true', eol: 'crlf', attributes: { text: 'unset' } }, policy: { convert: 'none' } },
];

const quote = (bytes: Buffer) => JSON.stringify(bytes.toString('utf8'));
const message = (label: string, policy: string, content: string, actual: Buffer, expected: Buffer) =>
  `${label} | policy=${policy} | content=${content} | actual=${quote(actual)} | expected=${quote(expected)}`;
const same = (actual: Buffer, expected: Buffer, label: string, policy: string, content: string) =>
  assert.deepEqual(actual, expected, message(label, policy, content, actual, expected));
const samePolicy = (actual: EolPolicy, expected: EolPolicy, label: string, policy: string) =>
  assert.deepEqual(actual, expected, message(label, policy, 'policy', Buffer.from(JSON.stringify(actual)), Buffer.from(JSON.stringify(expected))));
const policyFor = (policy: PolicyCase) => resolveEolPolicy(policy.input);

test('the EOL filter model normalises and restores line endings', () => {
  const autoTrue = policies[0];
  const autoInput = policies[1];
  const binary = policies[7];

  same(cleanForIndex(allCrlf, policyFor(autoTrue)), allLf, 'absolute EOL expectation: cleanForIndex normalises CRLF to LF', autoTrue.name, 'allCrlf');
  same(smudgeForWorktree(allLf, policyFor(autoTrue)), allCrlf, 'absolute EOL expectation: smudgeForWorktree restores CRLF', autoTrue.name, 'allLf');
  same(cleanForIndex(allCrlf, policyFor(autoInput)), allLf, 'absolute EOL expectation: cleanForIndex normalises CRLF to LF', autoInput.name, 'allCrlf');
  same(smudgeForWorktree(allLf, policyFor(autoInput)), allLf, 'absolute EOL expectation: smudgeForWorktree keeps LF', autoInput.name, 'allLf');

  for (const content of contents) {
    same(cleanForIndex(content.bytes, policyFor(binary)), content.bytes, 'absolute EOL expectation: binary clean is identity', binary.name, content.name);
    same(smudgeForWorktree(content.bytes, policyFor(binary)), content.bytes, 'absolute EOL expectation: binary smudge is identity', binary.name, content.name);
  }

  for (const policy of policies) {
    const resolved = policyFor(policy);
    for (const content of contents) {
      const cleaned = cleanForIndex(content.bytes, resolved);
      same(cleanForIndex(smudgeForWorktree(cleaned, resolved), resolved), cleaned, 'round trip from already-cleaned content is stable', policy.name, content.name);
      const smudgedOnce = smudgeForWorktree(cleanForIndex(content.bytes, resolved), resolved);
      const smudgedTwice = smudgeForWorktree(cleanForIndex(smudgeForWorktree(cleanForIndex(content.bytes, resolved), resolved), resolved), resolved);
      same(smudgedOnce, smudgedTwice, 'round trip from worktree content is stable', policy.name, content.name);
    }
  }

  for (const policy of policies) {
    const resolved = policyFor(policy);
    const noTrailingNewline = contents[3].bytes;
    const loneCr = contents[4].bytes;
    same(cleanForIndex(noTrailingNewline, resolved).subarray(-1), Buffer.from('b'), 'corner case: clean keeps the final byte when no trailing newline exists', policy.name, 'noTrailingNewline');
    same(smudgeForWorktree(noTrailingNewline, resolved).subarray(-1), Buffer.from('b'), 'corner case: smudge keeps the final byte when no trailing newline exists', policy.name, 'noTrailingNewline');
    same(cleanForIndex(loneCr, resolved).subarray(0, 3), Buffer.from('a\rb'), 'corner case: clean keeps a lone CR unchanged', policy.name, 'loneCr');
    same(smudgeForWorktree(loneCr, resolved).subarray(0, 3), Buffer.from('a\rb'), 'corner case: smudge keeps a lone CR unchanged', policy.name, 'loneCr');
  }

  for (const policy of policies) {
    samePolicy(policyFor(policy), policy.policy, 'policy resolution matches the named input', policy.name);
  }
  samePolicy(resolveEolPolicy({ autocrlf: 'true', attributes: {} }), { convert: 'lf', smudge: 'crlf' }, 'policy resolution falls back to config when attributes are unspecified', 'attributes unspecified');
});

test('text=auto converts text, protects binary via the NUL heuristic, and honours the 8000-byte scan boundary', () => {
  const auto = resolveEolPolicy({ autocrlf: 'true', attributes: { text: 'auto' } });
  assert.equal(auto.convert, 'lf');
  assert.equal((/* SAFETY: asserted as { smudge?: string }. */ auto as { smudge?: string }).smudge, 'crlf');

  const autoInput = resolveEolPolicy({ autocrlf: 'input', attributes: { text: 'auto' } });
  assert.equal(autoInput.convert, 'lf');
  assert.equal((/* SAFETY: asserted as { smudge?: string }. */ autoInput as { smudge?: string }).smudge, 'none');

  const textCrlf = Buffer.from([0x78, 0x0d, 0x0a, 0x79, 0x0d, 0x0a]);
  const textLf = Buffer.from([0x78, 0x0a, 0x79, 0x0a]);
  assert.deepEqual(cleanForIndex(textCrlf, auto), textLf);
  assert.deepEqual(smudgeForWorktree(textLf, auto), textCrlf);

  const binaryBuf = Buffer.from([0x78, 0x0d, 0x0a, 0x00, 0x79, 0x0d, 0x0a]);
  assert.deepEqual(cleanForIndex(binaryBuf, auto), binaryBuf);
  assert.deepEqual(smudgeForWorktree(binaryBuf, auto), binaryBuf);

  const earlyNul = Buffer.concat([Buffer.alloc(7999, 0x61), Buffer.from([0x00, 0x0a])]);
  assert.deepEqual(smudgeForWorktree(earlyNul, auto), earlyNul);

  const lateNul = Buffer.concat([Buffer.alloc(8000, 0x61), Buffer.from([0x0a, 0x00])]);
  const lateNulSmudged = Buffer.concat([Buffer.alloc(8000, 0x61), Buffer.from([0x0d, 0x0a, 0x00])]);
  assert.deepEqual(smudgeForWorktree(lateNul, auto), lateNulSmudged);
});

test('an auto policy keeps binary protection after a spread and a JSON round trip', () => {
  const auto = resolveEolPolicy({ autocrlf: 'true', attributes: { text: 'auto' } });
  const binary = Buffer.from([0x78, 0x0d, 0x0a, 0x00, 0x79, 0x0d, 0x0a]);
  const spread: EolPolicy = { ...auto };
  const roundTripped = /* SAFETY: asserted as EolPolicy. */ JSON.parse(JSON.stringify(auto)) as EolPolicy;

  assert.deepEqual(cleanForIndex(binary, spread), binary, 'spread-copied auto policy must still protect binary on clean');
  assert.deepEqual(smudgeForWorktree(binary, spread), binary, 'spread-copied auto policy must still protect binary on smudge');
  assert.deepEqual(cleanForIndex(binary, roundTripped), binary, 'JSON round-tripped auto policy must still protect binary on clean');
  assert.deepEqual(smudgeForWorktree(binary, roundTripped), binary, 'JSON round-tripped auto policy must still protect binary on smudge');
});

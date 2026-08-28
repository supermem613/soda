import assert from "node:assert/strict";
import test from "node:test";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

import { commandSpecs, type CommandSpec } from "../../src/registry.js";

const EXPECTED_DIAGNOSTIC = "registry describes bound push/pull, exact PR target, safeguards, and blocked sync";

function specFor(path: string): CommandSpec {
  const spec = commandSpecs.find((candidate) => candidate.path.join(" ") === path);
  assert.ok(spec, EXPECTED_DIAGNOSTIC);
  return spec;
}

function surfaceText(spec: CommandSpec): string {
  return [
    spec.summary,
    spec.description,
    ...spec.examples,
    ...(spec.labeledExamples ?? []).flatMap((example) => [example.label, example.command, example.explanation]),
    ...(spec.criticalCases ?? []),
    ...(spec.pitfalls ?? []),
  ]
    .filter((value): value is string => isRuntimeString(value))
    .join("\n");
}

function requireMatch(text: string, pattern: RegExp): void {
  assert.match(text, pattern, EXPECTED_DIAGNOSTIC);
}

test("documents safe sidequest stream pull and push invariants", () => {
  const pull = specFor("pull");
  const push = specFor("push");
  const sidequest = specFor("sidequest");
  const pullText = surfaceText(pull);
  const pushText = surfaceText(push);
  const sidequestText = surfaceText(sidequest);

  requireMatch(pullText, /\b(?:argumentless|without\s+arguments?|no\s+arguments?)\b/i);
  requireMatch(pullText, /\b(?:bound[\s\S]{0,100}branch|branch[\s\S]{0,100}bound)\b/i);
  requireMatch(pullText, /\bexact(?:ly)?\b/i);
  requireMatch(pullText, /\b(?:recorded[\s\S]{0,120}(?:PR|pull\s+request)[\s\S]{0,120}target|(?:PR|pull\s+request)[\s\S]{0,120}target[\s\S]{0,120}recorded)\b/i);
  requireMatch(pullText, /\bbound\b/i);
  requireMatch(pullText, /\bremote\b/i);
  requireMatch(pullText, /\b(?:reject|refuse|block)\w*\b/i);
  requireMatch(pullText, /\b(?:other|different|alternate|unbound|override|only)\b/i);
  requireMatch(pullText, /\bbranch\b/i);
  requireMatch(pullText, /\bremote\b/i);

  requireMatch(pushText, /\b(?:explicit[\s\S]{0,100}branch|branch[\s\S]{0,100}explicit)\b/i);
  requireMatch(pushText, /\b(?:bind|binding)\w*\b/i);
  requireMatch(pushText, /\b(?:argumentless|without\s+arguments?|no\s+arguments?)\b/i);
  requireMatch(pushText, /\b(?:publish|publication)\w*\b/i);
  requireMatch(pushText, /\bsidequest\b/i);
  requireMatch(pushText, /\bstream\b/i);

  requireMatch(sidequestText, /\bpull\b/i);
  requireMatch(sidequestText, /\bpush\b/i);
  requireMatch(sidequestText, /\bstream\b/i);
  requireMatch(sidequestText, /\bbound\b/i);

  const pullExamples = [
    ...pull.examples,
    ...(pull.labeledExamples ?? []).map((example) => example.command),
  ].join("\n");
  const pushExamples = [
    ...push.examples,
    ...(push.labeledExamples ?? []).map((example) => example.command),
  ].join("\n");
  requireMatch(pullExamples, /\bpull\s+main\b/i);
  requireMatch(pushExamples, /\bpush(?:\s+-t)?\s+review\b/i);
});

test("documents the revised bound stream remote lifecycle", () => {
  const pull = specFor("pull");
  const push = specFor("push");
  const sync = specFor("sync");
  const sidequest = specFor("sidequest");
  const pullText = surfaceText(pull);
  const pushText = surfaceText(push);
  const syncText = surfaceText(sync);
  const sidequestText = surfaceText(sidequest);

  assert.ok(push.input.flags.some((flag) => flag.name === "-t"), "push target, target-contained, bound sync, and ordinary sync guidance");
  requireMatch(pushText, /\bexplicit(?:ly)?\b[\s\S]{0,120}\btarget\b|\btarget\b[\s\S]{0,120}\bexplicit(?:ly)?\b/i);
  requireMatch(pushText, /\b(?:repo[- ]default|repository[- ]default)\b/i);
  requireMatch(pushText, /\bprovenance\b/i);
  requireMatch(pushText, /\b(?:omit|omitted|without)\b[\s\S]{0,180}\bpreserv\w*\b[\s\S]{0,180}\b(?:recorded|existing)\b[\s\S]{0,120}\btarget\b/i);
  requireMatch(pushText, /\b(?:no|without)\b[\s\S]{0,120}\b(?:recorded|existing)\b[\s\S]{0,120}\btarget\b[\s\S]{0,180}\b(?:repo[- ]default|repository[- ]default)\b/i);

  requireMatch(pullText, /\btarget[- ]contained\b/i);
  requireMatch(pullText, /\b(?:bound|recorded)\b[\s\S]{0,180}\btarget\b/i);
  requireMatch(pullText, /\bbinding\b[\s\S]{0,160}\bpreserv\w*\b/i);

  requireMatch(syncText, /\bpull\b[\s\S]{0,100}\bthen\b[\s\S]{0,100}\bpush\b/i);
  requireMatch(syncText, /\bbound\s+named\s+stream\b/i);
  requireMatch(syncText, /\bany\s+worktree\b/i);
  requireMatch(syncText, /\bstored\b[\s\S]{0,120}\bbranch\b[\s\S]{0,120}\bremote\b/i);
  requireMatch(syncText, /\bconflicts?\b[\s\S]{0,120}\bcontinue\b[\s\S]{0,120}\bpublish\w*\b/i);
  assert.deepEqual(sync.examples, ["sync", "sync -n", "sync -k"], "sync schema examples stay executable");

  requireMatch(sidequestText, /\bordinary\b/i);
  requireMatch(sidequestText, /\bsd\s+pull\b/i);
  requireMatch(sidequestText, /\bsd\s+push\b/i);
  requireMatch(sidequestText, /\bsd\s+sync\b/i);
  requireMatch(sidequestText, /\bfinish(?:ed|ing)?\b[\s\S]{0,160}\blocal(?:ly)?\b|\blocal(?:ly)?\b[\s\S]{0,160}\bfinish(?:ed|ing)?\b/i);
  requireMatch(sidequestText, /\bpublished\b[\s\S]{0,160}\bclose\b|\bclose\b[\s\S]{0,160}\bpublished\b/i);
});

/**
 * Structured command result. Commands whose output is genuinely hierarchical
 * (a tree or a single object) return a StructuredResult instead of a flat
 * ResultSet. The JSON formatter places `data` directly into the envelope, so a
 * command can emit any of the three sanctioned `data` shapes: a List (`T[]`),
 * a Tree (`{ <plural>: Node[] }` with child arrays), or an Object (`{ ... }`).
 *
 * Nesting hierarchical data, rather than emitting a flat `kind`-discriminated
 * stream, removes the repeated parent key and the per-row discriminator from
 * every child record. For an agent-first CLI measured in model-context tokens
 * that is a real reduction, and it lets a consumer address children directly
 * instead of scanning and grouping a mixed array.
 */
export class StructuredResult<T = unknown> {
  readonly command: string;
  readonly data: T;

  constructor(command: string, data: T) {
    this.command = command;
    this.data = data;
  }
}

export function structured<T>(command: string, data: T): StructuredResult<T> {
  return new StructuredResult(command, data);
}

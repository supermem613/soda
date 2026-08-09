/**
 * Result container. Commands return a ResultSet; the JSON formatter renders it
 * to the `{ ok, command, data }` envelope. soda is JSON-only.
 * One ResultSet = N records (rows). Each record is an ordered list of fields,
 * each field having a tag name (the JSON key) and a value. The optional
 * `sdText` on a record is retained for callers that build a preformatted line
 * but is not emitted in JSON.
 */

/** Field value on the wire. Nested string maps are allowed for opaque bags (sidequest metadata). */
export type ResultValue = string | number | boolean | null | Readonly<Record<string, string>>;

export interface ResultField {
  tag: string;
  value: ResultValue;
}

export interface ResultRecord {
  fields: ResultField[];
  /**
   * Optional preformatted SD-text rendering for this record. When present the
   * default text formatter prints this verbatim instead of synthesizing from
   * fields. Use when SD's exact format is non-trivial (e.g. `describe`
   * multiline output).
   */
  sdText?: string;
}

export class ResultSet {
  readonly records: ResultRecord[];
  readonly command: string;

  constructor(command: string, records: ResultRecord[] = []) {
    this.command = command;
    this.records = records;
  }

  add(record: ResultRecord): this {
    this.records.push(record);
    return this;
  }

  addRecord(fields: ResultField[], sdText?: string): this {
    this.records.push({ fields, sdText });
    return this;
  }

  isEmpty(): boolean {
    return this.records.length === 0;
  }
}

/**
 * Format-agnostic result container. Commands return a ResultSet, formatters
 * render to SD text, ztag, JSON, or marshal-G.
 * One ResultSet = N records (rows). Each record is an ordered list of fields,
 * each field having a tag name (for -ztag / JSON) and a textual value
 * (for default SD output).
 */

export interface ResultField {
  tag: string;
  value: string | number | boolean;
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

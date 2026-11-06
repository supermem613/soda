import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);

// src/domain/ResultSet.ts
var ResultSet = class {
  records;
  command;
  constructor(command, records = []) {
    this.command = command;
    this.records = records;
  }
  add(record) {
    this.records.push(record);
    return this;
  }
  addRecord(fields, sdText) {
    this.records.push({ fields, sdText });
    return this;
  }
  isEmpty() {
    return this.records.length === 0;
  }
};

export {
  ResultSet
};

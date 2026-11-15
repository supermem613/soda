import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);

// src/domain/runtime-type.ts
function isRuntimeString(value) {
  return typeof value === "string";
}
function isRuntimeNumber(value) {
  return typeof value === "number";
}
function isRuntimeBoolean(value) {
  return typeof value === "boolean";
}
function isRuntimeFunction(value) {
  return typeof value === "function";
}
function isRuntimeSymbol(value) {
  return typeof value === "symbol";
}
function isObjectOrNull(value) {
  return typeof value === "object";
}

export {
  isRuntimeString,
  isRuntimeNumber,
  isRuntimeBoolean,
  isRuntimeFunction,
  isRuntimeSymbol,
  isObjectOrNull
};

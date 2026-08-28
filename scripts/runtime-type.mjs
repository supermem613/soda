// Keep in sync with src/domain/runtime-type.ts. Scripts run as plain ESM and cannot import that TypeScript module.
export function isRuntimeString(value) {
  return typeof value === "string";
}

export function isRuntimeNumber(value) {
  return typeof value === "number";
}

export function isRuntimeBoolean(value) {
  return typeof value === "boolean";
}

export function isRuntimeFunction(value) {
  return typeof value === "function";
}

export function isRuntimeSymbol(value) {
  return typeof value === "symbol";
}

export function isObjectOrNull(value) {
  return typeof value === "object";
}

export function runtimeTypeName(value) {
  return typeof value;
}

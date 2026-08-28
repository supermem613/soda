export type JsonValue =
  | string
  | number
  | boolean
  | null
  | JsonValue[]
  | JsonObject;

// Optional JSON-like keys are T | undefined. JsonValue itself stays defined.
export type JsonObject = { [key: string]: JsonValue | undefined };

export function save(value: object) {}

export function handle(input: unknown) {}

export function loadUser(): unknown {
  return input;
}

type ExternalValue = unknown;

type Metadata = Record<string, unknown>;

const user = input as object as User;

const options = {
  ...(timeout !== undefined ? { timeout } : {}),
};

const handlers: Record<string, string> = {
  start: "go",
};

import { vi } from "vitest";
vi.mock("./user-store");

const applied = Reflect.apply(save, undefined, []);
const got = Reflect.get(options, "timeout");

if (typeof input === "string") {
  void input;
}

interface UserShape {
  id: string;
}

const loaded: string = "x";
const stored: unknown = loaded;
const branded = stored as string;

declare const input: unknown;
declare const timeout: number | undefined;
interface User {
  id: string;
}
declare const vi: { mock(path: string): void };

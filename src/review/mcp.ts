import type { JsonObject, JsonValue } from "../domain/json.js";
import { isObjectOrNull, isRuntimeString } from "../domain/runtime-type.js";
import { moduleDir, readSodaVersion } from "../platform/installRoot.js";

interface ReviewMcpCallParamsContract {
  name?: JsonValue;
  arguments?: JsonValue;
}

interface ReviewMcpCapabilitiesContract {
  tools?: JsonObject;
}

interface ReviewMcpServerInfoContract {
  name: string;
  version?: string;
}

interface ReviewMcpToolContract {
  name: string;
  description?: string;
  inputSchema?: JsonObject;
}

interface ReviewMcpContentContract {
  type: string;
  text: string;
}

interface ReviewMcpResultContract {
  protocolVersion?: string;
  capabilities?: ReviewMcpCapabilitiesContract;
  serverInfo?: ReviewMcpServerInfoContract;
  tools?: ReviewMcpToolContract[];
  content?: ReviewMcpContentContract[];
}

interface ReviewMcpErrorContract {
  code: number;
  message: string;
}

export type ReviewMcpRunResult = JsonValue | object;

export interface ReviewMcpRequest {
  jsonrpc: "2.0";
  id?: string | number | null;
  method?: string;
  params?: JsonValue;
}

export interface ReviewMcpResponse {
  jsonrpc: "2.0";
  id: string | number | null;
  result?: ReviewMcpResultContract;
  error?: ReviewMcpErrorContract;
}

export type ReviewMcpRun = (
  verb: string,
  target: string | undefined,
  options: JsonObject,
) => ReviewMcpRunResult | Promise<ReviewMcpRunResult>;

const SERVER_VERSION = readSodaVersion(moduleDir(import.meta.url));

const REVIEW_TOOL_INPUT_SCHEMA: JsonObject = {
  type: "object",
  properties: {
    session: { type: "string", description: "Review session id." },
    thread: { type: "string", description: "Thread or task id." },
    state: { type: "string", description: "Inbox filter such as waiting or claimed." },
    message: { type: "string", description: "Note, reply, or reason text." },
    file: { type: "string", description: "Anchor or navigate file path." },
    line: { type: "string", description: "1-based line number." },
    hunk: { type: "string", description: "Hunk id." },
    actor: { type: "string", description: "Actor label." },
  },
};

const REVIEW_TOOLS: ReviewMcpToolContract[] = [
  { name: "review_list", description: "List live review sessions.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
  { name: "review_inbox", description: "List review threads, optionally filtered by queue state.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
  { name: "review_show", description: "Show a live review session or one file projection.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
  { name: "review_claim", description: "Claim a waiting review thread.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
  { name: "review_reply", description: "Append an agent reply on a claimed thread.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
  { name: "review_resolve", description: "Resolve a claimed review thread.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
  { name: "review_note", description: "Create or append a human note thread.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
  { name: "review_navigate", description: "Ask the live UI to jump to a file or line.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
  { name: "review_release", description: "Release a claimed thread back to the queue.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
  { name: "review_abandon", description: "Abandon a review thread.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
];

const TOOL_VERBS = new Map(REVIEW_TOOLS.map((tool) => [tool.name, tool.name.slice("review_".length)]));

export async function handleReviewMcpMessage(
  request: ReviewMcpRequest,
  deps: { runReview?: ReviewMcpRun } = {},
): Promise<ReviewMcpResponse> {
  const id = request.id ?? null;
  if (request.method === "initialize") {
    return {
      jsonrpc: "2.0",
      id,
      result: {
        protocolVersion: "2024-11-05",
        capabilities: { tools: {} },
        // Copilot rmcp requires Implementation.version. Without it, initialize
        // deserializes as CustomResult and the client disconnects.
        serverInfo: { name: "sd-review", version: SERVER_VERSION },
      },
    };
  }
  if (request.method === "tools/list") {
    return { jsonrpc: "2.0", id, result: { tools: REVIEW_TOOLS } };
  }
  if (request.method === "tools/call") {
    return callReviewTool(id, request.params, deps.runReview);
  }
  if (request.method === "ping") {
    return { jsonrpc: "2.0", id, result: {} };
  }
  return {
    jsonrpc: "2.0",
    id,
    error: { code: -32601, message: `Method not found: ${String(request.method ?? "")}` },
  };
}

async function callReviewTool(
  id: string | number | null,
  params: JsonValue | undefined,
  runReview: ReviewMcpRun | undefined,
): Promise<ReviewMcpResponse> {
  const body: ReviewMcpCallParamsContract =
    isObjectOrNull(params) && params !== null && !Array.isArray(params)
      ? /* SAFETY: asserted as ReviewMcpCallParamsContract after object and array checks. */ params as ReviewMcpCallParamsContract
      : {};
  const name = isRuntimeString(body.name) ? body.name : "";
  const verb = TOOL_VERBS.get(name);
  if (!verb) {
    return { jsonrpc: "2.0", id, error: { code: -32602, message: `Unknown tool: ${name}` } };
  }
  if (!runReview) {
    return { jsonrpc: "2.0", id, error: { code: -32603, message: "Review runner is not configured." } };
  }
  const args: JsonObject =
    isObjectOrNull(body.arguments) && body.arguments !== null && !Array.isArray(body.arguments)
      ? /* SAFETY: asserted as JsonObject after object and array checks. */ body.arguments as JsonObject
      : {};
  const target = firstString(args.thread, args.session, args.sessionId);
  try {
    const result = await runReview(verb, target, mapReviewToolArgs(args));
    return {
      jsonrpc: "2.0",
      id,
      result: { content: [{ type: "text", text: JSON.stringify(result) }] },
    };
  } catch (err) {
    return {
      jsonrpc: "2.0",
      id,
      error: { code: -32000, message: mcpErrorMessage(err) },
    };
  }
}

function firstString<TUnparsed>(...values: TUnparsed[]): string | undefined {
  for (const value of values) {
    if (isRuntimeString(value) && value.trim()) {
      return value;
    }
  }
  return undefined;
}

export function mapReviewToolArgs(args: JsonObject): JsonObject {
  const mapped = { ...args };
  if (isRuntimeString(args.body) && args.body.trim() && !isRuntimeString(args.message)) {
    mapped.message = args.body;
  }
  if (args.rev !== undefined && args.ifMatch === undefined) {
    mapped.ifMatch = String(args.rev);
  }
  return mapped;
}

export async function runReviewMcpStdio(options: {
  stdin: NodeJS.ReadableStream;
  stdout: NodeJS.WritableStream;
  runReview?: ReviewMcpRun;
}): Promise<void> {
  let pending = "";
  const { stdin, stdout, runReview } = options;

  async function consume(): Promise<void> {
    while (true) {
      const taken = takeMcpFrame(pending);
      if (!taken) {
        return;
      }
      pending = taken.rest;
      let request: ReviewMcpRequest;
      try {
        request = /* SAFETY: asserted as ReviewMcpRequest after JSON parsing the MCP frame. */ JSON.parse(taken.body) as ReviewMcpRequest;
      } catch {
        writeMcpFrame(stdout, {
          jsonrpc: "2.0",
          id: null,
          error: { code: -32700, message: "Parse error" },
        });
        continue;
      }
      if (isRuntimeString(request.method) && request.method.startsWith("notifications/")) {
        continue;
      }
      const response = await handleReviewMcpMessage(request, { runReview });
      writeMcpFrame(stdout, response);
    }
  }

  await new Promise<void>((resolve, reject) => {
    stdin.on("data", (chunk: Buffer | string) => {
      pending += Buffer.from(chunk).toString("utf8");
      void consume().catch(reject);
    });
    stdin.on("end", () => {
      void consume().then(resolve, reject);
    });
    stdin.on("error", reject);
  });
}

function takeMcpFrame(buffer: string): { body: string; rest: string } | null {
  if (!buffer) {
    return null;
  }
  if (buffer.startsWith("{")) {
    const newline = buffer.indexOf("\n");
    if (newline < 0) {
      return null;
    }
    return { body: buffer.slice(0, newline).trim(), rest: buffer.slice(newline + 1) };
  }
  const headerEnd = buffer.indexOf("\r\n\r\n");
  if (headerEnd < 0) {
    return null;
  }
  const match = buffer.slice(0, headerEnd).match(/Content-Length:\s*(\d+)/i);
  if (!match) {
    return takeMcpFrame(buffer.slice(headerEnd + 4));
  }
  const length = Number(match[1]);
  const start = headerEnd + 4;
  if (buffer.length < start + length) {
    return null;
  }
  return { body: buffer.slice(start, start + length), rest: buffer.slice(start + length) };
}

function writeMcpFrame(stdout: NodeJS.WritableStream, message: ReviewMcpResponse): void {
  // Copilot CLI rmcp reads newline-delimited JSON-RPC. Content-Length frames
  // have no trailing newline, so initialize never completes.
  stdout.write(`${JSON.stringify(message)}\n`);
}

function mcpErrorMessage<TUnparsed>(err: TUnparsed): string {
  if (isObjectOrNull(err) && err !== null && "sdMessage" in err && isRuntimeString(err.sdMessage)) {
    return err.sdMessage;
  }
  return err instanceof Error ? err.message : String(err);
}

import { moduleDir, readSodaVersion } from "../platform/installRoot.js";

export interface ReviewMcpRequest {
  jsonrpc: "2.0";
  id?: string | number | null;
  method?: string;
  params?: unknown;
}

export interface ReviewMcpResponse {
  jsonrpc: "2.0";
  id: string | number | null;
  result?: {
    protocolVersion?: string;
    capabilities?: { tools?: Record<string, unknown> };
    serverInfo?: { name: string; version?: string };
    tools?: Array<{ name: string; description?: string; inputSchema?: unknown }>;
    content?: Array<{ type: string; text: string }>;
  };
  error?: { code: number; message: string };
}

export type ReviewMcpRun = (
  verb: string,
  target: string | undefined,
  options: Record<string, unknown>,
) => unknown | Promise<unknown>;

const SERVER_VERSION = readSodaVersion(moduleDir(import.meta.url));

const REVIEW_TOOL_INPUT_SCHEMA = {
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

const REVIEW_TOOLS: NonNullable<ReviewMcpResponse["result"]>["tools"] = [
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
  params: unknown,
  runReview: ReviewMcpRun | undefined,
): Promise<ReviewMcpResponse> {
  const body = params && typeof params === "object" ? params as { name?: unknown; arguments?: unknown } : {};
  const name = typeof body.name === "string" ? body.name : "";
  const verb = TOOL_VERBS.get(name);
  if (!verb) {
    return { jsonrpc: "2.0", id, error: { code: -32602, message: `Unknown tool: ${name}` } };
  }
  if (!runReview) {
    return { jsonrpc: "2.0", id, error: { code: -32603, message: "Review runner is not configured." } };
  }
  const args = body.arguments && typeof body.arguments === "object" && !Array.isArray(body.arguments)
    ? { ...(body.arguments as Record<string, unknown>) }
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

function firstString(...values: unknown[]): string | undefined {
  for (const value of values) {
    if (typeof value === "string" && value.trim()) {
      return value;
    }
  }
  return undefined;
}

export function mapReviewToolArgs(args: Record<string, unknown>): Record<string, unknown> {
  const mapped = { ...args };
  if (typeof args.body === "string" && args.body.trim() && typeof args.message !== "string") {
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
        request = JSON.parse(taken.body) as ReviewMcpRequest;
      } catch {
        writeMcpFrame(stdout, {
          jsonrpc: "2.0",
          id: null,
          error: { code: -32700, message: "Parse error" },
        });
        continue;
      }
      if (typeof request.method === "string" && request.method.startsWith("notifications/")) {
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

function mcpErrorMessage(err: unknown): string {
  if (err && typeof err === "object" && "sdMessage" in err && typeof (err as { sdMessage: unknown }).sdMessage === "string") {
    return (err as { sdMessage: string }).sdMessage;
  }
  return err instanceof Error ? err.message : String(err);
}

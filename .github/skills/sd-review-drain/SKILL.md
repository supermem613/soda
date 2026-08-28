---
name: sd-review-drain
description: "Use when the user says drain, drain notes, drain review, or drain waiting review notes. Drain soda live-review threads through sd-review MCP: claim, act, reply, resolve. Exit when the waiting inbox is empty."
metadata:
  userInvocable: true
---

# Drain live review notes

## Core Principles

1. Call MCP tools on server `sd-review`. Do not run PATH `sd`. The PATH binary may lack `review`.
2. Do not hang. Exit the turn when `review_inbox` with `state` `waiting` is empty.
3. Do not invent a slash command. Copilot CLI has no `/sd drain`.
4. Claims do not expire. Close with `review_resolve`, `review_abandon`, or `review_release`.

## MCP tools

Server: `sd-review`. Shared args: `session`, `thread`, `file`, `line`, `hunk`, `message`, `state`, `actor`.

| Tool | Role |
| --- | --- |
| `review_inbox` | List threads. Pass `state`: `waiting`, `claimed`, `idle`, `active`, `resolved`, `abandoned`. |
| `review_claim` | Claim. Omit `thread` to take the oldest waiting thread. |
| `review_show` | Session or one-file projection. |
| `review_navigate` | Jump the live UI. Do not wait for apply. |
| `review_reply` | Agent reply on a claimed thread. `message` is the body. |
| `review_resolve` | Close a claimed thread. |
| `review_release` | Return a claim. `message` is the reason. |
| `review_abandon` | Abandon a thread. |

## Execution Sequence

1. Call `review_inbox` with `state` `waiting`.
2. If empty, stop and report that the waiting inbox is empty.
3. Call `review_claim`. Omit `thread` for the oldest waiting item.
4. Read `messages[]`. Use `review_show` or `review_navigate` when the note needs a file or line.
5. Act in the repo. Then `review_reply` with what you did.
6. Call `review_resolve` when the note is done. Call `review_release` if you cannot finish. Call `review_abandon` only if the note is invalid.
7. Repeat from step 1 until the waiting inbox is empty.

## Anti-Patterns

- Pasting a long drain paragraph. Invoke this skill instead.
- Shelling `sd review` while `sd-review` MCP is live.
- Waiting in the same turn for the next human note.

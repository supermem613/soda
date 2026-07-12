#!/usr/bin/env bash
# Copilot CLI git-safety hook (bash twin) — NOT IMPLEMENTED.
#
# The enforcing implementation lives in the PowerShell twin git-safety.ps1,
# which the hook config invokes on Windows. This bash entry is a deliberate,
# fail-open stub so the hook config stays valid on non-Windows hosts without
# silently pretending to enforce.
#
# RECORDED GAP: a full bash port of the sd-managed git write-enforcement hook
# (preToolUse shell classification + preMcpToolCall MCP {tool,args,cwd}
# classification + pure-fs sd-managed detection + developer-disabled bypass)
# does not exist yet. Until it does, agent-issued git writes are NOT blocked on
# non-Windows hosts by this hook. Track this before relying on the interlock
# outside Windows.
#
# Fail open: emit an empty decision object so the CLI defers (allows) rather
# than erroring on a valid hook that has no decision to contribute here.
echo '{}'
exit 0

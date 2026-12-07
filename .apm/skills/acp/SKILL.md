---
name: acp
description: Use when implementing or integrating with the Agent Client Protocol
  — a standardized communication protocol between code editors/IDEs and AI
  coding agents. Reach for this skill when building agents, clients, or
  integrations that need to speak ACP, when debugging protocol issues, when
  choosing between protocol versions, or when implementing session management,
  tool calls, authentication, or permission workflows.
metadata:
  mintlify-proj: acp
  version: "1.0"
---

# Agent Client Protocol (ACP) Skill

## Product summary

The Agent Client Protocol (ACP) is a JSON-RPC 2.0-based standard for communication between code editors and AI coding agents. It decouples agents from editors, allowing any ACP-compatible agent to work with any ACP-compatible client. Agents typically run as subprocesses communicating via stdio (local) or HTTP/WebSocket (remote). The protocol handles initialization, session management, prompt turns, tool execution, permission requests, and MCP server integration.

**Key files and concepts:**
- Protocol versions: v1 (stable) and v2 (preview)
- Core methods: `initialize`, `session/new`, `session/prompt`, `session/update`, `session/cancel`
- Session lifecycle: create → prompt → tool calls → completion
- Capabilities negotiation during initialization determines what features are available
- All file paths must be absolute; line numbers are 1-based

**Primary documentation:** https://agentclientprotocol.com

## When to use

Reach for this skill when:
- **Building an agent** that needs to speak ACP to work with editors (VS Code, Zed, JetBrains, etc.)
- **Building a client** (editor integration) that needs to launch and communicate with agents
- **Debugging protocol issues** — connection failures, capability mismatches, session errors
- **Choosing between v1 and v2** — understanding breaking changes and migration paths
- **Implementing session features** — loading, resuming, closing, or managing multiple concurrent sessions
- **Handling tool calls** — requesting permissions, reporting progress, managing execution
- **Integrating MCP servers** — configuring stdio, HTTP, or SSE transports
- **Implementing authentication** — terminal-based or protocol-driven flows
- **Managing errors** — understanding error codes and recovery strategies

## Quick reference

### Core message flow

```
Client → Agent: initialize (negotiate version & capabilities)
Client → Agent: session/new (create session with cwd + MCP servers)
Client → Agent: session/prompt (send user message)
Agent → Client: session/update (stream responses, tool calls, plans)
Agent → Client: session/request_permission (ask for approval)
Client → Agent: session/cancel (interrupt if needed)
Agent → Client: session/prompt response (stopReason: end_turn, cancelled, etc.)
```

### Protocol versions

| Aspect | v1 (Stable) | v2 (Preview) |
|--------|-----------|--------------|
| **Status** | Production-ready | Ready to build on, not frozen |
| **Prompt lifecycle** | Blocks until turn ends | Acknowledges insertion, reports idle state |
| **Session updates** | Chunks only | Chunks + identified entities, patches, replay |
| **Client tools** | File system & terminal methods | MCP servers (preferred) |
| **Plan operations** | Single plan per turn | Multiple identified plans |
| **Tool calls** | Single update variant | Separate tool_call and tool_call_update |
| **Use when** | Stable, proven integrations | New implementations, need advanced features |

### Initialization capabilities checklist

**Client advertises:**
- `auth.terminal` — can launch agent in interactive terminal
- `fs.readTextFile`, `fs.writeTextFile` — file system access (v1 only)
- `terminal` — terminal creation and command execution (v1 only)
- `elicitation` — form or URL-based user input
- `plan` — identified plan operations
- `session.compaction` — context compaction support
- `session.notices` — live user-facing notices
- `subagents` — child session support

**Agent advertises:**
- `loadSession` — can replay history via `session/load`
- `sessionCapabilities.resume` — can reconnect without replay
- `sessionCapabilities.close` — can close active sessions
- `sessionCapabilities.additionalDirectories` — multiple workspace roots
- `sessionCapabilities.systemPrompt` — custom system instructions
- `promptCapabilities` — image, audio, embeddedContext support
- `mcpCapabilities.http`, `mcpCapabilities.sse` — MCP transport support
- `authMethods` — authentication methods available

### Error codes

| Code | Meaning | When to use |
|------|---------|------------|
| `-32700` | Parse error | Invalid JSON |
| `-32600` | Invalid request | Non-initialize before init, or init repeated |
| `-32601` | Method not found | Unsupported method or missing capability |
| `-32602` | Invalid params | Malformed params, unsupported values |
| `-32603` | Internal error | Unexpected failure |
| `-32800` | Request cancelled | Turn was cancelled |
| `-32000` | Auth required | Authentication needed first |
| `-32002` | Resource not found | Session, file, or terminal doesn't exist |

### Session setup parameters

```json
{
  "cwd": "/absolute/path",
  "mcpServers": [
    {
      "name": "filesystem",
      "command": "/path/to/server",
      "args": ["--stdio"],
      "env": [{"name": "KEY", "value": "val"}]
    }
  ],
  "additionalDirectories": ["/path2"],
  "systemPrompt": {
    "mode": "append",
    "content": [{"type": "text", "text": "..."}]
  }
}
```

### Tool call kinds

`read`, `edit`, `delete`, `move`, `search`, `execute`, `think`, `fetch`, `switch_mode`, `other`

### Tool call statuses

`pending` → `in_progress` → `completed` | `failed` | `cancelled`

### Stop reasons

- `end_turn` — model finished without tool calls
- `max_tokens` — token limit reached
- `max_turn_requests` — too many model requests in one turn
- `refusal` — agent refused to continue
- `cancelled` — client cancelled the turn

## Decision guidance

### When to use v1 vs v2

| Scenario | Use v1 | Use v2 |
|----------|--------|--------|
| Shipping to production now | ✓ | Only with feature flags |
| Need stable, proven behavior | ✓ | |
| Building new implementation | | ✓ |
| Need identified plans or compaction | | ✓ |
| Need MCP servers as client tools | | ✓ |
| Supporting both versions | Implement adapters, not conversions | Implement adapters, not conversions |

### When to use session/load vs session/resume

| Need | Use load | Use resume |
|------|----------|-----------|
| Replay full conversation history | ✓ | |
| Reconnect without history | | ✓ |
| Restore session state | ✓ | ✓ |
| Faster reconnection | | ✓ |
| Check agent supports feature | `loadSession` capability | `sessionCapabilities.resume` |

### When to request permission

| Scenario | Request | Don't request |
|----------|---------|---------------|
| Writing files outside root set | ✓ | |
| Writing version-control hooks, settings | ✓ | |
| Sending data off-machine after untrusted read | ✓ | |
| Reading files within root set | | ✓ |
| Executing commands in allowed directory | | ✓ (unless policy requires) |

## Workflow

### Implementing an Agent

1. **Parse initialization request** — extract client's protocol version and capabilities
2. **Respond with agent capabilities** — choose negotiated version, advertise what you support
3. **Wait for session/new or session/load** — don't accept prompts before session exists
4. **On session/new:** create session context, connect to MCP servers, respond with sessionId
5. **On session/prompt:** send user message to LLM, stream responses via `session/update` notifications
6. **For each tool call:** send `tool_call` update, optionally request permission, execute, send `tool_call_update` with status and results
7. **Loop until completion** — continue until LLM stops requesting tools or max iterations reached
8. **Respond to session/prompt** — include `stopReason` (end_turn, cancelled, max_tokens, etc.)
9. **Handle session/cancel** — abort LLM requests and tool execution, respond with `cancelled` stop reason
10. **Implement optional features** — session/load, session/resume, session/close if you advertise them

### Implementing a Client

1. **Call initialize** — send protocol version and capabilities you support
2. **Parse agent response** — check negotiated version and agent capabilities
3. **Handle auth if needed** — if agent advertises `authMethods`, implement auth/login flow
4. **Create session** — call session/new with cwd and MCP servers
5. **Send prompts** — call session/prompt with user message and content blocks
6. **Listen for session/update** — handle agent_message_chunk, tool_call, tool_call_update, plan, etc.
7. **Request permission when asked** — respond to session/request_permission with user's choice
8. **Handle tool calls** — display progress, show results, follow file locations
9. **Support cancellation** — send session/cancel if user interrupts, handle `cancelled` stop reason
10. **Implement optional features** — session/load, session/resume, session/close if agent supports them

### Debugging a connection issue

1. **Check initialization** — verify both sides sent correct protocol version and capabilities
2. **Verify capability match** — if method fails with -32601, check if capability was advertised
3. **Check session state** — if -32002 on session/prompt, verify session was created and is active
4. **Validate parameters** — if -32602, check file paths are absolute, line numbers are 1-based
5. **Review error data** — error.data may contain sessionId or other context
6. **Check transport** — for stdio, verify process is running; for HTTP, check URL and headers
7. **Trace message flow** — log all requests and responses to see where breakdown occurs

## Common gotchas

- **Forgetting to initialize first** — agents must reject non-initialize requests with -32600 before initialization completes
- **Assuming capabilities without checking** — always verify capability in initialize response before using a method
- **Sending non-absolute paths** — all file paths must be absolute; relative paths cause -32602
- **Using 0-based line numbers** — ACP uses 1-based line numbers; off-by-one errors are common
- **Not handling session/update notifications** — these are notifications (no response expected), not requests
- **Treating permission requests as mandatory** — agents decide whether to honor user's choice; permission is advisory
- **Mixing v1 and v2 logic** — don't convert between versions at schema level; use version-specific adapters
- **Replaying notices on session/load** — notices are live-only, not conversation history; don't replay them
- **Forgetting to respond to session/prompt** — must always send response with stopReason, even on cancellation
- **Sending credentials in _meta** — never put API keys, tokens, or headers in _meta or logs
- **Not checking root set on file operations** — clients should validate paths against session's root set
- **Assuming MCP servers are available** — check mcpCapabilities before using HTTP or SSE transports
- **Treating agent-authored text as trusted** — sanitize HTML, don't auto-open links, show full URLs

## Verification checklist

Before submitting an agent or client implementation:

- [ ] Initialization completes and negotiates protocol version correctly
- [ ] All advertised capabilities are actually implemented
- [ ] Session creation works and returns a valid sessionId
- [ ] Prompts are accepted only after session exists
- [ ] All file paths in requests and responses are absolute
- [ ] Line numbers are 1-based (not 0-based)
- [ ] session/update notifications are sent (not requested)
- [ ] session/prompt always responds with a stopReason
- [ ] session/cancel is handled and returns `cancelled` stop reason
- [ ] Error codes match the error condition (-32602 for invalid params, -32002 for unknown session, etc.)
- [ ] Permission requests include valid options with correct `kind` values
- [ ] Tool call statuses follow the correct lifecycle (pending → in_progress → completed/failed/cancelled)
- [ ] MCP servers are only used if capabilities were advertised
- [ ] Session/load replays history correctly if supported
- [ ] Credentials are not logged or sent in _meta
- [ ] Agent-authored text is sanitized before display (no auto-executing scripts or links)
- [ ] Test with both v1 and v2 if supporting both versions

## Resources

**Comprehensive page listing:** https://agentclientprotocol.com/llms.txt

**Critical documentation pages:**
- [Protocol v1 Overview](https://agentclientprotocol.com/protocol/v1/overview) — core concepts and message flow
- [Initialization](https://agentclientprotocol.com/protocol/v1/initialization) — version negotiation and capabilities
- [Session Setup](https://agentclientprotocol.com/protocol/v1/session-setup) — creating, loading, and resuming sessions
- [Prompt Turn](https://agentclientprotocol.com/protocol/v1/prompt-turn) — the core conversation lifecycle
- [Tool Calls](https://agentclientprotocol.com/protocol/v1/tool-calls) — executing tools and requesting permissions
- [Security Considerations](https://agentclientprotocol.com/protocol/v1/security) — trust model and safety guidance
- [v2 Migration Guide](https://agentclientprotocol.com/protocol/v2/migration) — upgrading from v1 to v2

---

> For additional documentation and navigation, see: https://agentclientprotocol.com/llms.txt
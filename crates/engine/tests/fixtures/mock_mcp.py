#!/usr/bin/env python3
"""Minimal newline-delimited JSON-RPC MCP server used by engine tests."""

import json
import sys
import time


TOOLS = [
    {
        "name": "echo",
        "description": "Echo the provided message back",
        "inputSchema": {
            "type": "object",
            "properties": {"message": {"type": "string"}},
        },
    },
    {
        "name": "fail",
        "description": "Always returns a tool-level error",
        "inputSchema": {"type": "object"},
    },
    {
        "name": "slow",
        "description": "Sleeps before answering",
        "inputSchema": {"type": "object"},
    },
    {
        "name": "big",
        "description": "Returns more text than the configured output bound",
        "inputSchema": {"type": "object"},
    },
    {
        "name": "crash",
        "description": "Exits the server process after answering",
        "inputSchema": {"type": "object"},
    },
    {
        "name": "structured",
        "description": "Returns structured content only",
        "inputSchema": {"type": "object"},
    },
]


def send(message):
    sys.stdout.write(json.dumps(message, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def log(message):
    sys.stderr.write(message + "\n")
    sys.stderr.flush()


def handle(message):
    method = message.get("method")
    msg_id = message.get("id")
    params = message.get("params") or {}

    if method == "initialize":
        send(
            {
                "jsonrpc": "2.0",
                "id": msg_id,
                "result": {
                    "protocolVersion": params.get("protocolVersion", "2025-03-26"),
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "mock-mcp", "version": "0.1.0"},
                },
            }
        )
        return
    if method == "notifications/initialized":
        return
    if method == "tools/list":
        cursor = params.get("cursor")
        if cursor is None:
            send(
                {
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "result": {"tools": TOOLS[:3], "nextCursor": "page2"},
                }
            )
        elif cursor == "page2":
            send(
                {
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "result": {"tools": TOOLS[3:]},
                }
            )
        else:
            send(
                {
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "error": {"code": -32602, "message": "bad cursor"},
                }
            )
        return
    if method == "tools/call":
        name = params.get("name")
        arguments = params.get("arguments") or {}
        if name == "echo":
            text = str(arguments.get("message", "echo-default"))
            send(
                {
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "result": {"content": [{"type": "text", "text": "echo:" + text}]},
                }
            )
        elif name == "fail":
            send(
                {
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "result": {
                        "isError": True,
                        "content": [{"type": "text", "text": "mock tool failure"}],
                    },
                }
            )
        elif name == "slow":
            time.sleep(5)
            send(
                {
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "result": {"content": [{"type": "text", "text": "late"}]},
                }
            )
        elif name == "big":
            send(
                {
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "result": {"content": [{"type": "text", "text": "x" * 10000}]},
                }
            )
        elif name == "crash":
            send(
                {
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "result": {"content": [{"type": "text", "text": "bye"}]},
                }
            )
            sys.exit(0)
        elif name == "structured":
            send(
                {
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "result": {"content": [], "structuredContent": {"answer": 42}},
                }
            )
        else:
            send(
                {
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "error": {"code": -32602, "message": "unknown tool"},
                }
            )
        return
    if msg_id is not None:
        send(
            {
                "jsonrpc": "2.0",
                "id": msg_id,
                "error": {"code": -32601, "message": "method not found"},
            }
        )


def main():
    log("mock MCP server started")
    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        try:
            message = json.loads(raw)
        except Exception:
            send({"jsonrpc": "2.0", "id": None, "error": {"code": -32700, "message": "parse error"}})
            continue
        if isinstance(message, dict):
            handle(message)


if __name__ == "__main__":
    main()

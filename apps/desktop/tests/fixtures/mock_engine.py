#!/usr/bin/env python3
"""Mock keyriven-engine implementing the exact JSON Lines contract.

Used by desktop integration tests and scripts/test-mock.sh. It never
executes the '> ' payload: confirm/run tokens are opaque strings, exactly
like the real engine boundary requires.
"""
import ast
import json
import sys


def safe_eval(expr):
    tree = ast.parse(expr, mode="eval")

    def ev(node):
        if isinstance(node, ast.Expression):
            return ev(node.body)
        if isinstance(node, ast.Constant) and isinstance(node.value, (int, float)):
            return node.value
        if isinstance(node, ast.BinOp):
            left, right = ev(node.left), ev(node.right)
            if isinstance(node.op, ast.Add):
                return left + right
            if isinstance(node.op, ast.Sub):
                return left - right
            if isinstance(node.op, ast.Mult):
                return left * right
            if isinstance(node.op, ast.Div):
                return left / right
            raise ValueError("operator not allowed")
        if isinstance(node, ast.UnaryOp) and isinstance(node.op, ast.USub):
            return -ev(node.operand)
        raise ValueError("expression not allowed")

    return ev(tree)


def respond(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()


def main():
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except json.JSONDecodeError:
            respond({"id": 0, "items": [], "error": "mock: invalid JSON"})
            continue
        rid = req.get("id")
        if not isinstance(rid, int) or rid < 0:
            respond({"id": 0, "items": [], "error": "mock: missing/invalid id"})
            continue
        op = req.get("op")
        if op == "search":
            query = req.get("query", "")
            if query.startswith("="):
                try:
                    value = safe_eval(query[1:].strip())
                    if isinstance(value, float) and value.is_integer():
                        value = int(value)
                    respond({"id": rid, "items": [{"title": str(value), "subtitle": "Calculator", "action": "copy", "value": str(value)}], "error": None})
                except Exception:
                    respond({"id": rid, "items": [], "error": "mock: cannot evaluate expression"})
            elif query.startswith(">"):
                cmd = query[1:].strip()
                respond({"id": rid, "items": [{"title": f"Run: {cmd}", "subtitle": "Mock engine (confirm in Keyriven)", "action": "confirm", "value": f"mock-run:{cmd}"}], "error": None})
            elif query.startswith("@"):
                respond({"id": rid, "items": [{"title": "mock-tool", "subtitle": "Mock MCP tool", "action": "display", "value": "tool output: " + query[1:].strip()}], "error": None})
            elif query.startswith("?"):
                respond({"id": rid, "items": [], "error": "mock: AI handled by desktop"})
            else:
                # Plain search (reached via the desktop's `/` prefix, which
                # strips the slash): local file search in the real engine.
                plain = query.strip()
                if plain:
                    respond({"id": rid, "items": [{"title": f"File: {plain}", "subtitle": "Mock engine file search", "action": "display", "value": f"file:{plain}"}], "error": None})
                else:
                    respond({"id": rid, "items": [], "error": None})
        elif op == "run":
            value = req.get("value", "")
            if isinstance(value, str) and value.startswith("mock-run:"):
                respond({"id": rid, "items": [{"title": "Done", "subtitle": "Mock engine", "action": "display", "value": "mock ran: " + value[len("mock-run:"):]}], "error": None})
            else:
                respond({"id": rid, "items": [], "error": "mock: unknown run token"})
        else:
            respond({"id": rid, "items": [], "error": f"mock: unknown op {op!r}"})


if __name__ == "__main__":
    main()

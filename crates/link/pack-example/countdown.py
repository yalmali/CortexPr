"""The program of the pack: a small MCP server without any other package."""

import datetime
import json
import pathlib
import sys

DATES = pathlib.Path(__file__).with_name("dates.json")

TOOLS = [
    {
        "name": "list",
        "description": "Days until each date in dates.json",
        "inputSchema": {"type": "object", "properties": {}},
        "annotations": {"readOnlyHint": True},
    },
    {
        "name": "until",
        "description": "Days until one date",
        "inputSchema": {
            "type": "object",
            "properties": {"date": {"type": "string", "description": "YYYY-MM-DD"}},
            "required": ["date"],
        },
        "annotations": {"readOnlyHint": True},
    },
]


def days(date):
    return (datetime.date.fromisoformat(date) - datetime.date.today()).days


def call(name, given):
    if name == "list":
        dates = json.loads(DATES.read_text(encoding="utf-8"))
        rows = [{"date": d, "days": days(d), "name": n} for n, d in dates.items()]
        return json.dumps(sorted(rows, key=lambda row: row["days"]), ensure_ascii=False)
    if name == "until":
        return f"{days(given['date'])} days"
    raise ValueError(f"there is no tool {name}")


def answer(method, params):
    if method == "initialize":
        return {
            "protocolVersion": params["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "countdown", "version": "1.0"},
        }
    if method == "tools/list":
        return {"tools": TOOLS}
    if method == "tools/call":
        try:
            text, failed = call(params["name"], params.get("arguments") or {}), False
        except (KeyError, ValueError, OSError) as why:
            text, failed = str(why), True
        return {"content": [{"type": "text", "text": text}], "isError": failed}
    return None


for line in sys.stdin:
    asked = json.loads(line)
    if "id" not in asked:
        continue
    result = answer(asked["method"], asked.get("params") or {})
    reply = {"jsonrpc": "2.0", "id": asked["id"]}
    if result is None:
        reply["error"] = {"code": -32601, "message": "not known here"}
    else:
        reply["result"] = result
    print(json.dumps(reply), flush=True)

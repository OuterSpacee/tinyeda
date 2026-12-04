"""Drive the tinyeda MCP server with the official MCP Python SDK client.

usage: python tools/mcp_client_check.py <command> [args...]
e.g.   python tools/mcp_client_check.py target/release/tinyeda mcp
       python tools/mcp_client_check.py node npm/bin/tinyeda.js mcp
"""
import asyncio
import sys

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client


async def main(cmd, args):
    params = StdioServerParameters(command=cmd, args=args)
    async with stdio_client(params) as (r, w):
        async with ClientSession(r, w) as s:
            init = await s.initialize()
            print("server", init.server_info.name, init.server_info.version, "protocol", init.protocol_version)
            tools = await s.list_tools()
            print("tools", [t.name for t in tools.tools])
            res = await s.call_tool("spec", {})
            print("spec chars", len(res.content[0].text))
            res = await s.call_tool("check", {"path": "examples/555-blinker.eda"})
            print("check isError", res.is_error, "|", res.content[0].text.splitlines()[0])
            res = await s.call_tool("render", {"path": "examples/555-blinker.eda", "view": "schematic"})
            print("render", [c.type for c in res.content], "png bytes(b64)", len(res.content[1].data))
            res = await s.call_tool("simulate", {"path": "examples/555-blinker.eda"})
            print("simulate", [c.type for c in res.content], "|", res.content[0].text.splitlines()[0])
            res = await s.call_tool("simulate", {"path": "examples/sallen-key.eda"})
            ac = [l for l in res.content[0].text.splitlines() if l.strip().startswith("V(OUT)")][-1]
            print("simulate tran+ac", [c.type for c in res.content], "|", " ".join(ac.split()))
            res = await s.call_tool("build", {"path": "examples/regulator-3v3.eda", "out_dir": "out/mcp-sdk"})
            print("build isError", res.is_error, "|", [l for l in res.content[0].text.splitlines() if l.startswith("board")][:1])
            res = await s.call_tool("check", {"source": "R1 = R(10k)\nR1.1 ~ A\nQ7.B ~ A\n"})
            print("bad source isError", res.is_error, "|", res.content[0].text.splitlines()[0])


asyncio.run(main(sys.argv[1], sys.argv[2:]))

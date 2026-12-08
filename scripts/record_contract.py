#!/usr/bin/env python3
"""Record the contract fixtures from the Python board (agent-kanban).

Usage, with the Python board's own interpreter (it has fastapi and mcp installed):

    <board>/.venv/bin/python scripts/record_contract.py --board <board> --scratch <dir>

What it does, in order:
  1. copies the board's source into <scratch>/pyboard, so nothing under <board> is written
     (not its database, not its kanban_data/);
  2. builds a fixture database there: the board's own schema and migrations, then
     tests/contract/seed.sql;
  3. refuses to go on unless the autopilot is off, every project's auto_merge is 0 and
     no automation rule or job exists; the rules file it writes is paused and empty;
  4. starts the web server on a scratch port (never 7777), records every GET in
     tests/contract/routes.json to tests/contract/fixtures/rest/, then stops it;
  5. replays tests/contract/mcp_calls.json against `python -m kanban_mcp` on a second copy
     of the fixture database and records tools/list and every answer to
     tests/contract/fixtures/mcp/.

Re-run it after the Python board changes, then commit the fixtures.
"""
from __future__ import annotations

import argparse
import asyncio
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
CONTRACT = REPO / "tests" / "contract"
SOURCE_DIRS = ("kanban_ui", "kanban_store", "kanban_mcp", "seed")


PLACEHOLDER_DIR = "/srv/example/scratch"
_scrub_from: list[str] = []


def scrub(text: str) -> str:
    """Replace the scratch directory by a placeholder: fixtures never hold local paths."""
    for path in _scrub_from:
        text = text.replace(path, PLACEHOLDER_DIR)
    return text


def write_fixture(path: Path, record: dict) -> None:
    path.write_text(scrub(json.dumps(record, indent=2)) + "\n")


def fail(msg: str) -> None:
    sys.exit(f"record_contract: {msg}")


def copy_board(board: Path, pyboard: Path) -> None:
    if pyboard.exists():
        shutil.rmtree(pyboard)
    pyboard.mkdir(parents=True)
    ignore = shutil.ignore_patterns("__pycache__", "*.pyc")
    for name in SOURCE_DIRS:
        src = board / name
        if src.is_dir():
            shutil.copytree(src, pyboard / name, ignore=ignore)


def scratch_env(scratch: Path, pyboard: Path, db: Path) -> dict[str, str]:
    """An environment that points every path of the board into the scratch dir."""
    data = scratch / "data"
    home = scratch / "home"
    for d in (data, home, data / "inbox"):
        d.mkdir(parents=True, exist_ok=True)
    env = {
        "PATH": os.environ.get("PATH", ""),
        "HOME": str(home),
        "KANBAN_DB": str(db),
        "KANBAN_DATA_DIR": str(data),
        "KANBAN_ATTACHMENTS_DIR": str(data / "attachments"),
        "KANBAN_INBOX_DIR": str(data / "inbox"),
        "KANBAN_RULES_FILE": str(data / "rules.json"),
        "KANBAN_WEBHOOKS_FILE": str(data / "webhooks.json"),
        "KANBAN_AUTOPILOT_ROOT": str(pyboard),
        "KANBAN_SE_BIN": "/nonexistent/se",
        "KANBAN_HOST": "127.0.0.1",
        "PYTHONDONTWRITEBYTECODE": "1",
    }
    (data / "rules.json").write_text(json.dumps({"paused": True, "rules": []}))
    return env


def build_fixture_db(pyboard: Path, env: dict[str, str], db: Path) -> None:
    """Create the database with the board's own code, then load the seed."""
    code = "from kanban_store.store import Store; Store(%r)" % str(db)
    run = subprocess.run(
        [sys.executable, "-c", code], cwd=pyboard, env=env, capture_output=True, text=True
    )
    if run.returncode:
        fail(f"cannot create the fixture database:\n{run.stderr}")
    conn = sqlite3.connect(db)
    conn.executescript((CONTRACT / "seed.sql").read_text())
    conn.commit()
    conn.close()


def check_safe(db: Path) -> None:
    conn = sqlite3.connect(db)
    try:
        on = conn.execute(
            "SELECT value FROM settings WHERE key='autopilot_enabled'"
        ).fetchone()
        if on is not None and on[0] != "0":
            fail("the fixture database has the autopilot on")
        if conn.execute("SELECT COUNT(*) FROM projects WHERE auto_merge != 0").fetchone()[0]:
            fail("a fixture project has auto_merge on")
        for table in ("rule_firings", "command_runs", "command_jobs"):
            if conn.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0]:
                fail(f"{table} is not empty")
    finally:
        conn.close()


def fetch(base: str, path: str) -> dict:
    try:
        with urllib.request.urlopen(base + path, timeout=15) as r:
            status, raw = r.status, r.read()
    except urllib.error.HTTPError as e:
        status, raw = e.code, e.read()
    try:
        body = json.loads(raw)
    except ValueError:
        body = raw.decode("utf-8", "replace")
    return {"status": status, "body": body}


def record_rest(pyboard: Path, env: dict[str, str], port: int, out: Path) -> None:
    env = dict(env, KANBAN_PORT=str(port))
    server = subprocess.Popen(
        [sys.executable, "-m", "kanban_ui"],
        cwd=pyboard,
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    base = f"http://127.0.0.1:{port}"
    try:
        for _ in range(100):
            try:
                urllib.request.urlopen(base + "/api/settings", timeout=1).read()
                break
            except (urllib.error.URLError, ConnectionError):
                if server.poll() is not None:
                    fail("the Python board exited at start-up")
                time.sleep(0.2)
        else:
            fail("the Python board did not start")
        out.mkdir(parents=True, exist_ok=True)
        for old in out.glob("*.json"):
            old.unlink()
        for route in json.loads((CONTRACT / "routes.json").read_text()):
            rec = fetch(base, route["path"])
            rec = {"path": route["path"], **rec}
            write_fixture(out / f"{route['name']}.json", rec)
            print(f"  GET {route['path']} -> {rec['status']}")
    finally:
        server.terminate()
        try:
            server.wait(timeout=10)
        except subprocess.TimeoutExpired:
            server.kill()


async def record_mcp(pyboard: Path, env: dict[str, str], out: Path) -> None:
    from mcp import ClientSession, StdioServerParameters
    from mcp.client.stdio import stdio_client

    spec = json.loads((CONTRACT / "mcp_calls.json").read_text())
    params = StdioServerParameters(
        command=sys.executable,
        args=["-m", "kanban_mcp"],
        cwd=str(pyboard),
        env={**env, **spec["env"]},
    )
    out.mkdir(parents=True, exist_ok=True)
    for old in out.glob("*.json"):
        old.unlink()
    async with stdio_client(params) as (read, write):
        async with ClientSession(read, write) as session:
            await session.initialize()
            tools = await session.list_tools()
            listing = [
                {"name": t.name, "inputSchema": t.inputSchema} for t in tools.tools
            ]
            write_fixture(out / "tools-list.json", listing)
            for i, call in enumerate(spec["calls"]):
                result = await session.call_tool(call["tool"], call["args"])
                text = result.content[0].text if result.content else ""
                try:
                    response = json.loads(text)
                except ValueError:
                    response = text
                rec = {
                    "tool": call["tool"],
                    "args": call["args"],
                    "is_error": bool(result.isError),
                    "response": response,
                }
                write_fixture(out / f"{i:02d}-{call['name']}.json", rec)
                print(f"  {call['tool']} {call['name']} -> error={rec['is_error']}")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--board", required=True, type=Path, help="the Python board checkout (read only)")
    ap.add_argument("--scratch", required=True, type=Path, help="an empty scratch directory")
    ap.add_argument("--port", type=int, default=7811)
    args = ap.parse_args()

    board = args.board.resolve()
    scratch = args.scratch.resolve()
    if args.port == 7777:
        fail("port 7777 is the real board's; pick another")
    if not (board / "kanban_ui").is_dir():
        fail(f"{board} is not the Python board")
    if scratch == board or board in scratch.parents or scratch in board.parents:
        fail("the scratch dir must be outside the board checkout")

    _scrub_from[:] = sorted({str(scratch), str(scratch.resolve())}, key=len, reverse=True)
    pyboard = scratch / "pyboard"
    copy_board(board, pyboard)
    db = scratch / "fixture.db"
    mcp_db = scratch / "fixture-mcp.db"
    for p in (db, mcp_db):
        for suffix in ("", "-wal", "-shm"):
            Path(str(p) + suffix).unlink(missing_ok=True)
    env = scratch_env(scratch, pyboard, db)

    print("building the fixture database")
    build_fixture_db(pyboard, env, db)
    check_safe(db)
    shutil.copy(db, mcp_db)

    fixtures = CONTRACT / "fixtures"
    print("recording REST")
    record_rest(pyboard, env, args.port, fixtures / "rest")
    print("recording MCP")
    mcp_env = dict(env, KANBAN_DB=str(mcp_db))
    asyncio.run(record_mcp(pyboard, mcp_env, fixtures / "mcp"))
    print("done")


if __name__ == "__main__":
    main()

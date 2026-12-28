"""An ASGI app with the gate in it, on uvicorn. Every page is fetched from the simulated site."""

import asyncio
import json
import os
import sys
import threading
from pathlib import Path

import uvicorn

sys.path.insert(0, str(Path(__file__).parents[2] / "adapters/python/src"))
from wicketgate.asgi import WicketGateASGI  # noqa: E402

HOST, SITE_PORT = os.environ["ORIGIN"].split("//")[1].split(":")


async def fetch(path):
    reader, writer = await asyncio.open_connection(HOST, int(SITE_PORT))
    try:
        writer.write(b"GET %s HTTP/1.1\r\nhost: site\r\nconnection: close\r\n\r\n" % path)
        head = await reader.readuntil(b"\r\n\r\n")
        kind = head.lower().split(b"content-type: ")[1].split(b"\r\n")[0]
        return int(head[9:12]), kind, await reader.read()
    finally:
        writer.close()


async def gone(receive):
    while (await receive())["type"] != "http.disconnect":
        pass


async def app(scope, receive, send):
    page, left = asyncio.ensure_future(fetch(scope["raw_path"])), asyncio.ensure_future(gone(receive))
    await asyncio.wait({page, left}, return_when=asyncio.FIRST_COMPLETED)
    left.cancel()
    if not page.done():
        # Nobody is waiting for it any more.
        page.cancel()
        return
    status, kind, body = page.result()
    await send({"type": "http.response.start", "status": status, "headers": [(b"content-type", kind)]})
    await send({"type": "http.response.body", "body": body})


gate = WicketGateASGI(app, mode=os.environ["MODE"], capacity=float(os.environ["CAPACITY"]), secret="load test", trust_proxy=True)


async def top(scope, receive, send):
    if scope.get("path") == "/wicketgate-stats":
        await send({"type": "http.response.start", "status": 200, "headers": [(b"content-type", b"application/json")]})
        await send({"type": "http.response.body", "body": json.dumps(gate.stats()).encode()})
    else:
        await gate(scope, receive, send)


threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
uvicorn.run(top, host="127.0.0.1", port=int(os.environ["PORT"]), log_level="warning", lifespan="off")

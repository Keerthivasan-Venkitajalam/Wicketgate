"""Wicketgate for ASGI apps: FastAPI, Starlette, Quart, Django and others::

    from wicketgate.asgi import WicketGateASGI

    app.add_middleware(WicketGateASGI, secret=os.environ["WICKET_SECRET"], capacity=2)

It needs asyncio, which is what uvicorn, hypercorn and daphne run on by default. The options are
those of :class:`wicketgate.Gatekeeper`.
"""

from __future__ import annotations

import asyncio
import time
from typing import Any, Awaitable, Callable, Dict, List, Optional

from . import Gatekeeper

Message = Dict[str, Any]
Receive = Callable[[], Awaitable[Message]]
Send = Callable[[Message], Awaitable[None]]


class WicketGateASGI(Gatekeeper):
    def __init__(self, app: Callable[..., Any], **options: Any) -> None:
        super().__init__(app, **options)
        self._line: Dict[int, asyncio.Future[None]] = {}

    async def __call__(self, scope: Dict[str, Any], receive: Receive, send: Send) -> None:
        if scope["type"] != "http":
            await self.app(scope, receive, send)
            return
        headers: Dict[bytes, str] = {}
        for name, value in scope["headers"]:
            name, value = name.lower(), value.decode("latin-1")
            joint = "; " if name == b"cookie" else ", "
            headers[name] = headers[name] + joint + value if name in headers else value
        client, https = scope.get("client"), scope.get("scheme") == "https"
        ip = client[0] if client else None
        if self._trust_proxy:
            ip = headers.get(b"x-forwarded-for", "").split(",")[-1].strip() or ip
            https = headers.get(b"x-forwarded-proto", scope.get("scheme")) == "https"
        g = self._door.arrive(
            self._now(),
            int(time.time()),
            scope["method"],
            (scope.get("raw_path") or scope["path"].encode("utf-8")).decode("latin-1"),
            scope.get("query_string", b"").decode("latin-1") or None,
            ip,
            headers.get(b"user-agent", ""),
            headers.get(b"accept"),
            headers.get(b"cookie"),
            https,
            self._known(scope),
        )
        self._wake()
        if g.reply is not None:
            body = g.reply.body.encode("utf-8")
            answer = [(k.encode(), v.encode()) for k, v in g.reply.headers] + [(b"content-length", str(len(body)).encode())]
            await send({"type": "http.response.start", "status": g.reply.status, "headers": answer})
            await send({"type": "http.response.body", "body": b"" if scope["method"] == "HEAD" else body})
            return

        token, size = g.token, 0
        assert token is not None

        async def watched(message: Message) -> None:
            nonlocal size
            if message["type"] == "http.response.start":
                if g.cookie and any(k.lower() == b"content-type" and v.startswith(b"text/html") for k, v in message.get("headers", ())):
                    message = {**message, "headers": [*message["headers"], (b"set-cookie", g.cookie.encode())]}
                self._door.answered(token, message["status"], None, self._now())
                self._wake()
            elif message["type"] == "http.response.body":
                size += len(message.get("body", b""))
            await send(message)

        try:
            if g.act == "line":
                visitor = _Visitor(receive)
                receive = visitor.receive
                if not await self._stand_in_line(token, visitor):
                    return
            await self.app(scope, receive, watched)
        finally:
            self._line.pop(token, None)
            self._door.finish(token, size, self._now())
            self._wake()

    async def _stand_in_line(self, token: int, visitor: "_Visitor") -> bool:
        """Whether the visitor was still there when their turn came."""
        turn = self._line[token] = asyncio.get_running_loop().create_future()
        gone = asyncio.ensure_future(visitor.gone())
        try:
            while not turn.done():
                # Somebody has to look at the clock while people wait, or a request that never
                # ends would keep its place for ever.
                next_tick = self._door.next_tick()
                pause = None if next_tick is None else max((next_tick - self._now()) / 1000.0, 0.001)
                await asyncio.wait({turn, gone}, timeout=pause, return_when=asyncio.FIRST_COMPLETED)
                if gone.done() and gone.result():
                    return False
                self._door.tick(self._now())
                self._wake()
                if gone.done():
                    gone = asyncio.ensure_future(asyncio.Event().wait())
            return True
        finally:
            gone.cancel()

    def _wake(self) -> None:
        for token in self._door.called():
            turn = self._line.pop(token, None)
            if turn is not None and not turn.done():
                turn.set_result(None)


class _Visitor:
    """Notices when somebody leaves the line, and keeps what they had sent for the app."""

    def __init__(self, receive: Receive) -> None:
        self._receive = receive
        self._kept: List[Message] = []
        self._next: Optional[asyncio.Future[Message]] = None

    async def gone(self) -> bool:
        while True:
            self._next = asyncio.ensure_future(self._receive())
            # If the wait is over first, the app gets this message.
            message = await asyncio.shield(self._next)
            self._next = None
            if message["type"] == "http.disconnect":
                return True
            self._kept.append(message)
            if message.get("more_body"):
                # Not the place to collect an upload. The rest waits with the visitor.
                return False

    async def receive(self) -> Message:
        if self._kept:
            return self._kept.pop(0)
        if self._next is not None:
            message, self._next = self._next, None
            return await message
        return await self._receive()

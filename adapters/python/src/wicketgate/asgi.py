"""ASGI middleware for Wicketgate.

Wrap any ASGI application (FastAPI, Starlette, Quart, a bare ASGI app, …) so
that, when the app is short of capacity, cheap routes and already-browsing
visitors go first while brand-new strangers get a brief, no-JavaScript wait::

    from wicketgate.asgi import WicketGateASGI

    app = WicketGateASGI(
        app,
        capacity=8,
        mode="protect",            # start with the default "observe"
        secret=os.environ["WICKET_SECRET"],
    )

Only ``http`` requests are gated; ``lifespan``, ``websocket`` and any other
scope types are passed straight through. A request counts as *in flight* from
the moment it is admitted until the final response-body message is sent (or the
app coroutine returns), which is also when the route's cost is recorded.
"""

from __future__ import annotations

from typing import Awaitable, Callable, List, Optional, Tuple

from . import WicketGate


def _cookie_from_headers(headers) -> Optional[str]:
    """Join any ``cookie`` headers from an ASGI scope into one string."""
    if not headers:
        return None
    found: List[str] = []
    for name, value in headers:
        if name == b"cookie" or (isinstance(name, str) and name.lower() == "cookie"):
            if isinstance(value, bytes):
                found.append(value.decode("latin-1"))
            else:
                found.append(str(value))
    if not found:
        return None
    return "; ".join(found)


class WicketGateASGI:
    """Cost-aware gate as ASGI middleware.

    ``WicketGateASGI(app, **options)`` accepts the same options as
    :class:`wicketgate.WicketGate`. The underlying gate is available as
    ``.gate`` for ``.stats()`` / ``.reset()``.
    """

    def __init__(self, app: Callable, **options) -> None:
        self.app = app
        self.gate = WicketGate(**options)

    async def __call__(self, scope: dict, receive: Callable, send: Callable) -> None:
        if scope.get("type") != "http":
            await self.app(scope, receive, send)
            return

        method = scope.get("method", "GET")
        path = scope.get("path", "/") or "/"
        cookie = _cookie_from_headers(scope.get("headers") or [])

        outcome = self.gate.enter(method, path, cookie)

        if not outcome.admitted:
            # Gated (protect mode): send the 503 waiting page ourselves.
            headers: List[Tuple[bytes, bytes]] = [
                (k.encode("latin-1"), v.encode("latin-1")) for k, v in outcome.headers
            ]
            await send(
                {
                    "type": "http.response.start",
                    "status": outcome.status_code,
                    "headers": headers,
                }
            )
            await send(
                {
                    "type": "http.response.body",
                    "body": outcome.body,
                    "more_body": False,
                }
            )
            return

        # Admitted: run the wrapped app, releasing the slot when the final
        # response-body message is sent (or, as a backstop, when the app returns).
        finished = {"done": False}

        async def wrapped_send(message) -> None:
            await send(message)
            if (
                message.get("type") == "http.response.body"
                and not message.get("more_body", False)
                and not finished["done"]
            ):
                finished["done"] = True
                outcome.finish()

        try:
            await self.app(scope, receive, wrapped_send)
        finally:
            # Idempotent: covers apps that return without a final body message.
            outcome.finish()

    # Convenience pass-throughs.
    def stats(self) -> dict:
        return self.gate.stats()

    def reset(self) -> None:
        self.gate.reset()

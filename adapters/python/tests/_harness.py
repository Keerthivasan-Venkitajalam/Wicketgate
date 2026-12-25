"""In-process WSGI / ASGI doubles so the concurrency tests can drive the
middleware deterministically -- no network, no wall-clock races.

A "slow"/held request is simulated by keeping the admitted request in flight:

* WSGI: the middleware returns a closing iterator; while the test holds it
  *without closing it*, the request stays in flight. Calling ``.close()``
  (what a WSGI server does after the response) releases it.
* ASGI: a held app awaits an ``asyncio.Event`` the test controls, so the
  middleware coroutine is suspended with the slot still taken.

Tests assert on behaviour and counts, never on wall-clock times.
"""

from __future__ import annotations

from typing import Dict, List, Optional, Tuple


# ---------------------------------------------------------------------------
# WSGI
# ---------------------------------------------------------------------------


def make_environ(path: str, method: str = "GET", cookie: Optional[str] = None) -> dict:
    environ = {
        "REQUEST_METHOD": method,
        "PATH_INFO": path,
        "QUERY_STRING": "",
    }
    if cookie:
        environ["HTTP_COOKIE"] = cookie
    return environ


class WSGICapture:
    """Captures what the app / middleware passes to ``start_response``."""

    def __init__(self) -> None:
        self.status: Optional[str] = None
        self.headers: List[Tuple[str, str]] = []

    def start_response(self, status, headers, exc_info=None):
        self.status = status
        self.headers = list(headers)

    @property
    def status_code(self) -> Optional[int]:
        return int(self.status.split(" ", 1)[0]) if self.status else None

    def header(self, name: str) -> Optional[str]:
        low = name.lower()
        for k, v in self.headers:
            if k.lower() == low:
                return v
        return None

    def set_cookie(self) -> Optional[str]:
        return self.header("set-cookie")

    def cookie_pair(self) -> Optional[str]:
        sc = self.set_cookie()
        return sc.split(";", 1)[0] if sc else None


def ok_app(environ, start_response):
    """A fast WSGI app that responds immediately."""
    start_response("200 OK", [("Content-Type", "text/plain; charset=utf-8")])
    return [b"ok"]


def drive_wsgi(mw, environ) -> Tuple[WSGICapture, object]:
    """Call the middleware; return (capture, response_iterable).

    For an admitted request the iterable is a closing iterator -- the caller
    decides when to ``finish_wsgi`` it (releasing the in-flight slot). For a
    gated request it is a plain ``[body]`` list.
    """
    cap = WSGICapture()
    result = mw(environ, cap.start_response)
    return cap, result


def finish_wsgi(result) -> bytes:
    """Consume and close a response iterable, as a WSGI server would."""
    body = b"".join(result)
    close = getattr(result, "close", None)
    if callable(close):
        close()
    return body


def body_of(result) -> bytes:
    """Read a gated response body without closing anything that matters."""
    return b"".join(result)


# ---------------------------------------------------------------------------
# ASGI
# ---------------------------------------------------------------------------


def make_scope(path: str, method: str = "GET", cookie: Optional[str] = None, hold: bool = False) -> dict:
    headers: List[Tuple[bytes, bytes]] = []
    if cookie:
        headers.append((b"cookie", cookie.encode("latin-1")))
    scope = {
        "type": "http",
        "method": method,
        "path": path,
        "headers": headers,
        "query_string": b"",
    }
    if hold:
        scope["_hold"] = True
    return scope


class ASGISend:
    """Collects the ASGI messages an app / middleware sends."""

    def __init__(self) -> None:
        self.messages: List[dict] = []

    async def __call__(self, message) -> None:
        self.messages.append(message)

    @property
    def status(self) -> Optional[int]:
        for m in self.messages:
            if m.get("type") == "http.response.start":
                return m.get("status")
        return None

    @property
    def body(self) -> bytes:
        return b"".join(
            m.get("body", b"") for m in self.messages if m.get("type") == "http.response.body"
        )

    def header(self, name: str) -> Optional[str]:
        low = name.lower().encode("latin-1")
        for m in self.messages:
            if m.get("type") == "http.response.start":
                for k, v in m.get("headers", []):
                    if k.lower() == low:
                        return v.decode("latin-1")
        return None

    def set_cookie(self) -> Optional[str]:
        return self.header("set-cookie")

    def cookie_pair(self) -> Optional[str]:
        sc = self.set_cookie()
        return sc.split(";", 1)[0] if sc else None


async def empty_receive():
    return {"type": "http.request", "body": b"", "more_body": False}

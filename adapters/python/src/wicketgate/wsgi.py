"""Wicketgate for WSGI apps: Flask, Django, Bottle, Pyramid and others::

    from wicketgate.wsgi import WicketGateWSGI

    app.wsgi_app = WicketGateWSGI(app.wsgi_app, secret=os.environ["WICKET_SECRET"], capacity=2)

A request that stands in line keeps its thread, so the server needs a good deal more threads
than ``capacity``. The options are those of :class:`wicketgate.Gatekeeper`.
"""

from __future__ import annotations

import threading
import time
from typing import Any, Callable, Dict, Iterable, Iterator, List, Optional, Tuple
from urllib.parse import quote

from . import Gatekeeper

_REASONS = {403: "403 Forbidden", 429: "429 Too Many Requests", 503: "503 Service Unavailable"}


class WicketGateWSGI(Gatekeeper):
    def __init__(self, app: Callable[..., Any], **options: Any) -> None:
        super().__init__(app, **options)
        self._lock = threading.Lock()
        self._line: Dict[int, threading.Event] = {}

    def stats(self) -> Dict[str, Any]:
        with self._lock:
            return super().stats()

    def __call__(self, environ: Dict[str, Any], start_response: Callable[..., Any]) -> Iterable[bytes]:
        path, query = _target(environ)
        ip, https = environ.get("REMOTE_ADDR"), environ.get("wsgi.url_scheme") == "https"
        if self._trust_proxy:
            ip = environ.get("HTTP_X_FORWARDED_FOR", "").split(",")[-1].strip() or ip
            https = environ.get("HTTP_X_FORWARDED_PROTO", environ.get("wsgi.url_scheme")) == "https"
        lane = self._known(environ)
        with self._lock:
            g = self._door.arrive(
                self._now(),
                int(time.time()),
                environ.get("REQUEST_METHOD", "GET"),
                path,
                query,
                ip,
                environ.get("HTTP_USER_AGENT", ""),
                environ.get("HTTP_ACCEPT"),
                environ.get("HTTP_COOKIE"),
                https,
                lane,
            )
            if g.act == "line":
                self._line[g.token] = threading.Event()
            self._wake()
        if g.reply is not None:
            body = g.reply.body.encode("utf-8")
            start_response(_REASONS[g.reply.status], g.reply.headers + [("content-length", str(len(body)))])
            return [] if environ.get("REQUEST_METHOD") == "HEAD" else [body]
        if g.act == "line":
            self._stand_in_line(g.token)
        return self._let_in(g.token, g.cookie, environ, start_response)

    def _stand_in_line(self, token: int) -> None:
        with self._lock:
            turn = self._line.get(token)
            next_tick = self._door.next_tick()
        while turn is not None:
            # Somebody has to look at the clock while people wait, or a request that never ends
            # would keep its place for ever.
            pause = 1.0 if next_tick is None else min(max((next_tick - self._now()) / 1000.0, 0.001), 1.0)
            if turn.wait(pause):
                return
            with self._lock:
                self._door.tick(self._now())
                self._wake()
                next_tick = self._door.next_tick()

    def _let_in(self, token: int, cookie: Optional[str], environ: Dict[str, Any], start_response: Callable[..., Any]) -> Iterable[bytes]:
        status = 200

        def start(line: str, headers: List[Tuple[str, str]], *exc: Any) -> Any:
            nonlocal status
            status = int(line[:3])
            if cookie and any(k.lower() == "content-type" and v.startswith("text/html") for k, v in headers):
                headers = [*headers, ("Set-Cookie", cookie)]
            return start_response(line, headers, *exc)

        def answered() -> None:
            with self._lock:
                self._door.answered(token, status, None, self._now())
                self._wake()

        def finish(size: int) -> None:
            with self._lock:
                self._door.finish(token, size, self._now())
                self._wake()

        try:
            body = self.app(environ, start)
        except BaseException:
            finish(0)
            raise
        if type(body) in (list, tuple):
            # Servers send short answers with their length if they can see that it is a list.
            answered()
            return _Whole(body, finish)
        return _Parts(body, answered, finish)

    def _wake(self) -> None:
        for token in self._door.called():
            turn = self._line.pop(token, None)
            if turn is not None:
                turn.set()


class _Whole(list):  # type: ignore[type-arg]
    """An answer that is ready in full."""

    def __init__(self, body: Iterable[bytes], finish: Callable[[int], None]) -> None:
        super().__init__(body)
        self._finish: Optional[Callable[[int], None]] = finish

    def close(self) -> None:
        finish, self._finish = self._finish, None
        if finish:
            finish(sum(map(len, self)))


class _Parts:
    """An answer that is still being made."""

    def __init__(self, body: Iterable[bytes], answered: Callable[[], None], finish: Callable[[int], None]) -> None:
        self._body = body
        self._parts = iter(body)
        self._answered: Optional[Callable[[], None]] = answered
        self._finish: Optional[Callable[[int], None]] = finish
        self._size = 0

    def __iter__(self) -> Iterator[bytes]:
        return self

    def __next__(self) -> bytes:
        try:
            part = next(self._parts)
        finally:
            answered, self._answered = self._answered, None
            if answered:
                answered()
        self._size += len(part)
        return part

    def close(self) -> None:
        finish, self._finish = self._finish, None
        try:
            if hasattr(self._body, "close"):
                self._body.close()
        finally:
            if finish:
                finish(self._size)


def _target(environ: Dict[str, Any]) -> Tuple[str, Optional[str]]:
    """Path and query as the visitor sent them, percent-encoded."""
    raw = environ.get("REQUEST_URI") or environ.get("RAW_URI")
    if raw and raw.startswith("/"):
        path, _, query = raw.partition("?")
        return path, query or None
    path = environ.get("SCRIPT_NAME", "") + environ.get("PATH_INFO", "")
    return quote(path.encode("latin-1", "replace"), safe="/!$&'()*+,;=:@~") or "/", environ.get("QUERY_STRING") or None

"""WSGI middleware for Wicketgate.

Wrap any WSGI application (Flask, Django, bottle, Pyramid, a bare ``wsgiref``
app, …) so that, when the app is short of capacity, cheap routes and
already-browsing visitors go first while brand-new strangers get a brief,
no-JavaScript wait::

    from wicketgate.wsgi import WicketGateWSGI

    application = WicketGateWSGI(
        application,
        capacity=8,
        mode="protect",            # start with the default "observe"
        secret=os.environ["WICKET_SECRET"],
    )

The middleware counts a request as *in flight* from the moment it is admitted
until the WSGI server closes the response iterable (or it is fully consumed),
which is also when the route's measured cost is recorded.
"""

from __future__ import annotations

from typing import Callable, Iterable, List, Optional, Tuple

from . import WicketGate


class _ClosingIterator:
    """Wraps the app's response iterable so the request is marked finished when
    the server closes it (or it is exhausted). This is how in-flight count and
    per-route cost are released for WSGI."""

    def __init__(self, iterable: Iterable[bytes], on_close: Callable[[], None]) -> None:
        self._iterable = iterable
        self._iterator = iter(iterable)
        self._on_close = on_close
        self._closed = False

    def __iter__(self) -> "_ClosingIterator":
        return self

    def __next__(self) -> bytes:
        return next(self._iterator)

    def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        try:
            inner_close = getattr(self._iterable, "close", None)
            if callable(inner_close):
                inner_close()
        finally:
            self._on_close()


class WicketGateWSGI:
    """Cost-aware gate as WSGI middleware.

    ``WicketGateWSGI(app, **options)`` accepts the same options as
    :class:`wicketgate.WicketGate`. The underlying gate is available as
    ``.gate`` for ``.stats()`` / ``.reset()``.
    """

    def __init__(self, app: Callable, **options) -> None:
        self.app = app
        self.gate = WicketGate(**options)

    def __call__(self, environ: dict, start_response: Callable):
        method = environ.get("REQUEST_METHOD", "GET")
        path = environ.get("PATH_INFO", "/") or "/"
        cookie = environ.get("HTTP_COOKIE")

        outcome = self.gate.enter(method, path, cookie)

        if not outcome.admitted:
            # Gated (protect mode): send the 503 waiting page ourselves.
            status = "{} Service Unavailable".format(outcome.status_code)
            headers: List[Tuple[str, str]] = list(outcome.headers)
            start_response(status, headers)
            return [outcome.body]

        # Admitted: run the wrapped app, and release the slot when the response
        # iterable is closed by the server.
        try:
            result = self.app(environ, start_response)
        except BaseException:
            outcome.finish()
            raise
        return _ClosingIterator(result, outcome.finish)

    # Convenience pass-throughs.
    def stats(self) -> dict:
        return self.gate.stats()

    def reset(self) -> None:
        self.gate.reset()

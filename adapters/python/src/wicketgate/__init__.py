"""wicketgate — cost-aware rate limiting for in-process Python apps.

This is a lightweight Python *sibling* of the Wicketgate reverse proxy (the
full, measured engine is the Rust program in this repository). It implements the
same idea — when the server is short of capacity, cheap requests and
already-browsing visitors go first while brand-new strangers get a brief,
no-JavaScript wait — as WSGI and ASGI middleware you can add to an app that
cannot put a separate proxy in front of it.

No CAPTCHA, no client-side JavaScript, no account. A signed cookie lets a visitor
who already waited be favored next time.

The framework-agnostic core lives here:

* :class:`WicketGate` — the decision engine (in-flight budget, per-route EWMA
  cost, signed returning-visitor cookie, observe/protect modes).
* :class:`WicketGateWSGI` — WSGI middleware (Flask, Django, bottle, …).
* :class:`WicketGateASGI` — ASGI middleware (FastAPI, Starlette, …).

Only the Python standard library is used (``hmac``, ``hashlib``, ``time``,
``threading``, ``secrets``, ``base64``).
"""

from __future__ import annotations

import base64
import hashlib
import hmac
import re
import secrets
import threading
import time
import warnings
from typing import Callable, Dict, List, Optional, Sequence, Union

__all__ = [
    "WicketGate",
    "WicketGateWSGI",
    "WicketGateASGI",
    "Admission",
    "Rejection",
    "waiting_page",
    "route_shape",
    "__version__",
]

__version__ = "0.1.0"

# A route is classified as one of these when the server is short of capacity.
Cost = str  # "cheap" | "expensive"
# Operating mode. "observe" never blocks; "protect" enforces the gate.
Mode = str  # "observe" | "protect"

#: Why an admitted request was let in.
_REASONS = ("open", "under_budget", "cheap", "returning")

_COOKIE_PREFIX = "v1"

# Accepted types for an open-path entry: an exact string, a prefix string (ends
# in "/"), or a compiled regular expression.
OpenPath = Union[str, "re.Pattern[str]"]

# A custom cost classifier: given (method, path) it returns "cheap" or
# "expensive", overriding the automatic per-route latency measurement.
Classifier = Callable[[str, str], str]


# ---------------------------------------------------------------------------
# Route shaping
# ---------------------------------------------------------------------------

_NUM_RE = re.compile(r"^\d+$")
_HEX_RE = re.compile(r"^[0-9a-f]{8,}$", re.IGNORECASE)
_UUID_RE = re.compile(
    r"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$",
    re.IGNORECASE,
)


def _normalize_segment(seg: str) -> str:
    """Fold an id-looking path segment to ``#`` so similar pages share a cost."""
    if seg == "":
        return seg
    # Pure number, or a long hex / id-looking token, becomes a placeholder so
    # ``/user/42/commit/9f3c...`` and ``/user/99/commit/77ab...`` share one cost.
    if _NUM_RE.match(seg):
        return "#"
    if _HEX_RE.match(seg):
        return "#"
    if _UUID_RE.match(seg):
        return "#"
    return seg


def _path_of(url: Optional[str]) -> str:
    """Strip any query string / fragment, defaulting an empty path to ``/``."""
    raw = url if url is not None else "/"
    end = len(raw)
    q = raw.find("?")
    h = raw.find("#")
    if q >= 0:
        end = min(end, q)
    if h >= 0:
        end = min(end, h)
    path = raw[:end]
    return path if path != "" else "/"


def route_shape(method: str, path: str) -> str:
    """Return the folded ``"METHOD /shape"`` key a route's cost is stored under."""
    segs = [_normalize_segment(s) for s in path.split("/")]
    joined = "/".join(segs) or "/"
    return "{} {}".format((method or "GET").upper(), joined)


# ---------------------------------------------------------------------------
# Signed returning-visitor cookie
# ---------------------------------------------------------------------------


class _CookieSigner:
    """Mints and verifies the tiny, personal-data-free returning-visitor cookie.

    The value is ``v1.<issued-seconds>.<nonce>.<hmac>`` where the HMAC is
    SHA-256 over ``v1.<issued>.<nonce>`` using the gate's secret. Verification
    is constant time, so a forged or altered cookie is simply treated as a new
    stranger.
    """

    def __init__(self, key: bytes, ttl_s: float) -> None:
        self._key = key
        self._ttl_s = ttl_s

    def _sign(self, payload: str) -> str:
        mac = hmac.new(self._key, payload.encode("utf-8"), hashlib.sha256).digest()
        return base64.urlsafe_b64encode(mac).rstrip(b"=").decode("ascii")

    def mint(self, now: float) -> str:
        issued = int(now)
        nonce = base64.urlsafe_b64encode(secrets.token_bytes(9)).rstrip(b"=").decode("ascii")
        payload = "{}.{}.{}".format(_COOKIE_PREFIX, issued, nonce)
        return "{}.{}".format(payload, self._sign(payload))

    def verify(self, value: str, now: float) -> bool:
        parts = value.split(".")
        if len(parts) != 4:
            return False
        ver, issued_raw, nonce, mac = parts
        if ver != _COOKIE_PREFIX:
            return False
        payload = "{}.{}.{}".format(ver, issued_raw, nonce)
        # Constant-time comparison of the signature.
        if not hmac.compare_digest(mac, self._sign(payload)):
            return False
        try:
            issued = int(issued_raw)
        except ValueError:
            return False
        if now - issued > self._ttl_s:
            return False
        if issued - now > 60:  # issued implausibly in the future
            return False
        return True


# ---------------------------------------------------------------------------
# The no-JavaScript waiting page
# ---------------------------------------------------------------------------


def waiting_page(retry_after_seconds: int) -> str:
    """The small, self-refreshing HTML page a waiting stranger is shown."""
    plural = "" if retry_after_seconds == 1 else "s"
    return (
        "<!doctype html>\n"
        '<html lang="en">\n<head>\n'
        '<meta charset="utf-8">\n'
        '<meta name="viewport" content="width=device-width, initial-scale=1">\n'
        '<meta http-equiv="refresh" content="{retry}">\n'
        "<title>One moment, please</title>\n"
        "<style>\n"
        ":root{{color-scheme:light dark}}\n"
        "body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;"
        "font:16px/1.5 system-ui,-apple-system,Segoe UI,Roboto,sans-serif;background:#f6f7f9;color:#1a1a1a}}\n"
        "@media (prefers-color-scheme:dark){{body{{background:#0f1115;color:#e7e9ee}}}}\n"
        "main{{max-width:30rem;padding:2rem;text-align:center}}\n"
        "h1{{font-size:1.4rem;margin:0 0 .75rem}}\n"
        "p{{margin:.5rem 0}}\n"
        ".small{{opacity:.65;font-size:.85rem}}\n"
        "</style>\n</head>\n<body>\n<main>\n"
        "<h1>One moment, please</h1>\n"
        "<p>This site is busy, so visitors are taking turns. This page will continue by itself "
        "in about {retry} second{plural} \u2014 no need to do anything.</p>\n"
        '<p class="small">No JavaScript, no puzzle. If it does not continue, reload the page.</p>\n'
        "</main>\n</body>\n</html>\n"
    ).format(retry=retry_after_seconds, plural=plural)


# ---------------------------------------------------------------------------
# Decision results
# ---------------------------------------------------------------------------


class Admission:
    """Returned by :meth:`WicketGate.enter` when a request is let through.

    The adapter MUST call :meth:`finish` exactly once when the response is
    complete (idempotent), so the in-flight count is released and the route's
    measured cost is updated.
    """

    __slots__ = ("admitted", "reason", "_gate", "_shape", "_start_ms", "_done")

    def __init__(self, gate: "WicketGate", reason: str, shape: str, start_ms: float) -> None:
        self.admitted = True
        self.reason = reason
        self._gate = gate
        self._shape = shape
        self._start_ms = start_ms
        self._done = False

    def finish(self) -> None:
        if self._done:
            return
        self._done = True
        elapsed_ms = max(0.0, (time.monotonic() * 1000.0) - self._start_ms)
        self._gate._finish(self._shape, elapsed_ms)


class Rejection:
    """Returned by :meth:`WicketGate.enter` when a request is gated (protect mode).

    Carries everything an adapter needs to send the 503 waiting page: the status
    code, the response headers (including ``Retry-After`` and ``Set-Cookie``),
    and the HTML body as bytes.
    """

    __slots__ = ("admitted", "status_code", "headers", "body", "retry_after")

    def __init__(
        self,
        status_code: int,
        headers: List,
        body: bytes,
        retry_after: int,
    ) -> None:
        self.admitted = False
        self.status_code = status_code
        self.headers = headers  # list[tuple[str, str]]
        self.body = body
        self.retry_after = retry_after


# ---------------------------------------------------------------------------
# The core gate
# ---------------------------------------------------------------------------


class WicketGate:
    """The framework-agnostic decision engine.

    Options mirror the ``@wicketgate/node`` middleware:

    :param capacity: Max requests in flight before the gate starts favoring.
        A good first guess is the number of CPU cores. Default 8 (min 1).
    :param mode: ``"observe"`` (default) records what *would* have been gated
        but blocks nothing; ``"protect"`` sends new strangers the waiting page
        when over budget.
    :param secret: Key that signs the returning-visitor cookie. Set a stable
        value in production; if omitted an ephemeral per-process secret is
        generated (and a one-time warning is issued) so cookies work but do not
        survive a restart. May be ``str`` or ``bytes``.
    :param patience_s: How long, in **seconds**, a waiting stranger is asked to
        wait. Drives the ``Retry-After`` header and the page's refresh.
        Default 4.
    :param cost: Optional ``(method, path) -> "cheap" | "expensive"`` classifier
        that overrides the automatic per-route latency measurement.
    :param expensive_ms: A measured route whose EWMA latency is at or above this
        many **milliseconds** is treated as ``"expensive"``. Default 150.
    :param unknown_cost: What to assume for a route not yet measured. Default
        ``"expensive"`` — when nothing is known, protect the server.
    :param ewma_alpha: EWMA smoothing factor in (0, 1] for per-route latency.
        Default 0.3.
    :param open_paths: Paths that are never gated. A ``str`` ending in ``/``
        matches by prefix, a plain ``str`` matches exactly, and a compiled
        ``re.Pattern`` is searched against the path. Defaults to
        ``["/robots.txt", "/.well-known/"]``.
    :param cookie_ttl_s: How long a returning-visitor cookie stays valid, in
        seconds. Default 3600 (one hour).
    :param cookie_secure: Add the ``Secure`` attribute to the cookie. Default
        ``False`` so it works on plain-HTTP localhost; set ``True`` behind HTTPS.
    :param cookie_name: Name of the returning-visitor cookie. Default
        ``"wicket"``.
    :param silent: Suppress the one-time warning issued when no ``secret`` is
        supplied.
    """

    def __init__(
        self,
        *,
        capacity: int = 8,
        mode: Mode = "observe",
        secret: Optional[Union[str, bytes]] = None,
        patience_s: float = 4.0,
        cost: Optional[Classifier] = None,
        expensive_ms: float = 150.0,
        unknown_cost: Cost = "expensive",
        ewma_alpha: float = 0.3,
        open_paths: Optional[Sequence[OpenPath]] = None,
        cookie_ttl_s: float = 60 * 60.0,
        cookie_secure: bool = False,
        cookie_name: str = "wicket",
        silent: bool = False,
    ) -> None:
        self._capacity = max(1, int(capacity))
        self._mode: Mode = "protect" if mode == "protect" else "observe"
        self._patience_s = max(0.0, float(patience_s))
        self._retry_after = max(1, _ceil(self._patience_s))
        self._cost_fn = cost
        self._expensive_ms = max(0.0, float(expensive_ms))
        self._unknown_cost: Cost = "cheap" if unknown_cost == "cheap" else "expensive"
        self._alpha = _clamp01(ewma_alpha)
        self._cookie_ttl_s = max(1.0, float(cookie_ttl_s))
        self._cookie_secure = bool(cookie_secure)
        self._cookie_name = cookie_name

        key: Optional[bytes]
        if secret is None:
            key = secrets.token_bytes(32)
            if not silent:
                warnings.warn(
                    "[wicketgate] No `secret` given - using a random per-process "
                    "secret. Returning-visitor cookies will not survive a restart. "
                    "Set `secret` in production.",
                    stacklevel=2,
                )
        elif isinstance(secret, bytes):
            key = secret
        else:
            key = secret.encode("utf-8")
        self._signer = _CookieSigner(key, self._cookie_ttl_s)

        if open_paths is None:
            self._open_paths: List[OpenPath] = ["/robots.txt", "/.well-known/"]
        else:
            self._open_paths = list(open_paths)

        # Mutable state, guarded by the lock.
        self._lock = threading.Lock()
        self._routes: Dict[str, Dict[str, float]] = {}
        self._inflight = 0
        self._admitted = 0
        self._gated = 0
        self._would_gate = 0
        self._by_reason: Dict[str, int] = {r: 0 for r in _REASONS}

    # -- public API ---------------------------------------------------------

    @property
    def capacity(self) -> int:
        return self._capacity

    @property
    def mode(self) -> Mode:
        return self._mode

    def enter(
        self,
        method: str,
        path: str,
        cookie_header: Optional[str] = None,
        now: Optional[float] = None,
    ) -> Union[Admission, Rejection]:
        """Observe a request and decide what to do with it.

        Returns an :class:`Admission` (the adapter runs the app and later calls
        ``.finish()``) or, in protect mode only, a :class:`Rejection` (the
        adapter sends the 503 waiting page).
        """
        if now is None:
            now = time.time()
        clean_path = _path_of(path)
        shape = route_shape(method, clean_path)

        with self._lock:
            reason = self._decide_locked(method, clean_path, shape, cookie_header, now)
            if reason == "gate":
                self._would_gate += 1
                if self._mode == "protect":
                    self._gated += 1
                    return self._build_rejection(now)
                # observe: record what would have happened, but let it through.
                reason = "under_budget"
            self._admitted += 1
            self._by_reason[reason] += 1
            self._inflight += 1

        start_ms = time.monotonic() * 1000.0
        return Admission(self, reason, shape, start_ms)

    def stats(self) -> Dict:
        """A snapshot of what the gate has seen so far."""
        with self._lock:
            routes: Dict[str, Dict] = {}
            for key, r in self._routes.items():
                routes[key] = {
                    "ewma_ms": round(r["ewma_ms"], 2),
                    "samples": int(r["samples"]),
                    "cost": self._cost_of_shape_locked(key),
                }
            return {
                "mode": self._mode,
                "capacity": self._capacity,
                "inflight": self._inflight,
                "admitted": self._admitted,
                "gated": self._gated,
                "would_gate": self._would_gate,
                "by_reason": dict(self._by_reason),
                "routes": routes,
            }

    def reset(self) -> None:
        """Reset all counters and learned route costs (mainly for tests)."""
        with self._lock:
            self._routes.clear()
            self._inflight = 0
            self._admitted = 0
            self._gated = 0
            self._would_gate = 0
            for r in _REASONS:
                self._by_reason[r] = 0

    # -- internals (assume the lock is held unless noted) -------------------

    def _decide_locked(
        self,
        method: str,
        path: str,
        shape: str,
        cookie_header: Optional[str],
        now: float,
    ) -> str:
        if self._is_open(path):
            return "open"
        if self._inflight < self._capacity:
            return "under_budget"
        # Over budget: cheap pages keep flowing, returning visitors are favored,
        # brand-new strangers wait.
        if self._classify_locked(method, path, shape) == "cheap":
            return "cheap"
        cookie = self._read_cookie(cookie_header)
        if cookie is not None and self._signer.verify(cookie, now):
            return "returning"
        return "gate"

    def _classify_locked(self, method: str, path: str, shape: str) -> Cost:
        if self._cost_fn is not None:
            return "cheap" if self._cost_fn(method, path) == "cheap" else "expensive"
        return self._cost_of_shape_locked(shape)

    def _cost_of_shape_locked(self, shape: str) -> Cost:
        r = self._routes.get(shape)
        if not r or r["samples"] == 0:
            return self._unknown_cost
        return "cheap" if r["ewma_ms"] < self._expensive_ms else "expensive"

    def _is_open(self, path: str) -> bool:
        for entry in self._open_paths:
            if isinstance(entry, str):
                if entry.endswith("/"):
                    if path == entry or path.startswith(entry):
                        return True
                elif path == entry:
                    return True
            elif hasattr(entry, "search"):  # a compiled re.Pattern
                if entry.search(path):
                    return True
        return False

    def _read_cookie(self, header: Optional[str]) -> Optional[str]:
        if not header:
            return None
        for pair in header.split(";"):
            eq = pair.find("=")
            if eq < 0:
                continue
            name = pair[:eq].strip()
            if name == self._cookie_name:
                return pair[eq + 1 :].strip()
        return None

    def _serialize_cookie(self, value: str) -> str:
        attrs = [
            "{}={}".format(self._cookie_name, value),
            "Path=/",
            "HttpOnly",
            "SameSite=Lax",
            "Max-Age={}".format(int(self._cookie_ttl_s)),
        ]
        if self._cookie_secure:
            attrs.append("Secure")
        return "; ".join(attrs)

    def _build_rejection(self, now: float) -> Rejection:
        retry = self._retry_after
        headers = [
            ("Retry-After", str(retry)),
            ("Content-Type", "text/html; charset=utf-8"),
            ("Cache-Control", "no-store"),
            ("Set-Cookie", self._serialize_cookie(self._signer.mint(now))),
        ]
        body = waiting_page(retry).encode("utf-8")
        return Rejection(503, headers, body, retry)

    def _finish(self, shape: str, elapsed_ms: float) -> None:
        with self._lock:
            if self._inflight > 0:
                self._inflight -= 1
            self._record_cost_locked(shape, elapsed_ms)

    def _record_cost_locked(self, shape: str, ms: float) -> None:
        r = self._routes.get(shape)
        if r is None:
            self._routes[shape] = {"ewma_ms": ms, "samples": 1}
        else:
            r["ewma_ms"] = self._alpha * ms + (1 - self._alpha) * r["ewma_ms"]
            r["samples"] += 1


# ---------------------------------------------------------------------------
# Small numeric helpers
# ---------------------------------------------------------------------------


def _clamp01(n: float) -> float:
    try:
        v = float(n)
    except (TypeError, ValueError):
        return 0.3
    if v != v or v <= 0:  # NaN or non-positive
        return 0.3
    if v > 1:
        return 1.0
    return v


def _ceil(seconds: float) -> int:
    i = int(seconds)
    return i if i == seconds else i + 1


# Adapters are imported last so the core above is fully defined first.
from .wsgi import WicketGateWSGI  # noqa: E402
from .asgi import WicketGateASGI  # noqa: E402

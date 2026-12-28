"""The gate, its line and its waiting page. Follows ``wicketgate-core/src/engine.rs`` and
``door.rs``, and is checked against recordings of them. It reads no clock and waits for nothing:
that is up to the WSGI and ASGI middleware."""

from __future__ import annotations

import heapq
import re
from typing import Any, Dict, List, NamedTuple, Optional, Sequence, Tuple

from . import _page as page
from ._cost import CostModel, service_time
from ._gate import ADMIT, LANES, REFUSE, WAIT, Gate, Limits, Line, hold_ms
from ._pass import PASS, PASS_S, TICKET, TICKET_S, Signer, Token, set_cookie, split_cookies

RIPE_S = 4
SETTLED_S = 60

ALWAYS_OPEN = (
    "/robots.txt",
    "/favicon.ico",
    "/.well-known/**",
    "/**/info/refs",
    "/**/git-upload-pack",
    "/**/git-receive-pack",
    "/**/info/lfs/**",
)


def _pattern(p: str) -> str:
    """``*`` stands for part of one segment, ``**`` for any number of segments."""
    out = ""
    for seg in p.split("/"):
        if seg == "**":
            out += "(?:/[^/]+)*"
        elif seg:
            out += "/" + "[^/]*".join(re.escape(part) for part in seg.split("*"))
    return out


class Reply(NamedTuple):
    """An answer to send instead of the app's own."""

    status: int
    headers: List[Tuple[str, str]]
    body: str


class Greeting(NamedTuple):
    """``token`` is set for requests that may go (``act`` is ``go``) or stand in line (``line``)."""

    act: str
    token: Optional[int]
    reply: Optional[Reply]
    cookie: Optional[str]
    lane: str
    verdict: str
    why: str
    expected_ms: float


_LINE, _SITE, _FREE = 0, 1, 2


class _Job:
    __slots__ = ("lane", "verdict", "expected_ms", "queued", "path", "query", "start", "company", "place", "until", "answer")

    def __init__(self, lane: str, verdict: str, expected_ms: float, path: str, query: Optional[str], now_ms: float) -> None:
        self.lane = lane
        self.verdict = verdict
        self.expected_ms = expected_ms
        # Still counted as work the app has ahead of it.
        self.queued = verdict == ADMIT
        self.path = path
        self.query = query
        self.start = now_ms
        self.company = 0
        self.place = _LINE
        self.until = 0.0
        # Status, milliseconds of work, and company while it was done.
        self.answer: Optional[Tuple[int, float, float]] = None


class Door:
    def __init__(
        self,
        limits: Limits,
        signer: Signer,
        seed: int,
        now_ms: float,
        *,
        protect: bool = False,
        block_collectors: bool = False,
        open: Sequence[str] = (),
        forget_ms: Optional[float] = None,
    ) -> None:
        self.protect = protect
        self.limits = limits
        self.costs = CostModel()
        self.gate = Gate(limits, now_ms / 1000.0)
        self._block_collectors = block_collectors
        self._open = re.compile("|".join("(?:{})".format(_pattern(p)) for p in (*ALWAYS_OPEN, *open)))
        self._forget_ms = forget_ms
        self._line: Line[int] = Line(limits.capacity)
        self._signer = signer
        self._seed = seed
        self._jobs: Dict[int, _Job] = {}
        self._next = 0
        self._due: List[Tuple[float, int, int]] = []
        self._added = 0
        self._called: List[int] = []
        self._in_flight = 0
        self._backlog_ms = 0.0
        self._counts = {lane: {"admitted": 0, "waited": 0, "refused": 0} for lane in LANES}

    def is_open(self, path: str) -> bool:
        tidy = "".join("/" + s for s in path.split("/") if s)
        return self._open.fullmatch(tidy) is not None and tidy.count("/") <= 64

    def _who(
        self, path: str, lane: Optional[str], ip: Optional[str], user_agent: str, cookie: Optional[str], unix_s: int
    ) -> Tuple[str, Optional[Token], float, str]:
        if self.is_open(path):
            return "open", None, 0.0, "always open"
        if lane is not None:
            return lane, None, 0.0, "known to the site"
        value = split_cookies(cookie)[0] if cookie else None
        t = self._signer.open(value, ip, user_agent, unix_s) if value else None
        if t is None:
            return "stranger", None, 0.0, "first visit"
        age = max(unix_s - t.issued, 0)
        if t.kind == PASS:
            if age >= SETTLED_S:
                return "regular", t, 0.0, "has been here a while"
            return "newcomer", t, 0.0, "arrived a moment ago"
        if age >= RIPE_S:
            return "newcomer", t, float(age), "waited their turn"
        return "stranger", t, float(age), "came back too soon"

    def arrive(
        self,
        now_ms: float,
        unix_s: int,
        method: str,
        path: str,
        query: Optional[str] = None,
        ip: Optional[str] = None,
        user_agent: str = "",
        accept: Optional[str] = None,
        cookie: Optional[str] = None,
        https: bool = False,
        lane: Optional[str] = None,
    ) -> Greeting:
        """Decides what happens to a request."""
        self.tick(now_ms)
        now_s = now_ms / 1000.0
        lane, t, waited_s, why = self._who(path, lane, ip, user_agent, cookie, unix_s)
        wants_page = method in ("GET", "HEAD") and accept is not None and "text/html" in accept
        expected = self.costs.estimate(path, query)
        if lane == "collector" and self._block_collectors:
            verdict, wait_s = REFUSE, 0
        else:
            verdict, wait_s = self.gate.decide(now_s, lane, expected, t.visitor if t else None, waited_s, self._backlog_ms)
        act = verdict if self.protect else ADMIT

        # No cookie is set on a quiet site: it has no reason to tell visitors apart.
        issue = None
        if wants_page and lane in ("stranger", "newcomer") and self.protect:
            if act == ADMIT and (t is None or t.kind != PASS) and (t is not None or self.gate.under_pressure(now_s)):
                issue = PASS, PASS_S
            elif act == WAIT and t is None:
                issue = TICKET, TICKET_S
        set_cookie_header = None
        if issue is not None:
            token = Token(issue[0], t.visitor if t else self._fresh_id(), unix_s)
            set_cookie_header = set_cookie(self._signer.seal(token, ip, user_agent), issue[1], https)
        # A ticket that is not ripe yet only needs the time that is left.
        if act == WAIT and t is not None and t.kind == TICKET and lane == "stranger":
            wait_s = max(RIPE_S - max(unix_s - t.issued, 0), 1)
        if act == ADMIT:
            self._in_flight += 1
            # While observing, requests that would have waited are not part of the preview's queue.
            if verdict == ADMIT:
                self._backlog_ms += expected

        self._counts[lane][{ADMIT: "admitted", WAIT: "waited", REFUSE: "refused"}[verdict]] += 1
        if act == WAIT:
            return Greeting("reply", None, _wait(wait_s, wants_page, set_cookie_header), None, lane, verdict, why, expected)
        if act == REFUSE:
            return Greeting("reply", None, _reply(403, False, page.refused(why)), None, lane, verdict, why, expected)

        number = self._next
        self._next += 1
        job = self._jobs[number] = _Job(lane, verdict, expected, path, query, now_ms)
        # While observing, the app is left exactly as it was.
        company = self._line.enter(expected) if self.protect else self._line.force()
        if company is None:
            self._line.wait(now_ms, lane, expected, number)
            return Greeting("line", number, None, set_cookie_header, lane, verdict, why, expected)
        self._begin(number, job, company, now_ms)
        return Greeting("go", number, None, set_cookie_header, lane, verdict, why, expected)

    def answered(self, token: int, status: int, work_ms: Optional[float], now_ms: float) -> None:
        """The app has begun to answer."""
        self.tick(now_ms)
        job = self._jobs.get(token)
        if job is None or job.answer is not None or job.place == _LINE:
            return
        holding = job.place != _FREE
        company = job.company + self._line.working + (0 if holding else 1)
        job.place = _FREE
        job.answer = status, max(now_ms - job.start if work_ms is None else work_ms, 0.0), company / 2.0
        self._unqueue(job)
        if holding:
            self._release(now_ms)

    def finish(self, token: int, size: int, now_ms: float) -> None:
        """The request is over: sent in full, or given up on by the visitor."""
        job = self._jobs.pop(token, None)
        if job is not None:
            self._over(job, size)
            if job.place == _SITE:
                self._release(now_ms)
        self.tick(now_ms)

    def tick(self, now_ms: float) -> None:
        """Takes back the places of requests that have held them for too long."""
        while self._due and self._due[0][0] <= now_ms:
            token = heapq.heappop(self._due)[2]
            job = self._jobs.get(token)
            if job is None:
                continue
            if job.place == _SITE and job.until <= now_ms:
                job.place = _FREE
                if self._forget_ms is not None:
                    self._push(job.start + self._forget_ms, token)
                self._release(now_ms)
            elif job.place == _FREE and job.answer is None and self._forget_ms is not None and job.start + self._forget_ms <= now_ms:
                del self._jobs[token]
                self._over(job, 0)

    def next_tick(self) -> Optional[float]:
        """When to call ``tick`` even if nothing else happens."""
        return self._due[0][0] if self._line.waiting and self._due else None

    def called(self) -> List[int]:
        """Those in line whose turn has come since the last time this was asked, in order."""
        called, self._called = self._called, []
        return called

    def stats(self, now_ms: float) -> Dict[str, Any]:
        origin, strangers = self.gate.levels(now_ms / 1000.0)
        return {
            "mode": "protect" if self.protect else "observe",
            "capacity": self.limits.capacity,
            "inFlight": self._in_flight,
            "inLine": sum(j.place == _LINE for j in self._jobs.values()),
            "backlogS": self._backlog_ms / 1000.0 / self.limits.capacity,
            "budgetLeft": origin,
            "strangersBudgetLeft": strangers,
            "lanes": {lane: dict(c) for lane, c in self._counts.items()},
            "pages": [
                {"label": s.label, "costMs": s.each_ms, "measured": s.measured, "requests": s.hits, "totalMs": s.total_ms}
                for s in self.costs.top(8)
            ],
        }

    def _unqueue(self, job: _Job) -> None:
        if job.queued:
            job.queued = False
            self._backlog_ms = max(self._backlog_ms - job.expected_ms, 0.0)

    def _over(self, job: _Job, size: int) -> None:
        self._unqueue(job)
        self._in_flight -= 1
        if job.answer is None:
            return
        status, work_ms, company = job.answer
        used = service_time(work_ms, size, company, self.limits.capacity)
        # Error pages and redirects say nothing about what the real page costs.
        if status < 300:
            self.costs.learn(job.path, job.query, used, job.lane in ("stranger", "collector"))
        if job.verdict == ADMIT:
            self.gate.settle(job.lane, job.expected_ms, used.ms)

    def _begin(self, token: int, job: _Job, company: int, now_ms: float) -> None:
        job.start, job.company, job.place, job.until = now_ms, company, _SITE, now_ms + hold_ms(job.expected_ms)
        self._push(job.until, token)

    def _push(self, at: float, token: int) -> None:
        self._added += 1
        heapq.heappush(self._due, (at, self._added, token))

    def _release(self, now_ms: float) -> None:
        """Gives one place back and calls whoever is next."""
        self._line.leave()
        while True:
            token = self._line.call()
            if token is None:
                return
            job = self._jobs.get(token)
            if job is not None and job.place == _LINE:
                self._begin(token, job, self._line.working, now_ms)
                self._called.append(token)
            else:
                # They left in the meantime.
                self._line.leave()

    def _fresh_id(self) -> int:
        mask = (1 << 64) - 1
        self._seed = z = (self._seed + 0x9E3779B97F4A7C15) & mask
        z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & mask
        z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & mask
        return z ^ (z >> 31)


def _wait(seconds: int, wants_page: bool, cookie: Optional[str]) -> Reply:
    r = _reply(503, True, page.waiting(seconds)) if wants_page else _reply(429, False, page.BUSY)
    r.headers.append(("retry-after", str(seconds)))
    if cookie is not None:
        r.headers.append(("set-cookie", cookie))
    return r


def _reply(status: int, html: bool, body: str) -> Reply:
    kind = "text/html; charset=utf-8" if html else "text/plain; charset=utf-8"
    return Reply(status, [("content-type", kind), ("cache-control", "no-store"), ("x-content-type-options", "nosniff")], body)

"""The budget: who may use the app's time now, and who has to wait. Follows
``wicketgate-core/src/gate.rs`` and ``line.rs``."""

from __future__ import annotations

import heapq
import itertools
import math
from typing import Any, Dict, Generic, List, NamedTuple, Optional, Tuple, TypeVar

LANES = ("open", "regular", "newcomer", "search", "assistant", "stranger", "collector", "impostor")

# How many seconds of unanswered work a lane may join, which share of the bucket it must leave
# for others, and how many times the cost of its page a request may be overtaken by.
_PATIENCE = dict(zip(LANES, (math.inf, 6.0, 2.5, 1.5, 1.5, 1.0, 0.5, 0.5)))
_RESERVE = dict(zip(LANES, (0.0, 0.0, 0.10, 0.20, 0.20, 0.30, 0.45, 1.0)))
_URGENCY = dict(zip(LANES, (1.0, 1.0, 2.0, 3.0, 3.0, 4.0, 8.0, 8.0)))

ADMIT, WAIT, REFUSE = "admit", "wait", "refuse"

BURST_S = 8.0
WAIT_S = 4.0
PATIENCE_S = 12.0
TICKET_WORTH_S = 6.0
AWAY_S = 30.0
LIGHT_MS = 8.0
MAX_VISITORS = 50_000


class Limits(NamedTuple):
    capacity: float = 2.0
    target: float = 0.7
    strangers: float = 0.4
    collectors: float = 0.1


class _Bucket:
    __slots__ = ("level", "burst", "per_s", "at")

    def __init__(self, per_s: float, now: float) -> None:
        self.burst = per_s * BURST_S
        self.level = self.burst
        self.per_s = per_s
        self.at = now

    def refill(self, now: float) -> None:
        if now > self.at:
            self.level = min(self.level + (now - self.at) * self.per_s, self.burst)
            self.at = now

    def take(self, ms: float) -> None:
        self.level = max(self.level - ms, -self.burst)

    def settle(self, extra: float) -> None:
        self.level = min(max(self.level - extra, -self.burst), self.burst)

    def has(self, ms: float, reserve: float) -> bool:
        # A page dearer than the bucket is possible once the bucket is nearly full.
        return self.level - reserve * self.burst >= min(ms, self.burst * 0.35)

    def seconds_until(self, ms: float, reserve: float) -> float:
        return max((reserve * self.burst + min(ms, self.burst * 0.35) - self.level) / self.per_s, 0.0)


class _Visitor:
    __slots__ = ("bucket", "held", "served")

    def __init__(self, bucket: _Bucket) -> None:
        self.bucket = bucket
        # Being held since when, and last told so when.
        self.held: Optional[Tuple[float, float]] = None
        self.served = False


class Gate:
    def __init__(self, limits: Limits, now: float) -> None:
        per_s = limits.capacity * 1000.0 * limits.target
        self.limits = limits
        self._origin = _Bucket(per_s, now)
        self._strangers = _Bucket(per_s * limits.strangers, now)
        self._collectors = _Bucket(per_s * limits.collectors, now)
        self._visitors: Dict[int, _Visitor] = {}

    def decide(
        self, now: float, lane: str, cost_ms: float, visitor: Optional[int], waited_s: float, backlog_ms: float
    ) -> Tuple[str, int]:
        """Lets one request in and charges it, or says how many seconds to wait."""
        origin = self._origin
        origin.refill(now)
        self._strangers.refill(now)
        self._collectors.refill(now)
        cost = max(cost_ms, 0.1)
        # Cost comes before trust. The dearer a page, the fuller the bucket has to be, so the
        # level settles where heavy pages stop and light ones, even from strangers, still fit.
        heavy = 0.35 * math.sqrt(min(cost / 1500.0, 1.0))
        reserve = _RESERVE[lane] * min(cost / 300.0, 1.0) + heavy

        since = now
        me: Optional[_Visitor] = None
        if lane == "impostor":
            return REFUSE, 0
        if lane == "open":
            ok, wait = True, 0.0
        elif lane in ("regular", "newcomer"):
            me = self._visitor(visitor, now)
            if me.held is not None and now - me.held[1] < AWAY_S:
                since = me.held[0]
            else:
                since = now - (0.0 if me.served else min(waited_s, TICKET_WORTH_S))
            patience = min(max(1.0 - (now - since) / PATIENCE_S, 0.0), 1.0)
            reserve = reserve * patience if lane == "newcomer" else 0.0
            ok = origin.has(cost, reserve) and me.bucket.has(cost, 0.0)
            wait = max(origin.seconds_until(cost, reserve), me.bucket.seconds_until(cost, 0.0))
        elif lane in ("search", "assistant"):
            ok, wait = origin.has(cost, reserve), origin.seconds_until(cost, reserve)
        else:
            own = self._strangers if lane == "stranger" else self._collectors
            ok, wait = origin.has(cost, reserve) and own.has(cost, heavy), WAIT_S

        # A stylesheet is not worth a queue. Light pages overtake the line, so its length
        # matters less to them.
        queue = 0.0
        if cost > LIGHT_MS:
            queue = backlog_ms / 1000.0 / self.limits.capacity - _PATIENCE[lane] * min(max(300.0 / cost, 1.0), 6.0)
        if not ok or queue > 0.0:
            if me is not None:
                me.held = (since, now)
            return WAIT, math.ceil(min(max(wait, queue, 1.0), 60.0))
        origin.take(cost)
        if lane == "stranger":
            self._strangers.take(cost)
        elif lane == "collector":
            self._collectors.take(cost)
        elif me is not None:
            me.bucket.take(cost)
            # The stylesheet of the page before is not what they were waiting for.
            if cost > LIGHT_MS:
                me.held, me.served = None, True
        return ADMIT, 0

    def _visitor(self, visitor: Optional[int], now: float) -> _Visitor:
        """One visitor can use a quarter of the app, in bursts."""
        v = None if visitor is None else self._visitors.get(visitor)
        if v is None:
            v = _Visitor(_Bucket(self.limits.capacity * 250.0, now))
            if visitor is not None:
                if len(self._visitors) >= MAX_VISITORS:
                    # A bucket untouched long enough to be full again carries no information.
                    self._visitors = {k: o for k, o in self._visitors.items() if now - o.bucket.at < BURST_S}
                    if len(self._visitors) >= MAX_VISITORS:
                        self._visitors.clear()
                self._visitors[visitor] = v
        v.bucket.refill(now)
        return v

    def settle(self, lane: str, expected_ms: float, actual_ms: float) -> None:
        """Corrects the budget once the real cost is known."""
        extra = actual_ms - max(expected_ms, 0.1)
        self._origin.settle(extra)
        if lane == "stranger":
            self._strangers.settle(extra)
        elif lane == "collector":
            self._collectors.settle(extra)

    def levels(self, now: float) -> Tuple[float, float]:
        """How full the budget and the strangers' share of it are, 0 to 1."""
        self._origin.refill(now)
        self._strangers.refill(now)
        return max(self._origin.level / self._origin.burst, 0.0), max(self._strangers.level / self._strangers.burst, 0.0)

    def under_pressure(self, now: float) -> bool:
        return min(self.levels(now)) < 0.8


T = TypeVar("T")


class Line(Generic[T]):
    """The app gets no more requests at once than it can work on. The rest line up here."""

    def __init__(self, capacity: float) -> None:
        self._size = max(math.ceil(capacity), 1)
        self.working = 0
        self.waiting: List[Tuple[float, int, Any]] = []
        self._count = itertools.count()

    def enter(self, cost_ms: float) -> Optional[int]:
        """Goes at once if there is room, or if the page is too light to line up for."""
        return self.force() if cost_ms <= LIGHT_MS or self.working < self._size else None

    def force(self) -> int:
        self.working += 1
        return self.working

    def wait(self, now_ms: float, lane: str, cost_ms: float, who: T) -> None:
        heapq.heappush(self.waiting, (now_ms + cost_ms * _URGENCY[lane], next(self._count), who))

    def leave(self) -> None:
        self.working = max(self.working - 1, 0)

    def call(self) -> Optional[T]:
        """The next in line, if there is room."""
        if self.working >= self._size or not self.waiting:
            return None
        self.working += 1
        return heapq.heappop(self.waiting)[2]


def hold_ms(cost_ms: float) -> float:
    """How long one request may hold its place."""
    return min(max(cost_ms * 3.0, 1000.0), 8000.0)

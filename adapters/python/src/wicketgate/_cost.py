"""Learns what each kind of page costs the app. Follows ``wicketgate-core/src/cost.rs``.

Paths are folded into shapes (``/*/*/commit/#``), and each shape keeps an estimate of the time
one request takes. Nothing has to be configured.
"""

from __future__ import annotations

import re
from typing import Dict, List, NamedTuple, Optional, Tuple

UNKNOWN_MS = 50.0
MS_PER_MB = 8.0
MAX_LITERALS = 12
MAX_DEPTH = 7
MAX_NODES = 20_000
SEARCH_STEPS = 96

_HEX = re.compile(r"[0-9a-fA-F-]+")
_WORDS = re.compile(r"[0-9a-zA-Z_=-]+")
_DATE = re.compile(r"[0-9.v_-]+")
_DIGIT = re.compile(r"[0-9]")


class Sample(NamedTuple):
    """What one finished request cost, and whether the app was free of a crowd then."""

    ms: float
    measured: bool


def service_time(elapsed_ms: float, size: int, company: float, capacity: float) -> Sample:
    """The time one request really used. In a crowd most of it is waiting, so that is a guess."""
    crowding = max(company / capacity, 1.0)
    return Sample(elapsed_ms / crowding + size / 1_048_576.0 * MS_PER_MB, crowding <= 1.0)


def _long(s: str) -> int:
    return len(s) if s.isascii() else len(s.encode("utf-8", "surrogatepass"))


def is_identifier(seg: str) -> bool:
    """Segments that identify one thing rather than a kind of thing."""
    if not seg or not seg.isascii():
        return False
    size, digits = len(seg), len(_DIGIT.findall(seg))
    return bool(
        digits == size
        or (size >= 7 and digits > 0 and _HEX.fullmatch(seg))
        or (size >= 20 and digits >= 3 and _WORDS.fullmatch(seg))
        # Dates and versions: 2026-12-23, v1.2.3.
        or (digits >= 2 and digits * 2 >= size and _DATE.fullmatch(seg))
    )


def tokens(path: str, query: Optional[str]) -> List[str]:
    """``/linux/commit/?id=a1b2`` becomes ``linux``, ``commit``, ``?id``."""
    out: List[str] = []
    for seg in path.split("/"):
        if not seg:
            continue
        if len(out) == MAX_DEPTH:
            out.append("…")
            break
        stem, _, ext = seg.partition(".")
        if is_identifier(seg):
            out.append("#")
        elif ext and _long(ext) <= 8 and is_identifier(stem):
            # 3f2a9c1.tar.gz and 3f2a9c1.zip are different work.
            out.append("#." + ext)
        elif _long(seg) > 48:
            out.append("*")
        else:
            out.append(seg)
    if query:
        # Parameter names say what kind of page it is; their values say which one.
        keys = {kv.partition("=")[0] for kv in query.split("&")}
        names = sorted(k for k in keys if k and _long(k) <= 24)[:4]
        if names:
            out.append("?" + "&".join(names))
    return out


class _Node:
    __slots__ = ("children", "star", "through", "hits", "estimate", "measured", "total_ms", "anonymous_ms")

    def __init__(self) -> None:
        self.children: Dict[str, _Node] = {}
        # Stands for every child not worth naming, once there are too many to name.
        self.star: Optional[_Node] = None
        self.through = 0
        self.hits = 0
        self.estimate = 0.0
        self.measured = False
        self.total_ms = 0.0
        self.anonymous_ms = 0.0


class Shape(NamedTuple):
    """One row of "what is expensive on this site"."""

    label: str
    hits: int
    each_ms: float
    measured: bool
    total_ms: float
    anonymous_ms: float


class CostModel:
    def __init__(self) -> None:
        self._root = _Node()
        self._size = 1

    def estimate(self, path: str, query: Optional[str]) -> float:
        """Expected milliseconds for a request, from the most similar pages seen so far."""
        steps = [SEARCH_STEPS]
        cost, _ = self._search(self._root, tokens(path, query), 0, steps)
        return UNKNOWN_MS if cost is None else cost

    def _search(self, node: _Node, t: List[str], depth: int, steps: List[int]) -> Tuple[Optional[float], int]:
        """The best estimate below ``node`` and how many segments it matched."""
        if depth == len(t):
            return (node.estimate, depth + 1) if node.hits > 0 else (None, 0)
        if steps[0] == 0:
            return None, 0
        steps[0] -= 1
        full = len(t) + 1
        best: Tuple[Optional[float], int] = (None, 0)
        for near in (node.children.get(t[depth]), node.star):
            if near is not None:
                found = self._search(near, t, depth + 1, steps)
                if found[1] > best[1]:
                    best = found
                if best[1] == full:
                    return best
        # Never seen here, but /other/repo/blame/x says a lot about /this/repo/blame/y.
        for _, sibling in sorted(node.children.items(), key=lambda c: (-c[1].through, c[0]))[:6]:
            found = self._search(sibling, t, depth + 1, steps)
            if found[1] > best[1]:
                best = found
            if best[1] == full:
                break
        return best

    def learn(self, path: str, query: Optional[str], sample: Sample, anonymous: bool) -> None:
        """Records what a finished request cost."""
        ms = sample.ms
        n = self._root
        n.through += 1
        for tok in tokens(path, query):
            n = self._step(n, tok)
            n.through += 1
        # Quick to believe a page is cheap, slow to believe it is expensive: a slow moment
        # must not make an ordinary page look heavy.
        if n.hits == 0 or (sample.measured and not n.measured):
            n.estimate = ms
            n.measured = sample.measured
        elif sample.measured or not n.measured or ms < n.estimate:
            n.estimate += (0.3 if ms < n.estimate else 0.08) * (ms - n.estimate)
        n.hits += 1
        n.total_ms += ms
        if anonymous:
            n.anonymous_ms += ms

    def _step(self, node: _Node, tok: str) -> _Node:
        child = node.children.get(tok)
        if child is not None:
            return child
        if node.star is not None:
            return node.star
        if self._size < MAX_NODES and len(node.children) < MAX_LITERALS:
            child = node.children[tok] = self._add()
            return child
        return self._fold(node)

    def _fold(self, node: _Node) -> _Node:
        """Too many children to name: keep the busy ones, merge the rest into ``*``."""
        keep_from = max(node.through // 10, 3)
        children, node.children = node.children, {}
        star = self._add()
        for tok, c in sorted(children.items(), key=lambda c: c[0]):
            # Identifiers and parameters are already folded, so they stay apart.
            if c.through > keep_from or tok[0] in "?#":
                node.children[tok] = c
            else:
                self._merge(star, c)
        node.star = star
        return star

    def _merge(self, n: _Node, old: _Node) -> None:
        self._size -= 1
        if old.hits > 0:
            # A measurement is worth more than any number of guesses.
            if n.measured == old.measured:
                n.estimate = (n.estimate * n.hits + old.estimate * old.hits) / (n.hits + old.hits)
            elif old.measured:
                n.estimate = old.estimate
            n.measured = n.measured or old.measured
        n.hits += old.hits
        n.through += old.through
        n.total_ms += old.total_ms
        n.anonymous_ms += old.anonymous_ms
        for tok, c in sorted(old.children.items(), key=lambda c: c[0]):
            self._merge(self._step(n, tok), c)
        if old.star is not None:
            self._merge(n.star if n.star is not None else self._fold(n), old.star)

    def _add(self) -> _Node:
        self._size += 1
        return _Node()

    def top(self, n: int) -> List[Shape]:
        """The shapes that used the most time, most expensive first."""
        rows: List[Shape] = []
        self._collect(self._root, "", rows)
        return sorted(_generalise(rows), key=lambda r: -r.total_ms)[:n]

    def _collect(self, node: _Node, label: str, out: List[Shape]) -> None:
        if node.hits > 0:
            out.append(Shape(label or "/", node.hits, node.estimate, node.measured, node.total_ms, node.anonymous_ms))
        for tok, c in sorted(node.children.items(), key=lambda c: c[0]):
            self._collect(c, label + ("" if tok[0] == "?" else "/") + tok, out)
        if node.star is not None:
            self._collect(node.star, label + "/*", out)


def _generalise(shapes: List[Shape]) -> List[Shape]:
    """``/ada/x/commit/#``, ``/bob/x/commit/#`` and ``/eve/x/commit/#`` are one kind of page."""
    rows = [(tuple(s.label.split("/")), s) for s in shapes]
    for at in range(1, MAX_DEPTH + 1):
        groups: Dict[Tuple[str, ...], List[int]] = {}
        for i, (parts, _) in enumerate(rows):
            # The last part names the page itself, unless its parent is already "any".
            replaceable = len(parts) > at + 1 or (len(parts) == at + 1 and at > 1 and "*" in (parts[at - 1], parts[at]))
            if replaceable and not parts[at].startswith("#"):
                groups.setdefault(parts[:at] + ("*",) + parts[at + 1 :], []).append(i)
        kinds = {parts for parts, _ in rows}
        merged = []
        gone = set()
        for key in sorted(groups):
            members = groups[key]
            # Three of a kind make a kind; after that every further one belongs to it.
            if len(members) < 3 and (len(members) < 2 or key not in kinds):
                continue
            each, measured, weight, hits, total, anonymous = 0.0, False, 0.0, 0, 0.0, 0.0
            for i in members:
                gone.add(i)
                row = rows[i][1]
                # Guesses count only where there is nothing better.
                if row.measured and not measured:
                    each, measured, weight = 0.0, True, 0.0
                if row.measured == measured:
                    each += row.each_ms * row.hits
                    weight += row.hits
                hits += row.hits
                total += row.total_ms
                anonymous += row.anonymous_ms
            merged.append((key, Shape("/".join(key), hits, each / max(weight, 1.0), measured, total, anonymous)))
        rows = [r for i, r in enumerate(rows) if i not in gone] + merged
    return [s for _, s in rows]

"""Wicketgate inside a Python app: learns what each kind of page costs, and lets people read on
while crawlers wait.

``wicketgate.wsgi`` is for Flask, Django and other WSGI apps, ``wicketgate.asgi`` for FastAPI,
Starlette and other ASGI apps. Both take the same options, see :class:`Gatekeeper`.
"""

from __future__ import annotations

import os
import time
import warnings
from typing import Any, Callable, Dict, Optional, Sequence, Union

from ._door import Door
from ._gate import LANES, Limits
from ._pass import Signer

__version__ = "0.1.0"
__all__ = ["LANES", "__version__"]


class Gatekeeper:
    """What the two kinds of middleware share: the options and the numbers.

    :param secret: Signs the cookies. Keep it the same across restarts and processes.
    :param capacity: How many requests the app can work on at once.
    :param mode: ``"observe"`` makes nobody wait and counts who would have; ``"protect"`` acts on it.
    :param target: Share of the app's time that may be used, 0 to 1.
    :param strangers: Most of that time strangers may use together, 0 to 1.
    :param collectors: ``"limit"`` gives requests in the ``collector`` lane a small share,
        ``"block"`` refuses them.
    :param collectors_share: Size of that share, 0 to 1.
    :param open: More paths that never wait. ``*`` is part of one segment, ``**`` any number.
    :param trust_proxy: Believe ``X-Forwarded-For`` and ``X-Forwarded-Proto``. Only behind a
        proxy that sets them.
    :param lane: Called with the WSGI environ or ASGI scope. Return a lane, such as
        ``"regular"`` for signed-in users, or ``None`` to let the cookie decide.
    """

    def __init__(
        self,
        app: Callable[..., Any],
        *,
        secret: Union[str, bytes, None] = None,
        capacity: float = 2.0,
        mode: str = "observe",
        target: float = 0.7,
        strangers: float = 0.4,
        collectors: str = "limit",
        collectors_share: float = 0.1,
        open: Sequence[str] = (),
        trust_proxy: bool = False,
        lane: Optional[Callable[[Any], Optional[str]]] = None,
    ) -> None:
        for name, value, least, most in (
            ("capacity", capacity, 0.1, 100_000),
            ("target", target, 0.05, 1),
            ("strangers", strangers, 0.01, 1),
            ("collectors_share", collectors_share, 0.01, 1),
        ):
            if not least <= value <= most:
                raise ValueError("{} must be from {} to {}, not {!r}".format(name, least, most, value))
        if collectors not in ("limit", "block"):
            raise ValueError('collectors must be "limit" or "block", not {!r}'.format(collectors))
        if isinstance(open, str):
            raise ValueError("open must be a list of paths, not one string")
        if not secret:
            warnings.warn("wicketgate has no secret, so visitors who have waited will have to wait again after a restart", stacklevel=2)
        key = secret.encode() if isinstance(secret, str) else secret
        self.app = app
        self._lane = lane
        self._trust_proxy = trust_proxy
        self._door = Door(
            Limits(capacity, target, strangers, collectors_share),
            Signer.from_secret(key or os.urandom(32)),
            int.from_bytes(os.urandom(8), "big"),
            self._now(),
            block_collectors=collectors == "block",
            open=open,
        )
        self.set_mode(mode)

    def set_mode(self, mode: str) -> None:
        """Switch between ``"observe"`` and ``"protect"``."""
        if mode not in ("observe", "protect"):
            raise ValueError('mode must be "observe" or "protect", not {!r}'.format(mode))
        self._door.protect = mode == "protect"

    def stats(self) -> Dict[str, Any]:
        """What the gate has seen so far. Plain numbers and text, ready for ``json.dumps``."""
        return self._door.stats(self._now())

    @staticmethod
    def _now() -> float:
        return time.monotonic() * 1000.0

    def _known(self, of: Any) -> Optional[str]:
        lane = self._lane(of) if self._lane else None
        if lane is not None and lane not in LANES:
            raise ValueError("there is no lane called {!r}".format(lane))
        return lane

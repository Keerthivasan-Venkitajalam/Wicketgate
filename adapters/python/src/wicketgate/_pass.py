"""Signed cookies: a *ticket* says how long someone has waited, a *pass* says they have been here
before. Nothing is stored. Follows ``wicketgate-core/src/pass.rs``."""

from __future__ import annotations

import base64
import hashlib
import hmac
import ipaddress
import re
from typing import List, NamedTuple, Optional, Tuple

COOKIE = "wicket"
TICKET, PASS = 1, 2
TICKET_S = 15 * 60
PASS_S = 7 * 86_400

_VALUE = re.compile(r"[A-Za-z0-9_-]{44}")


class Token(NamedTuple):
    kind: int
    visitor: int
    issued: int


def _neighbourhood(ip: Optional[str]) -> bytes:
    """A cookie is good in its /24 or /48, so that one cannot be handed to a swarm."""
    try:
        address = ipaddress.ip_address(ip or "0.0.0.0")
    except ValueError:
        address = ipaddress.ip_address("0.0.0.0")
    if isinstance(address, ipaddress.IPv6Address):
        if address.ipv4_mapped is None:
            return b"\x06" + address.packed[:6]
        address = address.ipv4_mapped
    return b"\x00" + address.packed[:3] + b"\x00\x00\x00"


class Signer:
    def __init__(self, key: bytes) -> None:
        self._key = key

    @classmethod
    def from_secret(cls, secret: bytes) -> "Signer":
        return cls(hashlib.sha256(secret).digest())

    def _mac(self, body: bytes, ip: Optional[str], user_agent: str) -> bytes:
        agent = hashlib.sha256(user_agent.encode("utf-8", "surrogatepass")).digest()
        return hmac.new(self._key, body + _neighbourhood(ip) + agent, hashlib.sha256).digest()[:16]

    def seal(self, t: Token, ip: Optional[str], user_agent: str) -> str:
        body = bytes([t.kind]) + t.visitor.to_bytes(8, "big") + t.issued.to_bytes(8, "big")
        return base64.urlsafe_b64encode(body + self._mac(body, ip, user_agent)).decode("ascii")

    def open(self, value: str, ip: Optional[str], user_agent: str, unix_s: int) -> Optional[Token]:
        """The token, if it is genuine, belongs to this visitor and has not expired."""
        if not _VALUE.fullmatch(value):
            return None
        raw = base64.urlsafe_b64decode(value)
        body, mac = raw[:17], raw[17:]
        if not hmac.compare_digest(mac, self._mac(body, ip, user_agent)) or body[0] not in (TICKET, PASS):
            return None
        t = Token(body[0], int.from_bytes(body[1:9], "big"), int.from_bytes(body[9:], "big"))
        life = PASS_S if t.kind == PASS else TICKET_S
        return t if t.issued <= unix_s + 5 and unix_s < t.issued + life else None


def split_cookies(header: str) -> Tuple[Optional[str], str]:
    """Finds our cookie, and returns the header without it."""
    ours, rest = None, []  # type: Optional[str], List[str]
    for part in header.split(";"):
        part = part.strip()
        name, equals, value = part.partition("=")
        if equals and name == COOKIE:
            ours = value
        elif part:
            rest.append(part)
    return ours, "; ".join(rest)


def set_cookie(value: str, max_age: int, secure: bool) -> str:
    return "{}={}; Path=/; Max-Age={}; HttpOnly; SameSite=Lax{}".format(COOKIE, value, max_age, "; Secure" if secure else "")

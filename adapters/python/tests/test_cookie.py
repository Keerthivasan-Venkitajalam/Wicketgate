"""The signed returning-visitor cookie: freshness, expiry, forgery, and the
foreign-secret case. Time is injected (``now=``) so there are no wall-clock
waits."""

from __future__ import annotations

import pytest

from wicketgate import WicketGate


def _set_cookie(rejection) -> str:
    for name, value in rejection.headers:
        if name.lower() == "set-cookie":
            return value
    raise AssertionError("no Set-Cookie header on the gated response")


def _cookie_pair(rejection) -> str:
    return _set_cookie(rejection).split(";", 1)[0]


def _mint_cookie(gate, now) -> str:
    """Drive the gate over budget once to obtain a real signed cookie."""
    held = gate.enter("GET", "/a", now=now)  # takes the only slot
    assert held.admitted
    gated = gate.enter("GET", "/a", now=now)  # over budget -> 503 + cookie
    assert not gated.admitted
    pair = _cookie_pair(gated)
    return pair, held


def test_fresh_cookie_honored_expired_cookie_rejected():
    gate = WicketGate(
        mode="protect", capacity=1, secret="s", cost=lambda m, p: "expensive", cookie_ttl_s=20
    )
    now = 1000.0
    cookie, held = _mint_cookie(gate, now)

    # Immediately, the cookie makes the visitor a returning one -> passes.
    soon = gate.enter("GET", "/a", cookie_header=cookie, now=now + 5)
    assert soon.admitted
    assert soon.reason == "returning"
    soon.finish()

    # After the TTL has elapsed, the same cookie is no longer accepted.
    later = gate.enter("GET", "/a", cookie_header=cookie, now=now + 25)
    assert not later.admitted, "expired cookie is treated as a stranger"
    assert later.status_code == 503

    held.finish()


def test_tampered_cookie_is_rejected():
    gate = WicketGate(mode="protect", capacity=1, secret="s", cost=lambda m, p: "expensive")
    now = 2000.0
    cookie, held = _mint_cookie(gate, now)

    # Flip the last character of the signature.
    last = cookie[-1]
    forged = cookie[:-1] + ("B" if last == "A" else "A")

    impostor = gate.enter("GET", "/a", cookie_header=forged, now=now)
    assert not impostor.admitted, "a tampered signature must not be favored"
    assert impostor.status_code == 503

    held.finish()


def test_cookie_from_a_different_secret_is_rejected():
    issuer = WicketGate(mode="protect", capacity=1, secret="secret-one", cost=lambda m, p: "expensive")
    other = WicketGate(mode="protect", capacity=1, secret="secret-two", cost=lambda m, p: "expensive")
    now = 3000.0

    cookie, issuer_held = _mint_cookie(issuer, now)

    # Present it to a gate with a different secret, while that gate is over budget.
    other_held = other.enter("GET", "/a", now=now)
    assert other_held.admitted
    foreign = other.enter("GET", "/a", cookie_header=cookie, now=now)
    assert not foreign.admitted, "a cookie from another secret must not be trusted"
    assert foreign.status_code == 503

    issuer_held.finish()
    other_held.finish()


def test_cookie_shape_is_versioned_and_carries_no_personal_data():
    gate = WicketGate(mode="protect", capacity=1, secret="s", cost=lambda m, p: "expensive")
    now = 4000.0
    cookie, held = _mint_cookie(gate, now)
    value = cookie.split("=", 1)[1]
    parts = value.split(".")
    assert len(parts) == 4, "v1.<issued>.<nonce>.<hmac>"
    assert parts[0] == "v1"
    assert parts[1] == str(int(now)), "issued timestamp, in seconds"
    held.finish()


def test_missing_secret_warns_once_but_still_signs_and_verifies():
    with pytest.warns(UserWarning, match="secret"):
        gate = WicketGate(mode="protect", capacity=1, cost=lambda m, p: "expensive")
    now = 5000.0
    cookie, held = _mint_cookie(gate, now)
    returning = gate.enter("GET", "/a", cookie_header=cookie, now=now)
    assert returning.admitted, "the ephemeral secret still signs/verifies within the process"
    returning.finish()
    held.finish()

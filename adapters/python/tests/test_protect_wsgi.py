"""Protect mode (WSGI): a stranger waits, an open path and a returning visitor
pass, a forged cookie is rejected."""

from __future__ import annotations

from wicketgate.wsgi import WicketGateWSGI

from _harness import (
    body_of,
    drive_wsgi,
    finish_wsgi,
    make_environ,
    ok_app,
)


def _tamper(cookie_pair: str) -> str:
    last = cookie_pair[-1]
    replacement = "B" if last == "A" else "A"
    return cookie_pair[:-1] + replacement


def test_protect_stranger_waits_open_and_returning_pass_forgery_rejected():
    mw = WicketGateWSGI(
        ok_app,
        mode="protect",
        capacity=1,
        secret="test-secret",
        patience_s=4.0,
        open_paths=["/robots.txt"],
        cost=lambda method, path: "expensive",
    )

    # 1) Occupy the single slot with a held request (iterator not closed).
    cap_slow, slow = drive_wsgi(mw, make_environ("/dashboard"))
    assert cap_slow.status_code == 200, "the first request takes the only slot"
    assert mw.stats()["inflight"] == 1

    # 2) A brand-new stranger to an expensive route gets the waiting page.
    cap_str, stranger = drive_wsgi(mw, make_environ("/dashboard"))
    assert cap_str.status_code == 503, "the stranger is sent the waiting page"
    assert cap_str.header("Retry-After") == "4", "Retry-After in seconds"
    page = body_of(stranger).decode("utf-8")
    assert 'http-equiv="refresh"' in page, "no-JS self-refreshing page"
    assert "One moment, please" in page
    set_cookie = cap_str.set_cookie()
    assert set_cookie and set_cookie.startswith("wicket=")
    assert "HttpOnly" in set_cookie
    assert "SameSite=Lax" in set_cookie

    # 3) An open path is never gated, even while over budget.
    cap_open, opened = drive_wsgi(mw, make_environ("/robots.txt"))
    assert cap_open.status_code == 200
    finish_wsgi(opened)

    # 4) A returning visitor replays the signed cookie and passes.
    cookie = cap_str.cookie_pair()
    assert cookie
    cap_ret, returning = drive_wsgi(mw, make_environ("/dashboard", cookie=cookie))
    assert cap_ret.status_code == 200, "valid cookie is favored over budget"
    finish_wsgi(returning)

    # 5) A forged / altered cookie is rejected and treated as a stranger.
    forged = _tamper(cookie)
    cap_imp, impostor = drive_wsgi(mw, make_environ("/dashboard", cookie=forged))
    assert cap_imp.status_code == 503, "a tampered signature does not get favored"
    body_of(impostor)

    # Release the held slot; accounting adds up.
    finish_wsgi(slow)
    assert mw.stats()["inflight"] == 0

    s = mw.stats()
    assert s["gated"] == 2, "the stranger and the impostor were gated"
    assert s["by_reason"]["open"] == 1
    assert s["by_reason"]["returning"] == 1
    assert s["by_reason"]["under_budget"] == 1, "only the first held request was under budget"


def test_protect_under_capacity_nobody_gated():
    mw = WicketGateWSGI(
        ok_app, mode="protect", capacity=4, secret="s", cost=lambda m, p: "expensive"
    )
    for i in range(4):
        cap, result = drive_wsgi(mw, make_environ("/p/{}".format(i)))
        assert cap.status_code == 200
        finish_wsgi(result)
    assert mw.stats()["gated"] == 0

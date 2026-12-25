"""Protect mode (ASGI): a stranger waits, an open path and a returning visitor
pass, a forged cookie is rejected. Driven with a controllable held request so
concurrency is deterministic -- no wall-clock waits."""

from __future__ import annotations

import asyncio

from wicketgate.asgi import WicketGateASGI

from _harness import ASGISend, empty_receive, make_scope


def _tamper(cookie_pair: str) -> str:
    last = cookie_pair[-1]
    replacement = "B" if last == "A" else "A"
    return cookie_pair[:-1] + replacement


def test_protect_asgi_stranger_open_returning_and_forgery():
    async def scenario():
        release = asyncio.Event()

        async def app(scope, receive, send):
            await send(
                {
                    "type": "http.response.start",
                    "status": 200,
                    "headers": [(b"content-type", b"text/plain")],
                }
            )
            if scope.get("_hold"):
                await release.wait()  # stay in flight until the test releases us
            await send({"type": "http.response.body", "body": b"ok", "more_body": False})

        mw = WicketGateASGI(
            app,
            mode="protect",
            capacity=1,
            secret="test-secret",
            patience_s=4.0,
            open_paths=["/robots.txt"],
            cost=lambda method, path: "expensive",
        )

        # 1) Start a held request; it occupies the only slot and suspends.
        held_send = ASGISend()
        held_task = asyncio.ensure_future(
            mw(make_scope("/dashboard", hold=True), empty_receive, held_send)
        )
        # Let the held task run up to `await release.wait()`.
        for _ in range(5):
            await asyncio.sleep(0)
        assert mw.stats()["inflight"] == 1, "the held request takes the only slot"

        # 2) A brand-new stranger to an expensive route gets the waiting page.
        str_send = ASGISend()
        await mw(make_scope("/dashboard"), empty_receive, str_send)
        assert str_send.status == 503
        assert str_send.header("retry-after") == "4"
        page = str_send.body.decode("utf-8")
        assert 'http-equiv="refresh"' in page
        assert "One moment, please" in page
        set_cookie = str_send.set_cookie()
        assert set_cookie and set_cookie.startswith("wicket=")
        assert "HttpOnly" in set_cookie
        assert "SameSite=Lax" in set_cookie

        # 3) An open path is never gated, even while over budget.
        open_send = ASGISend()
        await mw(make_scope("/robots.txt"), empty_receive, open_send)
        assert open_send.status == 200

        # 4) A returning visitor replays the signed cookie and passes.
        cookie = str_send.cookie_pair()
        assert cookie
        ret_send = ASGISend()
        await mw(make_scope("/dashboard", cookie=cookie), empty_receive, ret_send)
        assert ret_send.status == 200, "valid cookie is favored over budget"

        # 5) A forged / altered cookie is rejected and treated as a stranger.
        imp_send = ASGISend()
        await mw(make_scope("/dashboard", cookie=_tamper(cookie)), empty_receive, imp_send)
        assert imp_send.status == 503

        # Release the held slot; the task finishes and accounting adds up.
        release.set()
        await held_task
        assert mw.stats()["inflight"] == 0

        s = mw.stats()
        assert s["gated"] == 2, "the stranger and the impostor were gated"
        assert s["by_reason"]["open"] == 1
        assert s["by_reason"]["returning"] == 1
        assert s["by_reason"]["under_budget"] == 1

    asyncio.run(scenario())


def test_protect_asgi_non_http_scope_passes_through():
    async def scenario():
        seen = {"called": False}

        async def app(scope, receive, send):
            seen["called"] = True

        mw = WicketGateASGI(app, mode="protect", capacity=1, secret="s")
        await mw({"type": "lifespan"}, empty_receive, ASGISend())
        assert seen["called"] is True

    asyncio.run(scenario())

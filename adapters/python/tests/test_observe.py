"""Observe mode never blocks, even when flooded far past capacity."""

from __future__ import annotations

from wicketgate.wsgi import WicketGateWSGI

from _harness import drive_wsgi, finish_wsgi, make_environ, ok_app


def test_observe_mode_never_blocks_even_when_flooded():
    mw = WicketGateWSGI(
        ok_app,
        mode="observe",
        capacity=1,
        secret="test-secret",
        cost=lambda method, path: "expensive",
    )

    held = []
    n = 6
    for i in range(n):
        cap, result = drive_wsgi(mw, make_environ("/page/{}".format(i)))
        # Admitted (200), never a 503, even for requests 2..n past capacity.
        assert cap.status_code == 200, "request {} should be admitted".format(i)
        held.append(result)

    s = mw.stats()
    assert s["gated"] == 0, "nothing is ever gated in observe mode"
    assert s["would_gate"] == n - 1, "all requests past the first would have been gated"
    assert s["inflight"] == n, "every request is still in flight"
    assert s["admitted"] == n

    # Draining the held requests brings inflight back to zero.
    for result in held:
        finish_wsgi(result)
    assert mw.stats()["inflight"] == 0


def test_observe_records_would_gate_while_learning_cost():
    mw = WicketGateWSGI(
        ok_app, mode="observe", capacity=1, secret="s", cost=lambda m, p: "expensive"
    )

    # One in-flight request occupies the budget (held, not finished).
    _, slow = drive_wsgi(mw, make_environ("/a"))
    # A second, over budget, would be gated but is admitted and measured.
    _, second = drive_wsgi(mw, make_environ("/a"))
    finish_wsgi(second)

    s = mw.stats()
    assert s["would_gate"] == 1
    assert s["gated"] == 0
    assert "GET /a" in s["routes"]
    assert s["routes"]["GET /a"]["samples"] == 1

    finish_wsgi(slow)

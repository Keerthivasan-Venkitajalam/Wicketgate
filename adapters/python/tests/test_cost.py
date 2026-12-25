"""Automatic per-route cost: a fast route becomes cheap and keeps flowing under
load; route shapes fold numeric / hex ids so similar pages share one cost."""

from __future__ import annotations

from wicketgate import route_shape
from wicketgate.wsgi import WicketGateWSGI

from _harness import drive_wsgi, finish_wsgi, make_environ, ok_app


def test_fast_route_becomes_cheap_and_keeps_flowing_under_load():
    mw = WicketGateWSGI(ok_app, mode="protect", capacity=1, secret="s", expensive_ms=50)

    # Measure /cheap a few times while nothing else is in flight. Each request
    # finishes synchronously, so the measured latency is ~0 ms (well under 50).
    for _ in range(5):
        _, result = drive_wsgi(mw, make_environ("/cheap"))
        finish_wsgi(result)

    routes = mw.stats()["routes"]
    assert "GET /cheap" in routes, "the route was learned"
    assert routes["GET /cheap"]["cost"] == "cheap", "fast route classified cheap"
    assert routes["GET /cheap"]["samples"] == 5

    # Occupy the single slot with a different, held request.
    _, slow = drive_wsgi(mw, make_environ("/heavy"))
    assert mw.stats()["inflight"] == 1

    # A new stranger to the cheap route still passes -- cheap pages flow for all.
    cap_cheap, cheap = drive_wsgi(mw, make_environ("/cheap"))
    assert cap_cheap.status_code == 200
    finish_wsgi(cheap)

    # A new stranger to an unmeasured route (unknown => expensive) is gated.
    cap_unknown, unknown = drive_wsgi(mw, make_environ("/unknown"))
    assert cap_unknown.status_code == 503
    b"".join(unknown)

    finish_wsgi(slow)
    assert mw.stats()["by_reason"]["cheap"] == 1, "the cheap stranger was admitted as cheap"


def test_route_shapes_fold_numeric_and_hex_ids():
    mw = WicketGateWSGI(ok_app, mode="observe", capacity=8, secret="s")

    # Drive two different concrete ids (numeric + hex) through the same shape.
    _, a = drive_wsgi(mw, make_environ("/user/42/commit/9f3c1a2b4d5e"))
    finish_wsgi(a)
    _, b = drive_wsgi(mw, make_environ("/user/99/commit/77ab00ff1234"))
    finish_wsgi(b)

    routes = mw.stats()["routes"]
    assert "GET /user/#/commit/#" in routes, "numeric and hex ids fold to #"
    assert routes["GET /user/#/commit/#"]["samples"] == 2


def test_route_shape_helper_folds_uuids():
    shape = route_shape("get", "/orgs/acme/items/550e8400-e29b-41d4-a716-446655440000")
    assert shape == "GET /orgs/acme/items/#"

"""A real server with threads, and real requests to it."""

import http.client
import json
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from socketserver import ThreadingMixIn
from wsgiref.simple_server import WSGIRequestHandler, WSGIServer, make_server

import pytest
from wicketgate.wsgi import WicketGateWSGI


class Server(ThreadingMixIn, WSGIServer):
    daemon_threads = True
    request_queue_size = 128


class Quiet(WSGIRequestHandler):
    def log_message(self, *_):
        pass


@pytest.fixture
def serve():
    servers = []

    def start(app):
        server = make_server("127.0.0.1", 0, app, Server, Quiet)
        servers.append(server)
        threading.Thread(target=server.serve_forever, daemon=True).start()

        def get(path, method="GET", **headers):
            c = http.client.HTTPConnection("127.0.0.1", server.server_port, timeout=20)
            c.request(method, path, headers={"accept": "text/html", "user-agent": "Firefox", **{k.replace("_", "-"): v for k, v in headers.items()}})
            r = c.getresponse()
            body = r.read().decode()
            c.close()
            return r.status, body, r.headers

        return get

    yield start
    for s in servers:
        s.shutdown()
        s.server_close()


def until(so):
    for _ in range(400):
        if so():
            return
        time.sleep(0.005)
    raise AssertionError("never happened")


def app(environ, start_response):
    path = environ["PATH_INFO"]
    time.sleep(0.4 if path.startswith("/slow") else 0)
    start_response("200 OK", [("Content-Type", "application/json" if path == "/api" else "text/html"), ("Set-Cookie", "mine=1")])
    return [b"<p>", path.encode("latin-1")]


def gate(inner=app, **options):
    return WicketGateWSGI(inner, **{"secret": "test", "mode": "protect", "capacity": 1, **options})


def test_a_quiet_site_is_left_alone(serve):
    g = gate()
    get = serve(g)
    status, body, headers = get("/")
    assert (status, body, headers.get_all("set-cookie")) == (200, "<p>/", ["mine=1"])
    until(lambda: g.stats()["inFlight"] == 0)
    s = json.loads(json.dumps(g.stats()))
    assert s["lanes"]["stranger"]["admitted"] == 1
    assert s["pages"][0]["label"] == "/"


def test_the_line(serve):
    running, most, lock = 0, 0, threading.Lock()

    def slow(environ, start_response):
        nonlocal running, most
        with lock:
            running += 1
            most = max(most, running)
        time.sleep(0.05)
        with lock:
            running -= 1
        start_response("200 OK", [("Content-Type", "text/html")])
        return [b"done"]

    g = gate(slow, capacity=2, lane=lambda environ: "regular")
    get = serve(g)
    with ThreadPoolExecutor(6) as pool:
        assert [r[0] for r in pool.map(get, ["/a/%d" % i for i in range(6)])] == [200] * 6
    assert most == 2, "never more than two at a time in the app"
    until(lambda: g.stats()["inFlight"] == 0)


def test_a_request_that_never_ends_gives_up_its_place(serve):
    release = threading.Event()

    def poll(environ, start_response):
        if environ["PATH_INFO"] == "/poll":
            release.wait(10)
        start_response("200 OK", [("Content-Type", "text/html")])
        return [b"done"]

    get = serve(gate(poll, lane=lambda environ: "regular"))
    with ThreadPoolExecutor(2) as pool:
        held = pool.submit(get, "/poll")
        time.sleep(0.1)
        start = time.monotonic()
        assert get("/b")[0] == 200
        assert 0.8 < time.monotonic() - start < 2.0
        release.set()
        assert held.result()[0] == 200


def test_a_crowd_gets_the_waiting_page_and_the_ticket_opens_the_door(serve):
    g = gate()
    get = serve(g)
    get("/slow/1")
    with ThreadPoolExecutor(25) as pool:
        crowd = [pool.submit(get, "/slow/%d" % i) for i in range(25)]
        time.sleep(0.2)
        status, body, headers = get("/slow/99", accept="*/*")
        assert (status, body, headers["set-cookie"]) == (429, "This site is busy. Please try again in a moment.\n", None)
        assert get("/slow/99", method="HEAD")[:2] == (503, "")
        crowd = [c.result() for c in crowd]
    turned = [c for c in crowd if c[0] == 503]
    assert len(turned) > 10
    _, body, headers = turned[0]
    assert "One moment, please" in body and headers["retry-after"] == "4"
    ticket = headers["set-cookie"]
    assert ticket.endswith("; Path=/; Max-Age=900; HttpOnly; SameSite=Lax")
    time.sleep(4.1)
    cookie = "theme=dark; " + ticket.split(";")[0]
    status, _, headers = get("/", cookie=cookie)
    assert status == 200
    ours = headers.get_all("set-cookie")
    assert ours[0] == "mine=1" and ours[1].startswith("wicket=") and "Max-Age=604800" in ours[1]
    assert g.stats()["lanes"]["newcomer"]["admitted"] == 1
    get("/", cookie=cookie[:-1] + ("B" if cookie[-1] == "A" else "A"))
    assert g.stats()["lanes"]["newcomer"]["admitted"] == 1, "a changed ticket is worth nothing"
    assert all(c.startswith("mine") for c in get("/api", cookie=cookie)[2].get_all("set-cookie")), "data gets no cookie"


def test_only_observes_unless_told_otherwise(serve):
    g = WicketGateWSGI(app, secret="test", capacity=1)
    get = serve(g)
    get("/slow/0")
    with ThreadPoolExecutor(30) as pool:
        for status, _, headers in pool.map(get, ["/slow/%d" % i for i in range(30)]):
            assert (status, headers.get_all("set-cookie")) == (200, ["mine=1"])
    assert g.stats()["lanes"]["stranger"]["waited"] > 0


def test_an_app_that_fails_or_streams_gives_its_place_back(serve):
    def odd(environ, start_response):
        if environ["PATH_INFO"] == "/boom":
            raise RuntimeError("boom")

        def parts():
            time.sleep(0.05)
            yield b"a"
            yield b"b"

        start_response("200 OK", [("Content-Type", "text/plain")])
        return parts()

    g = gate(odd)
    with pytest.raises(RuntimeError):
        g({"REQUEST_METHOD": "GET", "PATH_INFO": "/boom"}, lambda *a: None)
    assert g.stats()["inFlight"] == 0
    assert serve(g)("/x")[1] == "ab"
    until(lambda: g.stats()["inFlight"] == 0)
    assert g.stats()["pages"][0]["costMs"] >= 45, "the work of a stream is what comes before its first part"


def test_says_what_is_wrong_with_an_option():
    for options, message in [
        ({"capacity": 0}, "capacity must be from 0.1"),
        ({"strangers": 40}, "strangers must be from 0.01 to 1"),
        ({"mode": "on"}, 'mode must be "observe" or "protect"'),
        ({"collectors": "no"}, "collectors must be"),
        ({"open": "/health"}, "open must be a list"),
    ]:
        with pytest.raises(ValueError, match=message):
            gate(**options)
    with pytest.warns(UserWarning, match="no secret"):
        WicketGateWSGI(app)

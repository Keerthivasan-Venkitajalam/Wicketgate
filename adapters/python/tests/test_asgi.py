"""Requests by way of the ASGI protocol itself, on a real event loop."""

import asyncio

from wicketgate.asgi import WicketGateASGI


class Request:
    """One request. `leave` is the visitor closing the tab."""

    def __init__(self, app, path, method="GET", body=(b"",), **headers):
        self.sent, self.status, self.body, self.headers = [], None, b"", []
        self._gone = asyncio.Event()
        self._parts = list(body)
        headers = {"accept": "text/html", "user-agent": "Firefox", **headers}
        path, _, query = path.partition("?")
        scope = {
            "type": "http",
            "method": method,
            "scheme": "http",
            "path": path,
            "raw_path": path.encode(),
            "query_string": query.encode(),
            "client": ("203.0.113.7", 5),
            "headers": [(k.encode(), v.encode()) for k, v in headers.items()],
        }
        self.task = asyncio.ensure_future(app(scope, self._receive, self._send))

    def leave(self):
        self._gone.set()

    async def _receive(self):
        if self._parts:
            part = self._parts.pop(0)
            return {"type": "http.request", "body": part, "more_body": bool(self._parts)}
        await self._gone.wait()
        return {"type": "http.disconnect"}

    async def _send(self, message):
        if message["type"] == "http.response.start":
            self.status, self.headers = message["status"], message["headers"]
        else:
            self.body += message.get("body", b"")

    def cookies(self):
        return [v.decode() for k, v in self.headers if k == b"set-cookie"]

    async def done(self):
        await self.task
        return self


class App:
    """Holds every request until it is told to answer, unless the page is quick."""

    def __init__(self):
        self.paths, self.bodies, self.turns = [], [], []

    async def __call__(self, scope, receive, send):
        path = scope["path"]
        body = b""
        while True:
            message = await receive()
            body += message.get("body", b"")
            if not message.get("more_body"):
                break
        self.paths.append(path)
        self.bodies.append(body)
        if path.startswith("/slow"):
            await asyncio.sleep(0.4)
        elif path.startswith("/held"):
            turn = asyncio.Event()
            self.turns.append(turn)
            await turn.wait()
        await send({"type": "http.response.start", "status": 200, "headers": [(b"content-type", b"text/html")]})
        await send({"type": "http.response.body", "body": path.encode()})


def gate(app, **options):
    return WicketGateASGI(app, **{"secret": "test", "mode": "protect", "capacity": 1, **options})


def known(app):
    """Signed in, so the budget lets them in and only the line can hold them."""
    return gate(app, lane=lambda scope: "regular")


async def until(so):
    for _ in range(400):
        if so():
            return
        await asyncio.sleep(0.005)
    raise AssertionError("never happened")


def test_a_quiet_site_is_left_alone():
    async def story():
        g = gate(App())
        r = await Request(g, "/").done()
        assert (r.status, r.body, r.cookies()) == (200, b"/", [])
        assert g.stats()["inFlight"] == 0

    asyncio.run(story())


def test_the_line_and_what_was_sent_while_standing_in_it():
    async def story():
        app = App()
        g = known(app)
        first = Request(g, "/held/1")
        await until(lambda: app.turns)
        second = Request(g, "/form", "POST", [b"a=1", b"&b=2"])
        third = Request(g, "/c")
        await until(lambda: g.stats()["inLine"] == 2)
        assert app.paths == ["/held/1"], "the app has not seen the others"
        app.turns[0].set()
        for r in (first, second, third):
            assert (await r.done()).status == 200
        assert app.bodies == [b"", b"a=1&b=2", b""]
        assert g.stats()["inFlight"] == 0

    asyncio.run(story())


def test_whoever_leaves_the_line_is_never_handed_to_the_app():
    async def story():
        app = App()
        g = known(app)
        first = Request(g, "/held/1")
        await until(lambda: app.turns)
        second, third = Request(g, "/b"), Request(g, "/c")
        await until(lambda: g.stats()["inLine"] == 2)
        second.leave()
        await second.done()
        third.task.cancel()
        await until(lambda: g.stats()["inLine"] == 0)
        app.turns[0].set()
        await first.done()
        assert (app.paths, second.status) == (["/held/1"], None)
        assert g.stats()["inFlight"] == 0 and not g._line

    asyncio.run(story())


def test_a_request_that_never_ends_gives_up_its_place():
    async def story():
        app = App()
        g = known(app)
        first = Request(g, "/held/1")
        await until(lambda: app.turns)
        start = asyncio.get_running_loop().time()
        assert (await Request(g, "/b").done()).status == 200
        assert 0.9 < asyncio.get_running_loop().time() - start < 1.5
        app.turns[0].set()
        await first.done()

    asyncio.run(story())


def test_a_crowd_gets_the_waiting_page_and_the_ticket_opens_the_door():
    async def story():
        g = gate(App())
        await Request(g, "/slow/1").done()
        crowd = [Request(g, "/slow/%d" % i) for i in range(25)]
        program = await Request(g, "/slow/99", accept="*/*").done()
        assert (program.status, program.cookies()) == (429, [])
        assert (await Request(g, "/slow/99", "HEAD").done()).body == b""
        for r in crowd:
            await r.done()
        turned = [r for r in crowd if r.status == 503]
        assert len(turned) > 10
        assert b"One moment, please" in turned[0].body
        [ticket] = turned[0].cookies()
        await asyncio.sleep(4.1)
        back = await Request(g, "/", cookie="theme=dark; " + ticket.split(";")[0]).done()
        assert back.status == 200 and "Max-Age=604800" in back.cookies()[0]
        assert g.stats()["lanes"]["newcomer"]["admitted"] == 1

    asyncio.run(story())


def test_other_protocols_pass_and_failures_give_the_place_back():
    async def story():
        seen = []

        async def odd(scope, receive, send):
            seen.append(scope["type"])
            if scope["type"] == "http":
                raise RuntimeError("boom")

        g = gate(odd)
        await g({"type": "lifespan"}, None, None)
        await g({"type": "websocket"}, None, None)
        r = Request(g, "/")
        await asyncio.wait({r.task})
        assert isinstance(r.task.exception(), RuntimeError)
        assert seen == ["lifespan", "websocket", "http"] and g.stats()["inFlight"] == 0

    asyncio.run(story())

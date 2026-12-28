"""A WSGI app with the gate in it, on waitress with 64 threads. Every page is fetched from the
simulated site. WSGI does not tell an app that a visitor has left, so it finishes their page."""

import http.client
import json
import os
import sys
import threading
from pathlib import Path

import waitress

sys.path.insert(0, str(Path(__file__).parents[2] / "adapters/python/src"))
from wicketgate.wsgi import WicketGateWSGI  # noqa: E402

SITE = os.environ["ORIGIN"].split("//")[1]


def app(environ, start_response):
    site = http.client.HTTPConnection(SITE)
    site.request("GET", environ["REQUEST_URI"])
    page = site.getresponse()
    body = page.read()
    site.close()
    start_response("%d OK" % page.status, [("Content-Type", page.headers["content-type"])])
    return [body]


gate = WicketGateWSGI(app, mode=os.environ["MODE"], capacity=float(os.environ["CAPACITY"]), secret="load test", trust_proxy=True)


def top(environ, start_response):
    if environ["PATH_INFO"] == "/wicketgate-stats":
        start_response("200 OK", [("Content-Type", "application/json")])
        return [json.dumps(gate.stats()).encode()]
    return gate(environ, start_response)


threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
waitress.serve(top, host="127.0.0.1", port=int(os.environ["PORT"]), threads=64, clear_untrusted_proxy_headers=False, connection_limit=1000)

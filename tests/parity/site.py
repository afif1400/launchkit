"""A deployed site for the scan corpora, on 127.0.0.1 only.

`start()` serves every case in CASES under `/c/<case>` on an ephemeral
port, so a corpus points its staging or production URL at
`site.url(case)`. `site.dead_url` is a port nothing listens on. Each case
maps a path under its prefix to (status, headers, body); a path it does not
list gets its "*" answer, and "/" is a homepage unless the case says
otherwise. A body may be a function of the request count, for a host whose
answers change on every request.
"""
import gzip
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import itertools
import socket
import threading

HTML = {"Content-Type": "text/html; charset=utf-8"}
TEXT = {"Content-Type": "text/plain"}
XML = {"Content-Type": "application/xml"}
JSON = {"Content-Type": "application/json"}

HOME = (200, HTML, "<!doctype html><html><head><title>Fixture</title></head><body>Home</body></html>")
NOT_FOUND = (404, TEXT, "not found")
HTML_404 = (404, HTML, "<!doctype html><html><body>Custom 404</body></html>")

ROBOTS = "User-agent: *\nAllow: /\nSitemap: https://example.com/sitemap.xml\n"
SITEMAP = ('<?xml version="1.0"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">'
           "<url><loc>https://example.com/</loc></url></urlset>")
LLMS = "# Example\n\n> A site.\n\n- [Docs](https://example.com/docs)\n"
ADS = "example.com, pub-0000000000000000, DIRECT, f08c47fec0942fa0\n"
HUMANS = "/* TEAM */\nDeveloper: Someone\n"
FILES = {
    "/robots.txt": (200, TEXT, ROBOTS),
    "/sitemap.xml": (200, XML, SITEMAP),
    "/llms.txt": (200, TEXT, LLMS),
    "/ads.txt": (200, TEXT, ADS),
    "/humans.txt": (200, TEXT, HUMANS),
}
FILE_PATHS = list(FILES)
BIG = 6 << 20


def every_file(answer):
    return {path: answer for path in FILE_PATHS}


def counted(template, content_type):
    return lambda n: (200, content_type, template.format(n=n))


CASES = {
    "present": {**FILES},
    "absent": {},
    "html-404": {"*": HTML_404},
    "alternate-paths": {
        "/sitemap-index.xml": (200, XML, '<sitemapindex xmlns="x"></sitemapindex>'),
        "/.well-known/llms.txt": (200, TEXT, LLMS),
        "/robots.txt": (200, TEXT, "# nothing to block\n"),
        "/ads.txt": (200, TEXT, "contact=ads@example.com\n"),
    },
    "sitemap-gz": {"/sitemap.xml.gz": (200, {"Content-Type": "application/octet-stream"}, gzip.compress(SITEMAP.encode()))},
    "sitemap-feed": {"/sitemap_index.xml": (200, XML, '<rss version="2.0"><channel></channel></rss>')},
    "catchall-html": {"*": (200, HTML, "<!doctype html><html><body><div id=app></div></body></html>")},
    "catchall-text": {"*": (200, TEXT, "# Fixture\n\nEverything is here, and every path says so at length.\n")},
    "varying-text": {"*": counted("# Page {n}\n\n> Generated for everything\n", TEXT)},
    "varying-html-real-files": {
        "*": counted("<!doctype html><html><body><p>request {n}</p></body></html>", HTML),
        "/llms.txt": (200, TEXT, LLMS),
        "/humans.txt": (200, TEXT, HUMANS),
        "/robots.txt": (200, TEXT, ROBOTS),
    },
    "nonce-catchall-text": {"*": counted('# Shell\n\n<meta name="csrf-token" content="t{n}">\n', TEXT)},
    "soft-404-text": every_file((200, TEXT, "Not Found")),
    "soft-404-json": every_file((200, JSON, '{"error":"not found"}')),
    "soft-404-json-octet": every_file((200, {"Content-Type": "application/octet-stream"}, '{"status":404}')),
    "error-200": every_file((200, TEXT, "Error: no such file")),
    "html-behind-comment": every_file((200, {"Content-Type": "application/octet-stream"},
                                       "<!-- build 42 -->\n<!doctype html><html><body>App</body></html>")),
    "html-behind-bom": every_file((200, TEXT, "﻿<!DOCTYPE html><html><body>App</body></html>")),
    "html-typed": {path: (200, {"Content-Type": "TEXT/HTML"}, body) for path, (_, _, body) in FILES.items()},
    "whitespace": every_file((200, TEXT, "  \n ")),
    "empty-200": every_file((200, TEXT, "")),
    "plain-words": every_file((200, TEXT, "ok")),
    "bom-and-comments": {
        "/robots.txt": (200, TEXT, "﻿" + ROBOTS),
        "/llms.txt": (200, TEXT, "﻿" + LLMS),
        "/ads.txt": (200, TEXT, "# no authorized sellers\n"),
        "/humans.txt": (200, TEXT, "﻿The team: Someone\n"),
        "/sitemap.xml": (200, XML, "﻿" + SITEMAP),
    },
    "valid-body-404": {path: (404, TEXT, body) for path, (_, _, body) in FILES.items()},
    "blocked": {"/": (403, HTML, "<html><body>Attention required</body></html>"), "*": (403, HTML, "blocked")},
    "challenge": {"/": (200, {**HTML, "cf-mitigated": "challenge"}, "<html></html>"), "*": (403, TEXT, "no")},
    "rate-limited-files": every_file((429, TEXT, "slow down")),
    "unauthorized-files": every_file((401, TEXT, "who are you")),
    "server-error-files": every_file((503, TEXT, "")),
    "server-error-home": {"/": (500, TEXT, "boom"), "*": (500, TEXT, "boom")},
    "redirects": {
        "/robots.txt": (301, {"Location": "/c/redirects/real/robots.txt"}, ""),
        "/real/robots.txt": (200, TEXT, ROBOTS),
        "/sitemap.xml": (302, {"Location": "real/sitemap.xml"}, ""),
        "/real/sitemap.xml": (200, XML, SITEMAP),
        "/llms.txt": (307, {"Location": "{dead}/llms.txt"}, ""),
        "/ads.txt": (301, {"Location": "/c/redirects/ads.txt"}, ""),
        "/humans.txt": (302, {"Location": "/c/redirects/gone"}, ""),
    },
    "redirect-no-location": every_file((302, TEXT, "")),
    "redirect-to-login": every_file((302, {"Location": "/login?next=/x"}, "")),
    "redirect-home": {"/": (301, {"Location": "/c/redirect-home/en/"}, ""), "/en/": HOME, **FILES},
    "huge": {
        "/robots.txt": (200, TEXT, "User-agent: *\n" + "#" * BIG),
        "/sitemap.xml": (200, XML, " " * 9000 + SITEMAP + " " * BIG),
        "/llms.txt": (200, TEXT, "a" * BIG),
        "/ads.txt": (200, TEXT, ("x," * (BIG // 2)) + "\n"),
        "/humans.txt": (200, TEXT, "x" * BIG),
    },
    "binary": every_file((200, {"Content-Type": "application/octet-stream"}, bytes(range(256)) * 64)),
    "deep-json": every_file((200, TEXT, "[" * 300 + "]" * 300)),
    "short-llms": {"/llms.txt": (200, TEXT, "plain words only\n")},
}


class _Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    counter = itertools.count(1)
    dead = ""

    def log_message(self, *args):
        pass

    def do_GET(self):
        parts = self.path.split("/", 3)
        case = CASES.get(parts[2]) if len(parts) > 2 and parts[1] == "c" else None
        rest = "/" + parts[3] if len(parts) > 3 else "/"
        if case is None:
            status, headers, body = NOT_FOUND
        else:
            answer = case.get(rest) or (HOME if rest == "/" else case.get("*", NOT_FOUND))
            status, headers, body = answer(next(self.counter)) if callable(answer) else answer
        body = body if isinstance(body, bytes) else body.encode()
        self.send_response(status)
        for name, value in headers.items():
            self.send_header(name, value.replace("{dead}", self.dead))
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.close_connection = True
        try:
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError):
            pass


class Site:
    cases = CASES

    def __init__(self):
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.dead_url = f"http://127.0.0.1:{s.getsockname()[1]}"
        _Handler.dead = self.dead_url
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), _Handler)
        self.server.daemon_threads = True
        self.base = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def url(self, case):
        return f"{self.base}/c/{case}"

    def close(self):
        self.server.shutdown()
        self.server.server_close()


def start():
    return Site()


if __name__ == "__main__":
    site = start()
    print(site.base, flush=True)
    threading.Event().wait()

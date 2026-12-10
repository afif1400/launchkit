"""A deployed site for the scan corpora, on 127.0.0.1 only.

`start()` serves every case in CASES under `/c/<case>` on an ephemeral
port, so a corpus points its staging or production URL at
`site.url(case)`. `site.tls_url(case)` serves the same cases on a second
port that speaks TLS with a self-signed certificate made at start, and
plain HTTP to a client that does not start a handshake, the way a local
dev server with its own certificate does. `site.dead_url` is a port
nothing listens on. Each case
maps a path under its prefix to (status, headers, body); a path it does not
list gets its "*" answer, and "/" is a homepage unless the case says
otherwise. A body may be a function of the request count, for a host whose
answers change on every request.
"""
import gzip
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import itertools
from pathlib import Path
import socket
import ssl
import struct
import subprocess
from tempfile import TemporaryDirectory
import threading
import zlib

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

PRIVACY = (200, HTML, "<!doctype html><html><body><h1>Privacy Policy</h1><p>We collect very little.</p></body></html>")
TERMS = (200, HTML, "<!doctype html><html><body><h1>Terms of Service</h1><p>Be nice.</p></body></html>")
LEGAL_PATHS = ["/privacy", "/privacy-policy", "/privacypolicy", "/legal/privacy", "/legal/privacy-policy",
               "/policies/privacy", "/policies/privacy-policy", "/privacy-notice", "/privacy-statement",
               "/info/privacy", "/about/privacy", "/privacy.html", "/privacy-policy.html",
               "/terms", "/terms-of-service", "/termsofservice", "/tos", "/legal/terms",
               "/legal/terms-of-service", "/legal/tos", "/policies/terms", "/policies/terms-of-service",
               "/terms-and-conditions", "/terms-conditions", "/info/terms", "/about/terms", "/eula",
               "/terms.html", "/terms-of-service.html"]
FOOTER = ('<!doctype html><html><head><title>Fixture</title></head><body><footer>\n'
          '<!-- <a href="/old-terms">Terms of Service</a> -->\n<a href="/datenschutz">Privacy Policy</a>\n'
          "<a class=\"x\" href='https://legal.example.net/acme/agb'><span>Terms of\n Service</span></a>\n"
          "</footer></body></html>")
NONCE_SHELL = ('<!doctype html><html><head><title>Acme</title>\n<meta name="csrf-token" content="tok{n}">\n'
               '<script nonce="n{n}">window.__CSRF__ = {{"csrfToken":"x{n}"}}</script></head>\n'
               '<body><form><input type="hidden" name="authenticity_token" value="a{n}"></form>'
               "<div id=\"root\"></div></body></html>")


def stock_404(body):
    return {"*": (404, HTML, body)}


# Cases for the favicon, error page and legal page checks. A case name
# never contains "privacy", "terms", "tos" or "eula": it is part of every
# URL, and a redirect only counts when its target names the page.
PAGE_CASES = {
    "legal-present": {"/privacy": PRIVACY, "/terms": TERMS},
    "legal-late-batch": {"/about/privacy": PRIVACY, "/eula": TERMS},
    "legal-html-files": {"/privacy.html": PRIVACY, "/terms-of-service.html": TERMS},
    "legal-redirects": {
        "/privacy": (301, {"Location": "/c/legal-redirects/policies/privacy-notice"}, ""),
        "/policies/privacy-notice": PRIVACY,
        "/terms": (302, {"Location": "/c/legal-redirects/"}, ""),
        "/legal/terms": (308, {"Location": "{dead}/legal/terms"}, ""),
    },
    "legal-slash-then-404": {p: (308, {"Location": f"/c/legal-slash-then-404{p}/"}, "") for p in LEGAL_PATHS},
    "legal-off-site": {"*": (302, {"Location": "{dead_local}/landing"}, "")},
    "legal-login-wall": {"*": (302, {"Location": "/login?next=/x"}, "")},
    "legal-hop-limit": {**{f"/hop{i}": (302, {"Location": f"/c/legal-hop-limit/hop{i + 1}"}, "") for i in range(9)},
                        "/privacy": (302, {"Location": "/c/legal-hop-limit/hop0"}, ""),
                        "/terms": (302, {"Location": "/c/legal-hop-limit/hop6"}, ""), "/hop9": PRIVACY},
    "legal-nonce-shell": {"*": counted(NONCE_SHELL, HTML)},
    "legal-nonce-real": {"*": counted(NONCE_SHELL, HTML), "/privacy": PRIVACY, "/terms": TERMS},
    "legal-home-links": {"/": (200, HTML, FOOTER)},
    "legal-home-escaped": {"/": (200, HTML, b'<a href="/%70rivacy-center">Datenschutz</a>'
                                            b'<a href="/r\xffules">T&amp;C</a><a href="/x/%54ERMS-and-more">AGB</a>')},
    "legal-home-not-links": {"/": (200, HTML, '<a href="#privacy">Privacy</a><a href="javascript:terms()">Terms</a>'
                                              '<a href="mailto:privacy@x">Mail</a><a href="/x">Terms</a>')},
    "legal-one-page": {"/privacy-statement": PRIVACY},
    "error-stock-nginx": stock_404("<html>\r\n<head><title>404 Not Found</title></head>\r\n<body>\r\n<center>"
                                   "<h1>404 Not Found</h1></center>\r\n<hr><center>nginx</center>\r\n</body>\r\n</html>"),
    "error-stock-apache": stock_404('<!DOCTYPE HTML PUBLIC "-//IETF//DTD HTML 2.0//EN"><html><head><title>404 Not Found'
                                    "</title></head><body><h1>Not Found</h1><p>The requested URL was not found on this "
                                    "server.</p><hr><address>Apache/2.4.58 Server at x Port 80</address></body></html>"),
    "error-stock-bare": stock_404("<html><head><title>404 Not Found</title></head><body><h1>404 Not Found</h1></body></html>"),
    "error-stock-express": stock_404("<!DOCTYPE html><html><body><pre>Cannot GET /x</pre></body></html>"),
    "error-stock-next": stock_404('<!DOCTYPE html><html><body><h1 class="next-error-h1">404</h1></body></html>'),
    "error-untyped-html": {"*": (404, TEXT, "<!doctype html><html><body><h1>We lost that page</h1></body></html>")},
    "error-redirected": {"*": (302, {"Location": "/c/error-redirected/missing"}, ""), "/missing": HTML_404},
    "error-huge": {"*": (404, HTML, "<html><body>" + "x" * BIG)},
    "error-gone": {"*": (410, HTML, "<html><body>Gone</body></html>")},
    "icons-home": {"/": (200, HTML, '<html><head><link rel="shortcut icon" href="/f.ico"><link rel="apple-touch-icon" '
                                    'href="/a.png"><link rel="manifest" href="/m.json"></head></html>')},
    "icon-only-home": {"/": (200, HTML, '<html><head><link rel="ICON" href="/f.ico"><link rel="apple-touch-icon"></head>'
                                        "</html>")},
}


# Cases for the SEO checks: homepages with their tags, and the social
# images they name, as header-only PNG, JPEG, GIF and WebP files. Image
# paths are relative so they resolve under the case's own prefix.
def png(w, h, color=6):
    ihdr = b"IHDR" + struct.pack(">IIBBBBB", w, h, 8, color, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + struct.pack(">I", 13) + ihdr + struct.pack(">I", zlib.crc32(ihdr))


def jpeg(w, h, jfif=True):
    app = b"\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00" if jfif else b"\xff\xe1\x00\x04ab"
    sof = b"\xff\xc0\x00\x11\x08" + struct.pack(">HH", h, w) + b"\x03\x01\x22\x00\x02\x11\x01\x03\x11\x01"
    return b"\xff\xd8" + app + sof + (b"" if jfif else b"\xff\xda\x00\x08")


def gif(w, h):
    return b"GIF89a" + struct.pack("<HH", w, h) + b"\x00\x00\x00"


def webp(chunk):
    return b"RIFF" + struct.pack("<I", len(chunk) + 4) + b"WEBP" + chunk


VP8 = webp(b"VP8 \x0a\x00\x00\x00\x10\x02\x00\x9d\x01\x2a" + struct.pack("<HH", 1200, 630))
VP8L = webp(b"VP8L\x05\x00\x00\x00\x2f" + struct.pack("<I", 1199 | 629 << 14))
VP8X = webp(b"VP8X\x0a\x00\x00\x00\x10\x00\x00\x00" + struct.pack("<I", 599)[:3] + struct.pack("<I", 299)[:3])
PNG = {"Content-Type": "image/png"}
SOCIAL = ('<meta property="og:url" content="https://example.com/"><meta property="og:type" content="website">'
          '<meta name="twitter:card" content="summary_large_image">')


def seo_home(og="", twitter="", extra=""):
    tags = (f'<meta property="og:image" content="{og}">' if og else "") + \
        (f'<meta name="twitter:image" content="{twitter}">' if twitter else "")
    return (200, HTML, f'<!doctype html><html lang="en"><head><title>Acme</title>'
                       f'<meta name="description" content="Things"><meta property="og:title" content="Acme">'
                       f'<meta property="og:description" content="Things"><meta name="viewport" content="width=device-width">'
                       f'<link rel="canonical" href="https://example.com/">{SOCIAL}{tags}{extra}</head><body></body></html>')


def image_case(body, og="og.png", twitter="", headers=PNG):
    return {"/": seo_home(og, twitter), "/og.png": (200, headers, body), "/tw.png": (200, headers, body)}


SEO_CASES = {
    "seo-full": {"/": seo_home("og.png", "tw.png", '<script type="application/ld+json">{"@context":"https://schema.org"}</script>'),
                 "/og.png": (200, PNG, png(1200, 630)), "/tw.png": (200, PNG, png(600, 300))},
    "seo-tolerance": image_case(png(1200, 628), twitter="og.png"),
    "seo-small-jpeg": image_case(jpeg(100, 50)),
    "seo-exif-jpeg": image_case(jpeg(1000, 500, jfif=False)),
    "seo-gif": image_case(gif(250, 150), twitter="tw.png"),
    "seo-webp-vp8": image_case(VP8),
    "seo-webp-vp8l": image_case(VP8L, twitter="tw.png"),
    "seo-webp-vp8x": image_case(VP8X),
    "seo-webp-broken": image_case(VP8[:20]),
    "seo-paletted-png": image_case(png(1200, 630, color=3)),
    "seo-not-an-image": image_case("<html>nope</html>", headers=HTML),
    "seo-image-404": {"/": seo_home("/missing.png", "tw.png")},
    "seo-image-redirect": {"/": seo_home("old.png"), "/old.png": (302, {"Location": "/c/seo-image-redirect/og.png"}, ""),
                           "/og.png": (200, PNG, png(1200, 630))},
    "seo-image-data-url": {"/": seo_home("data:image/png;base64,AAAA")},
    "seo-no-og-image": {"/": seo_home("", "tw.png"), "/tw.png": (200, PNG, png(1200, 600))},
    "seo-canonical-relative": {"/": (200, HTML, '<html><head><link rel="canonical" href="/page"><meta name="viewport" content=""></head></html>')},
    "seo-blank-meta": {"/": (200, HTML, '<html lang=" "><head><title> </title><meta name="description" content="  ">'
                                        '<meta property="og:title" content="x"><meta name="og:description" content="y"></head></html>')},
}


SECURE = {"X-Content-Type-Options": "nosniff", "Referrer-Policy": "strict-origin-when-cross-origin",
          "Content-Security-Policy": "default-src 'self'"}


def headers_home(**headers):
    return {"/": (200, {**HTML, **headers}, HOME[2])}


HEALTH_JSON = (200, JSON, '{"status":"ok"}')
META_CSP = ('<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="default-src \'self\'">'
            "</head><body>Home</body></html>")

# Cases for the security header and health endpoint checks. "{tls}" in a
# header is the TLS port's base URL.
NETWORK_CASES = {
    "headers-all": headers_home(**SECURE),
    "headers-weak-csp": headers_home(**{**SECURE, "Content-Security-Policy": "default-src 'self'; script-src 'self' 'unsafe-inline'"}),
    "headers-eval-csp": headers_home(**{**SECURE, "Content-Security-Policy": "script-src 'self' 'unsafe-eval'"}),
    "headers-wildcard-csp": headers_home(**{**SECURE, "Content-Security-Policy": "default-src * 'unsafe-inline'"}),
    "headers-no-script-csp": headers_home(**{**SECURE, "Content-Security-Policy": "frame-ancestors 'none'"}),
    "headers-strict-csp": headers_home(**{**SECURE, "Content-Security-Policy":
                                          "script-src 'nonce-r4nd0m' 'strict-dynamic' https: 'unsafe-inline'; object-src 'none'"}),
    "headers-invalid": headers_home(**{"X-Content-Type-Options": "sniff", "Referrer-Policy": "unsafe-url, bogus",
                                       "Content-Security-Policy": "style-src 'self'"}),
    "headers-referrer-list": headers_home(**{**SECURE, "Referrer-Policy": "no-referrer, Strict-Origin ",
                                             "X-Content-Type-Options": " NoSniff"}),
    "headers-empty": headers_home(**{"X-Content-Type-Options": "  ", "Referrer-Policy": "", "Content-Security-Policy": " "}),
    "headers-meta-csp": {"/": (200, {**HTML, "X-Content-Type-Options": "nosniff", "Referrer-Policy": "same-origin"}, META_CSP)},
    "headers-404-home": {"/": (404, {**HTML, **SECURE}, "<html><body>Not here</body></html>")},
    "headers-none": {},
    "health-json": {"/health": HEALTH_JSON},
    "health-healthz-204": {"/healthz": (204, TEXT, "")},
    "health-status-text": {"/status": (200, TEXT, "ok")},
    "health-api": {"/api/health": HEALTH_JSON, "/_health": (200, TEXT, "fine")},
    "health-auth": {"/health": (401, TEXT, "who are you"), "/healthz": (403, TEXT, "no")},
    "health-redirect": {"/health": (301, {"Location": "/c/health-redirect/health/"}, ""), "/health/": HEALTH_JSON},
    "health-off-site": {"/health": (302, {"Location": "{dead_local}/health"}, "")},
    "health-to-tls": {"/health": (302, {"Location": "{tls}/c/health-json/health"}, "")},
    "health-custom": {"/internal/up": (200, TEXT, "up")},
    "health-varying-json": {"*": counted("<!doctype html><html><body>shell {n}</body></html>", HTML),
                            "/health": counted('{{"status":"ok","n":{n}}}', JSON)},
    "home-to-tls": {"/": (301, {"Location": "{tls}/c/headers-all/"}, "")},
}


# Cases for the IndexNow key probe and the Stripe webhook route.
INDEXNOW_KEY = "0123456789abcdef0123456789abcdef"
KEY_PATH = f"/{INDEXNOW_KEY}.txt"
KEY_CASES = {
    "key-served": {KEY_PATH: (200, TEXT, INDEXNOW_KEY)},
    "key-bom-spaced": {KEY_PATH: (200, TEXT, "\ufeff  " + INDEXNOW_KEY + "\r\n")},
    "key-wrong": {KEY_PATH: (200, TEXT, INDEXNOW_KEY[::-1])},
    "key-redirected": {KEY_PATH: (301, {"Location": "/c/key-redirected/k.txt"}, ""), "/k.txt": (200, TEXT, INDEXNOW_KEY)},
    "key-to-dead": {KEY_PATH: (302, {"Location": "{dead}/k.txt"}, "")},
    "key-challenge": {KEY_PATH: (200, {**HTML, "cf-mitigated": "challenge"}, "<html></html>")},
    "key-challenge-title": {KEY_PATH: (200, HTML, "<html><head><title>Just a moment...</title></head></html>")},
    "key-escaped": {"/a%20b%3Fc%2Fd%23e.txt": (200, TEXT, "a b?c/d#e")},
    "key-padded": {KEY_PATH: (200, TEXT, INDEXNOW_KEY + " " * BIG)},
    "key-gone": {KEY_PATH: (410, TEXT, "")},
    "key-rate-limited": {KEY_PATH: (429, TEXT, "")},
    "webhook-post-only": {"*": (405, TEXT, "Method Not Allowed")},
}


CASES = {
    **NETWORK_CASES,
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
    **PAGE_CASES,
    **KEY_CASES,
    **SEO_CASES,
}


class _Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    counter = itertools.count(1)
    dead = ""
    dead_local = ""
    tls = ""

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
            for mark, base in (("{dead_local}", self.dead_local), ("{dead}", self.dead), ("{tls}", self.tls)):
                value = value.replace(mark, base)
            self.send_header(name, value)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.close_connection = True
        try:
            self.end_headers()
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError):
            pass


class _EitherServer(ThreadingHTTPServer):
    """Speaks TLS to a client whose first byte starts a handshake, and plain
    HTTP to any other."""
    tls = None

    def finish_request(self, request, client_address):
        try:
            request.settimeout(10)
            if request.recv(1, socket.MSG_PEEK) == b"\x16":
                request = self.tls.wrap_socket(request, server_side=True)
        except OSError:
            return
        super().finish_request(request, client_address)


def self_signed_context():
    with TemporaryDirectory() as temp:
        cert, key = Path(temp, "cert.pem"), Path(temp, "key.pem")
        subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
                        "-nodes", "-days", "2", "-subj", "/CN=127.0.0.1", "-addext", "subjectAltName=IP:127.0.0.1",
                        "-keyout", str(key), "-out", str(cert)], check=True, capture_output=True)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert, key)
    return context


class Site:
    cases = CASES

    def __init__(self):
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.dead_url = f"http://127.0.0.1:{s.getsockname()[1]}"
        _Handler.dead = self.dead_url
        _Handler.dead_local = self.dead_url.replace("127.0.0.1", "localhost")
        # The default listen backlog of 5 resets connections when a scan
        # asks many pages at once.
        ThreadingHTTPServer.request_queue_size = 128
        _EitherServer.tls = self_signed_context()
        self.servers = [ThreadingHTTPServer(("127.0.0.1", 0), _Handler), _EitherServer(("127.0.0.1", 0), _Handler)]
        for server in self.servers:
            server.daemon_threads = True
            threading.Thread(target=server.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.servers[0].server_address[1]}"
        self.tls_base = _Handler.tls = f"https://127.0.0.1:{self.servers[1].server_address[1]}"

    def url(self, case):
        return f"{self.base}/c/{case}"

    def tls_url(self, case):
        return f"{self.tls_base}/c/{case}"

    def close(self):
        for server in self.servers:
            server.shutdown()
            server.server_close()


def start():
    return Site()


if __name__ == "__main__":
    site = start()
    print(site.base, flush=True)
    threading.Event().wait()

"""A DNS zone for the email_auth corpora, on 127.0.0.1 only.

`start()` answers queries over UDP and TCP on one ephemeral port, so a scan
reaches it through LAUNCHKIT_DNS_SERVER and asks nothing else. A name in
ZONE answers with its TXT records, each a list of character-strings; the
SERVFAIL marker answers with a server failure; any other name does not
exist. An answer longer than the 1232 bytes a UDP query allows comes back
truncated, so the client asks again over TCP.
"""
import socket
import socketserver
import struct
import threading

SERVFAIL = "servfail"
UDP_LIMIT = 1232

LONG_SPF = "v=spf1 " + " ".join(f"ip4:192.0.2.{i}" for i in range(1, 100)) + " -all"
VERIFICATIONS = [[f"site-verification-{i}=" + "k" * 60] for i in range(12)]

ZONE = {
    "pass.test": [["v=spf1 include:_spf.pass.test ~all"], ["site-verification=abc"]],
    "_dmarc.pass.test": [["v=DMARC1; p=reject; rua=mailto:d@pass.test"]],
    "split.test": [["v=DMARC1; p=none"]],
    "www.split.test": [["v=spf1 ", "include:_spf.split.test -all"]],
    "_dmarc.split.test": [["v=DMARC1; p=quarantine"]],
    "mail.org.test": [["v=spf1 a mx -all"]],
    "_dmarc.org.test": [["V = DMARC1; P=Reject"]],
    "spf-only.test": [["v=spf1 include:_spf.google.example include:_spf.mailer.example ~all"]],
    "_dmarc.dmarc-only.test": [["v=DMARC1; p=none"]],
    "nodata.test": [],
    "_dmarc.nodata.test": [],
    "two-spf.test": [["v=spf1 -all"], ["v=spf1 include:a.test ~all"]],
    "_dmarc.two-spf.test": [["v=DMARC1; p=reject"]],
    "open.test": [["v=spf1 +all"]],
    "typo.test": [["v=spf1 inlcude:_spf.typo.test ~all"]],
    "_dmarc.typo.test": [["v=DMARC1; p=none; p=reject"]],
    "no-policy.test": [["v=spf1 -all"]],
    "_dmarc.no-policy.test": [["v=DMARC1; rua=mailto:d@no-policy.test"]],
    "big.test": [[LONG_SPF[i:i + 255] for i in range(0, len(LONG_SPF), 255)], *VERIFICATIONS],
    "_dmarc.big.test": [["v=DMARC1; p=reject"]],
    "broken.test": SERVFAIL,
    "_dmarc.broken.test": [["v=DMARC1; p=reject"]],
    "half.test": [["v=spf1 -all"]],
    "_dmarc.half.test": SERVFAIL,
    "www.child-broken.test": SERVFAIL,
    "child-broken.test": [["v=spf1 -all"]],
    "_dmarc.child-broken.test": [["v=DMARC1; p=reject"]],
}


def answer(query, limit):
    """The reply to `query`, or None for a datagram that is not a query."""
    if len(query) < 17 or query[2] & 0x80:
        return None
    at, labels = 12, []
    while at < len(query) and query[at]:
        labels.append(query[at + 1:at + 1 + query[at]].decode("ascii", "replace"))
        at += 1 + query[at]
    end = at + 5
    if end > len(query):
        return None
    qtype = struct.unpack(">H", query[at + 1:at + 3])[0]
    name = ".".join(labels).lower()
    found = ZONE.get(name)
    rcode, answers = 3, []
    if found == SERVFAIL:
        rcode = 2
    elif found is not None:
        rcode = 0
        if qtype == 16:
            for strings in found:
                data = b"".join(bytes([len(s)]) + s.encode() for s in strings)
                answers.append(b"\xc0\x0c" + struct.pack(">HHIH", 16, 1, 60, len(data)) + data)
    head = query[:2] + bytes([0x81 | (query[2] & 0x01), 0x80 | rcode])
    reply = head + struct.pack(">HHHH", 1, len(answers), 0, 0) + query[12:end] + b"".join(answers)
    if len(reply) > limit:
        reply = query[:2] + bytes([0x83, 0x80]) + struct.pack(">HHHH", 1, 0, 0, 0) + query[12:end]
    return reply


class _Udp(socketserver.BaseRequestHandler):
    def handle(self):
        data, sock = self.request
        reply = answer(data, UDP_LIMIT)
        if reply:
            sock.sendto(reply, self.client_address)


class _Tcp(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.settimeout(5)
        try:
            size = struct.unpack(">H", self.request.recv(2, socket.MSG_WAITALL))[0]
            reply = answer(self.request.recv(size, socket.MSG_WAITALL), 65535)
            if reply:
                self.request.sendall(struct.pack(">H", len(reply)) + reply)
        except (OSError, struct.error):
            pass


class Zone:
    def __init__(self):
        for _ in range(20):
            udp = socketserver.ThreadingUDPServer(("127.0.0.1", 0), _Udp)
            try:
                tcp = socketserver.ThreadingTCPServer(("127.0.0.1", udp.server_address[1]), _Tcp)
                break
            except OSError:
                udp.server_close()
        else:
            raise RuntimeError("no port free for both UDP and TCP")
        self.servers = [udp, tcp]
        for server in self.servers:
            server.daemon_threads = True
            threading.Thread(target=server.serve_forever, daemon=True).start()
        self.address = f"127.0.0.1:{udp.server_address[1]}"

    def close(self):
        for server in self.servers:
            server.shutdown()
            server.server_close()


def start():
    return Zone()


if __name__ == "__main__":
    zone = start()
    print(zone.address, flush=True)
    threading.Event().wait()

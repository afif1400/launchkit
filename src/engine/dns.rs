//! TXT lookups against the system's DNS servers: one UDP query with EDNS,
//! repeated over TCP when the answer comes back truncated.

use super::cancel;
use std::collections::hash_map::RandomState;
use std::ffi::OsStr;
use std::hash::{BuildHasher, Hasher};
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

/// How long a lookup may take on the system's servers, and again on the
/// fallback.
pub const TIMEOUT: Duration = Duration::from_secs(5);

/// One `ip:port` that replaces the system's servers and the fallback.
pub const SERVER_ENV: &str = "LAUNCHKIT_DNS_SERVER";

/// Asked when the system's servers fail, so a flaky local resolver does not
/// turn into a warning. Never asked after an answer that the name is absent.
const FALLBACK: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), 53);

const TXT: u16 = 16;
const UDP_SIZE: u16 = 1232;
const TICK: Duration = Duration::from_millis(100);

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The name does not exist or holds no TXT records.
    NotFound,
    /// No server answered: "lookup <name> on <server>: <reason>".
    Failed(String),
}

/// The TXT records at `name`, each record's strings joined.
pub fn txt(name: &str) -> Result<Vec<Vec<u8>>, Error> {
    txt_via(std::env::var_os(SERVER_ENV).as_deref(), name)
}

/// `txt`, asking only `server` when the server variable holds one.
fn txt_via(server: Option<&OsStr>, name: &str) -> Result<Vec<Vec<u8>>, Error> {
    if let Some(server) = server {
        return match server.to_str().and_then(|s| s.parse().ok()) {
            Some(server) => txt_from(&[server], name, TIMEOUT),
            None => Err(Error::Failed(format!("{SERVER_ENV} is not an ip:port"))),
        };
    }
    match txt_from(&system_servers(), name, TIMEOUT) {
        Err(Error::Failed(_)) if !cancel::requested() => txt_from(&[FALLBACK], name, TIMEOUT),
        done => done,
    }
}

/// Asks `servers` in order, each with an even share of what is left of
/// `timeout`, until one answers.
fn txt_from(servers: &[SocketAddr], name: &str, timeout: Duration) -> Result<Vec<Vec<u8>>, Error> {
    let name = name.strip_suffix('.').unwrap_or(name);
    if !is_domain_name(name) {
        return Err(Error::NotFound);
    }
    let question = question(name);
    let deadline = Instant::now() + timeout;
    let mut failure = "no DNS servers".to_string();
    for (i, &server) in servers.iter().enumerate() {
        let left = deadline.saturating_duration_since(Instant::now());
        let share = left / (servers.len() - i) as u32;
        match ask(server, &question, Instant::now() + share) {
            Ok(Reply::Records(records)) => return Ok(records),
            Ok(Reply::NotFound) => return Err(Error::NotFound),
            Ok(Reply::Truncated) => failure = "truncated answer".into(),
            Err(reason) => failure = reason,
        }
        failure = format!("lookup {name} on {server}: {failure}");
        if cancel::requested() {
            break;
        }
    }
    Err(Error::Failed(failure))
}

enum Reply {
    Records(Vec<Vec<u8>>),
    NotFound,
    Truncated,
}

fn ask(server: SocketAddr, question: &[u8], deadline: Instant) -> Result<Reply, String> {
    let id = RandomState::new().build_hasher().finish() as u16;
    let query = message(id, question);
    match parse(&udp(server, &query, id, question, deadline)?, question)? {
        Reply::Truncated => parse(&tcp(server, &query, id, question, deadline)?, question),
        reply => Ok(reply),
    }
}

/// The question section for a TXT query: labels, the root, type, class IN.
fn question(name: &str) -> Vec<u8> {
    let mut q = Vec::with_capacity(name.len() + 6);
    for label in name.split('.') {
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.extend_from_slice(&[0, 0, TXT as u8, 0, 1]);
    q
}

/// A recursive query with one question and an EDNS record that allows
/// answers up to `UDP_SIZE` bytes over UDP.
fn message(id: u16, question: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(12 + question.len() + 11);
    m.extend_from_slice(&id.to_be_bytes());
    m.extend_from_slice(&[0x01, 0, 0, 1, 0, 0, 0, 0, 0, 1]);
    m.extend_from_slice(question);
    m.extend_from_slice(&[0, 0, 41]);
    m.extend_from_slice(&UDP_SIZE.to_be_bytes());
    m.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    m
}

/// Whether `reply` answers query `id`'s one question; anything else on the
/// socket is ignored, as a spoofed or stale datagram would be.
fn answers(reply: &[u8], id: u16, question: &[u8]) -> bool {
    reply.len() >= 12 + question.len()
        && reply[..2] == id.to_be_bytes()
        && reply[2] & 0x80 != 0
        && reply[4..6] == [0, 1]
        && reply[12..12 + question.len()].eq_ignore_ascii_case(question)
}

/// Time left before `deadline`, at most one tick so a cancelled scan stops
/// waiting soon.
fn tick(deadline: Instant) -> Result<Duration, String> {
    if cancel::requested() {
        return Err("scan cancelled".into());
    }
    match deadline.saturating_duration_since(Instant::now()) {
        Duration::ZERO => Err("i/o timeout".into()),
        left => Ok(left.min(TICK)),
    }
}

fn io_reason(e: std::io::Error) -> String {
    match e.kind() {
        ErrorKind::ConnectionRefused => "connection refused".into(),
        ErrorKind::ConnectionReset => "connection reset".into(),
        kind => kind.to_string(),
    }
}

fn udp(
    server: SocketAddr,
    query: &[u8],
    id: u16,
    question: &[u8],
    deadline: Instant,
) -> Result<Vec<u8>, String> {
    let any = match server {
        SocketAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        SocketAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
    };
    tick(deadline)?;
    let socket = UdpSocket::bind((any, 0)).map_err(io_reason)?;
    socket.connect(server).map_err(io_reason)?;
    socket.send(query).map_err(io_reason)?;
    let mut buf = vec![0; 65535];
    loop {
        socket
            .set_read_timeout(Some(tick(deadline)?))
            .map_err(io_reason)?;
        match socket.recv(&mut buf) {
            Ok(n) if answers(&buf[..n], id, question) => {
                buf.truncate(n);
                return Ok(buf);
            }
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(io_reason(e)),
        }
    }
}

fn tcp(
    server: SocketAddr,
    query: &[u8],
    id: u16,
    question: &[u8],
    deadline: Instant,
) -> Result<Vec<u8>, String> {
    tick(deadline)?;
    let left = deadline.saturating_duration_since(Instant::now());
    let mut stream = TcpStream::connect_timeout(&server, left).map_err(io_reason)?;
    stream.set_write_timeout(Some(left)).map_err(io_reason)?;
    let mut framed = (query.len() as u16).to_be_bytes().to_vec();
    framed.extend_from_slice(query);
    stream.write_all(&framed).map_err(io_reason)?;
    let mut len = [0; 2];
    read_full(&mut stream, &mut len, deadline)?;
    let mut reply = vec![0; u16::from_be_bytes(len).into()];
    read_full(&mut stream, &mut reply, deadline)?;
    if !answers(&reply, id, question) {
        return Err("server misbehaving".into());
    }
    Ok(reply)
}

/// Fills `buf` by `deadline`, however slowly the server sends.
fn read_full(stream: &mut TcpStream, buf: &mut [u8], deadline: Instant) -> Result<(), String> {
    let mut filled = 0;
    while filled < buf.len() {
        stream
            .set_read_timeout(Some(tick(deadline)?))
            .map_err(io_reason)?;
        match stream.read(&mut buf[filled..]) {
            Ok(0) => return Err("connection closed".into()),
            Ok(n) => filled += n,
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(io_reason(e)),
        }
    }
    Ok(())
}

/// Reads the TXT records out of a reply that `answers` the question.
fn parse(reply: &[u8], question: &[u8]) -> Result<Reply, String> {
    const BAD: &str = "cannot unmarshal DNS message";
    let flags = u16::from_be_bytes([reply[2], reply[3]]);
    if flags & 0x0200 != 0 {
        return Ok(Reply::Truncated);
    }
    match flags & 0xf {
        0 => {}
        3 => return Ok(Reply::NotFound),
        _ => return Err("server misbehaving".into()),
    }
    let count = u16::from_be_bytes([reply[6], reply[7]]);
    let mut at = 12 + question.len();
    let mut records = Vec::new();
    for _ in 0..count {
        at = skip_name(reply, at).ok_or(BAD)?;
        let head = reply.get(at..at + 10).ok_or(BAD)?;
        let kind = u16::from_be_bytes([head[0], head[1]]);
        let class = u16::from_be_bytes([head[2], head[3]]);
        let len = usize::from(u16::from_be_bytes([head[8], head[9]]));
        let data = reply.get(at + 10..at + 10 + len).ok_or(BAD)?;
        at += 10 + len;
        if kind == TXT && class == 1 {
            records.push(strings(data).ok_or(BAD)?);
        }
    }
    Ok(if records.is_empty() {
        Reply::NotFound
    } else {
        Reply::Records(records)
    })
}

/// The offset just past the (possibly compressed) name at `at`.
fn skip_name(msg: &[u8], mut at: usize) -> Option<usize> {
    loop {
        let len = *msg.get(at)?;
        match len & 0xc0 {
            0 if len == 0 => return Some(at + 1),
            0 => at += 1 + usize::from(len),
            0xc0 => return msg.get(at + 1).map(|_| at + 2),
            _ => return None,
        }
    }
}

/// A TXT record's character-strings, joined.
fn strings(mut data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len());
    while let Some((&len, rest)) = data.split_first() {
        let len = usize::from(len);
        out.extend_from_slice(rest.get(..len)?);
        data = &rest[len..];
    }
    Some(out)
}

/// A name a DNS query can carry: letters, digits, `_` and inner `-` in
/// labels of 1 to 63 bytes, at most 253 bytes in all, not all digits.
/// Anything else is absent without asking.
fn is_domain_name(name: &str) -> bool {
    name.len() <= 253
        && name.bytes().any(|b| !b.is_ascii_digit() && b != b'.')
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
}

/// The nameservers of a resolv.conf, at most three, port 53; the local
/// host when it names none.
#[cfg(any(not(windows), test))]
fn servers_in(conf: &str) -> Vec<SocketAddr> {
    let found: Vec<SocketAddr> = conf
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            if fields.next()? != "nameserver" {
                return None;
            }
            fields.next()?.parse::<IpAddr>().ok()
        })
        .take(3)
        .map(|ip| SocketAddr::new(ip, 53))
        .collect();
    if found.is_empty() {
        local_servers()
    } else {
        found
    }
}

fn local_servers() -> Vec<SocketAddr> {
    vec![
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 53),
        SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 53),
    ]
}

// ponytail: macOS's per-domain resolvers (/etc/resolver, VPN split DNS) are
// not read; mail records live in public DNS, which resolv.conf's servers
// reach. Read the SystemConfiguration store if a private domain needs them.
#[cfg(not(windows))]
fn system_servers() -> Vec<SocketAddr> {
    servers_in(&std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default())
}

// ponytail: GetNetworkParams lists IPv4 servers only. Switch to
// GetAdaptersAddresses if an IPv6-only network needs its servers.
#[cfg(windows)]
fn system_servers() -> Vec<SocketAddr> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetNetworkParams, FIXED_INFO_W2KSP1, IP_ADDR_STRING,
    };
    let mut len = 0u32;
    unsafe { GetNetworkParams(std::ptr::null_mut(), &mut len) };
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    if buf.len() * 8 < std::mem::size_of::<FIXED_INFO_W2KSP1>()
        || unsafe { GetNetworkParams(buf.as_mut_ptr().cast(), &mut len) } != 0
    {
        return local_servers();
    }
    let info = unsafe { &*buf.as_ptr().cast::<FIXED_INFO_W2KSP1>() };
    let mut found = Vec::new();
    let mut node: *const IP_ADDR_STRING = &info.DnsServerList;
    while let Some(entry) = unsafe { node.as_ref() } {
        let text: Vec<u8> = entry.IpAddress.String.iter().map(|&c| c as u8).collect();
        let text = text.split(|&b| b == 0).next().unwrap_or_default();
        if let Some(ip) = std::str::from_utf8(text).ok().and_then(|t| t.parse().ok()) {
            found.push(SocketAddr::new(ip, 53));
        }
        if found.len() == 3 {
            break;
        }
        node = entry.Next;
    }
    if found.is_empty() {
        local_servers()
    } else {
        found
    }
}

#[cfg(test)]
#[path = "dns_tests.rs"]
mod tests;

//! The production site's TLS certificate: whether a handshake accepts it,
//! and how much of its life is left.

use std::io;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{verify_server_name, WebPkiServerVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, RootCertStore};

use super::{CheckResult, Context, Severity};
use crate::engine::cancel;
use crate::engine::http::{is_local_url, os_roots, public_ips, Client, Url, TIMEOUT};
use crate::engine::page::same_site;

const ID: &str = "ssl";
const TITLE: &str = "SSL certificate";

const HOUR: i128 = 3_600_000_000_000;
const DAY: i128 = 24 * HOUR;

pub fn run(ctx: &Context) -> CheckResult {
    let now = SystemTime::now();
    judge(&ctx.production_url(), https_upgrade, |u| {
        grade_host(u, &os_root_store(), now)
    })
}

/// The verdict for `production`, with `upgrade` finding where an http://
/// URL lands and `grade` handshaking with an https one.
pub(super) fn judge(
    production: &str,
    upgrade: impl FnOnce(&Url) -> Option<Url>,
    grade: impl Fn(&Url) -> CheckResult,
) -> CheckResult {
    if production.is_empty() {
        return skipped("No production URL configured");
    }
    // A local dev URL has no public certificate to check.
    if is_local_url(production) {
        return skipped("Skipped for local URL");
    }
    let Some(url) = Url::parse(production) else {
        return result(Severity::Warn, "Invalid production URL".into(), &[]);
    };
    if url.scheme.is_empty() || url.host.is_empty() {
        // "example.com" parses as a bare path: the config is missing the
        // scheme, which says nothing about whether the site uses HTTPS.
        let fix = format!(
            "Write the production URL in preflight.yml with its scheme, e.g. https://{}",
            production.strip_prefix("//").unwrap_or(production)
        );
        return result(
            Severity::Warn,
            format!("Production URL has no scheme: {production}"),
            &[&fix],
        );
    }
    if url.scheme != "https" {
        // An http:// URL usually belongs to a site that redirects to
        // HTTPS, which has a certificate to grade.
        if let Some(upgraded) = upgrade(&url) {
            return plain_http_result(grade(&upgraded));
        }
        return result(
            Severity::Error,
            "Production URL does not use HTTPS".into(),
            &[
                "Use HTTPS for your production site",
                "Get a free SSL certificate from Let's Encrypt",
            ],
        );
    }
    grade(&url)
}

/// Where an http:// production URL ends up when that is an https URL on
/// the same site.
fn https_upgrade(url: &Url) -> Option<Url> {
    let response = Client::new(TIMEOUT, &[]).get(&url.to_string()).ok()?;
    let landed = Url::parse(&response.url)?;
    (landed.scheme == "https" && same_site(url.hostname(), landed.hostname())).then_some(landed)
}

/// A good certificate behind an http:// URL is still a warning: every
/// other check requests the URL as written.
fn plain_http_result(mut graded: CheckResult) -> CheckResult {
    let fix = "Write the production URL in preflight.yml with https://";
    if !graded.passed {
        graded.message += " (production URL is written with http:// and redirects to HTTPS)";
        graded.suggestions.push(fix.into());
        return graded;
    }
    let mut message = graded.message;
    if let Some(first) = message.get_mut(..1) {
        first.make_ascii_lowercase();
    }
    result(
        Severity::Warn,
        format!("Production URL is written with http:// but redirects to HTTPS ({message})"),
        &[fix],
    )
}

fn os_root_store() -> Arc<RootCertStore> {
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(
        os_roots()
            .iter()
            .map(|c| CertificateDer::from(c.der().to_vec())),
    );
    Arc::new(roots)
}

/// Handshakes with the host of an https URL, refusing private addresses,
/// and grades the certificate it presents.
fn grade_host(url: &Url, roots: &Arc<RootCertStore>, now: SystemTime) -> CheckResult {
    let deadline = Instant::now() + TIMEOUT;
    let hostname = url.hostname().to_string();
    let ips = match resolve(&hostname, deadline) {
        Ok(ips) => ips,
        Err(e) => return could_not_connect(&e),
    };
    let Ok(public) = public_ips(&ips) else {
        return result(
            Severity::Warn,
            "Refused to connect: production URL resolved to a private/loopback address".into(),
            &[],
        );
    };
    let port = match url.port() {
        "" => 443,
        p => match p.parse() {
            Ok(port) => port,
            Err(_) => return could_not_connect(&format!("invalid port {p:?}")),
        },
    };
    let addrs: Vec<SocketAddr> = public
        .into_iter()
        .map(|ip| SocketAddr::new(ip, port))
        .collect();
    grade_addrs(&addrs, &hostname, roots, now, deadline)
}

/// The addresses of a host name, giving up at `deadline`.
fn resolve(host: &str, deadline: Instant) -> Result<Vec<IpAddr>, String> {
    let (tx, rx) = mpsc::sync_channel(1);
    let target = (host.to_string(), 0);
    thread::spawn(move || {
        let _ = tx.send(
            target
                .to_socket_addrs()
                .map(|a| a.map(|a| a.ip()).collect::<Vec<_>>()),
        );
    });
    let left = deadline.saturating_duration_since(Instant::now());
    match rx.recv_timeout(left) {
        Ok(Ok(ips)) if !ips.is_empty() => Ok(ips),
        Ok(Ok(_)) => Err(format!("no IP addresses for {host}")),
        Ok(Err(e)) => Err(format!("lookup {host}: {e}")),
        Err(_) => Err(format!("lookup {host}: i/o timeout")),
    }
}

/// How a handshake with one address went.
enum Handshake {
    /// The certificate verified; the leaf it presented.
    Verified(Vec<u8>),
    /// Verification rejected the certificate; the leaf, when one arrived.
    Rejected(Option<Vec<u8>>),
    /// No handshake: the connection failed.
    Failed(String),
}

/// Tries each address in turn, as one dial would, and grades the first
/// that verifies, or the last failure.
pub(super) fn grade_addrs(
    addrs: &[SocketAddr],
    hostname: &str,
    roots: &Arc<RootCertStore>,
    now: SystemTime,
    deadline: Instant,
) -> CheckResult {
    let now = unix_nanos(now);
    let mut last = Handshake::Failed(format!("no IP addresses for {hostname}"));
    for addr in addrs {
        last = handshake(*addr, hostname, roots, now, deadline);
        if matches!(last, Handshake::Verified(_)) {
            break;
        }
    }
    match last {
        Handshake::Verified(leaf) => match validity(&leaf) {
            Some(v) => expiry_result(v, now),
            None => result(Severity::Error, "No SSL certificate found".into(), &[]),
        },
        Handshake::Rejected(leaf) => rejected_result(leaf.as_deref(), hostname, now),
        Handshake::Failed(e) => could_not_connect(&e),
    }
}

fn handshake(
    addr: SocketAddr,
    hostname: &str,
    roots: &Arc<RootCertStore>,
    now: i128,
    deadline: Instant,
) -> Handshake {
    if cancel::requested() {
        return Handshake::Failed("scan cancelled".into());
    }
    let left = deadline.saturating_duration_since(Instant::now());
    if left < Duration::from_millis(10) {
        return Handshake::Failed(format!("dial tcp {addr}: i/o timeout"));
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let capture = Arc::new(Capture {
        webpki: WebPkiServerVerifier::builder_with_provider(roots.clone(), provider.clone())
            .build()
            .ok(),
        provider: provider.clone(),
        leaf: Mutex::default(),
        now: UnixTime::since_unix_epoch(Duration::from_nanos(now.max(0) as u64)),
    });
    let outcome = (|| -> io::Result<()> {
        let name = ServerName::try_from(hostname.to_string()).map_err(io::Error::other)?;
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .dangerous()
            .with_custom_certificate_verifier(capture.clone())
            .with_no_client_auth();
        let mut conn = ClientConnection::new(Arc::new(config), name).map_err(io::Error::other)?;
        let mut sock = Bounded {
            sock: TcpStream::connect_timeout(&addr, left)?,
            deadline,
        };
        while conn.is_handshaking() {
            conn.complete_io(&mut sock)?;
        }
        Ok(())
    })();
    let leaf = capture
        .leaf
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    match outcome {
        Ok(()) => leaf.map_or_else(|| Handshake::Rejected(None), Handshake::Verified),
        Err(e) => match e.get_ref().and_then(|i| i.downcast_ref()) {
            Some(rustls::Error::InvalidCertificate(_)) => Handshake::Rejected(leaf),
            _ => Handshake::Failed(e.to_string()),
        },
    }
}

/// A socket that fails every read and write once the deadline passes or
/// the scan is cancelled. complete_io keeps reading while bytes trickle
/// in, so a timeout on the socket alone does not bound the handshake.
struct Bounded {
    sock: TcpStream,
    deadline: Instant,
}

impl Bounded {
    fn left(&self) -> io::Result<Duration> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if cancel::requested() || left.is_zero() {
            let addr = self.sock.peer_addr()?;
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("tls handshake with {addr}: i/o timeout"),
            ));
        }
        Ok(left)
    }
}

impl io::Read for Bounded {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.sock.set_read_timeout(Some(self.left()?))?;
        self.sock.read(buf)
    }
}

impl io::Write for Bounded {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.sock.set_write_timeout(Some(self.left()?))?;
        self.sock.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.sock.flush()
    }
}

/// The standard verifier, run at the scan's clock, keeping the leaf it
/// was shown so a rejection can say what was wrong with it.
#[derive(Debug)]
struct Capture {
    /// None when the system has no trusted roots at all.
    webpki: Option<Arc<WebPkiServerVerifier>>,
    provider: Arc<CryptoProvider>,
    leaf: Mutex<Option<Vec<u8>>>,
    now: UnixTime,
}

impl ServerCertVerifier for Capture {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        *self.leaf.lock().unwrap_or_else(|e| e.into_inner()) = Some(end_entity.to_vec());
        match &self.webpki {
            Some(v) => v.verify_server_cert(
                end_entity,
                intermediates,
                server_name,
                ocsp_response,
                self.now,
            ),
            None => Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer,
            )),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn could_not_connect(e: &str) -> CheckResult {
    result(Severity::Warn, format!("Could not connect: {e}"), &[])
}

/// A certificate the handshake rejected is an error whatever the reason:
/// browsers show an interstitial. The leaf says which reason to name.
fn rejected_result(leaf: Option<&[u8]>, hostname: &str, now: i128) -> CheckResult {
    let Some((leaf, v)) = leaf.and_then(|l| Some((l, validity(l)?))) else {
        return result(
            Severity::Error,
            "Certificate verification failed".into(),
            &["Check the certificate installed on your production host"],
        );
    };
    let (message, fix) = if now > v.not_after {
        (
            format!(
                "SSL certificate expired {} days ago",
                (hours(now - v.not_after) / 24.0) as i64
            ),
            "Renew your SSL certificate immediately".to_string(),
        )
    } else if now < v.not_before {
        (
            "SSL certificate is not valid yet".into(),
            "Check the clock on the host that issued the certificate".into(),
        )
    } else if !covers(leaf, hostname) {
        // Not naming the names on the certificate, which can reveal
        // internal hosts.
        (
            "Certificate hostname mismatch".into(),
            format!("Issue a certificate that covers {hostname}"),
        )
    } else {
        (
            "Certificate is not trusted (self-signed or unknown issuer)".into(),
            "Use a certificate from a trusted CA such as Let's Encrypt".into(),
        )
    };
    result(Severity::Error, message, &[&fix])
}

fn covers(leaf: &[u8], hostname: &str) -> bool {
    let der = CertificateDer::from(leaf);
    let (Ok(cert), Ok(name)) = (
        ParsedCertificate::try_from(&der),
        ServerName::try_from(hostname),
    ) else {
        return false;
    };
    verify_server_name(&cert, &name).is_ok()
}

/// A verified certificate is an error when it is close enough to expiry
/// that renewal has clearly failed, and a warning when renewal is overdue.
pub(super) fn expiry_result(v: Validity, now: i128) -> CheckResult {
    let remaining = v.not_after - now;
    let (error_below, warn_below) = expiry_thresholds(v.not_after - v.not_before);
    if remaining <= error_below {
        return result(
            Severity::Error,
            format!("SSL certificate expires in {}", expires_in(remaining)),
            &[
                "Renew your SSL certificate soon",
                "Consider enabling auto-renewal",
            ],
        );
    }
    if remaining <= warn_below {
        return result(
            Severity::Warn,
            format!("SSL certificate expires in {}", expires_in(remaining)),
            &["Plan to renew your SSL certificate"],
        );
    }
    CheckResult {
        passed: true,
        ..result(
            Severity::Info,
            format!("Valid, expires in {}", expires_in(remaining)),
            &[],
        )
    }
}

/// How much remaining validity is an error and how much a warning, for a
/// certificate with `lifetime` nanoseconds of life: under a tenth is an
/// error and under a third a warning, capped at a week and a month so a
/// year-long certificate is not flagged months ahead. Lifetimes are now
/// as short as six days, and one renewed on schedule spends its whole
/// life inside fixed windows.
pub(super) fn expiry_thresholds(lifetime: i128) -> (i128, i128) {
    let (error, warn) = (7 * DAY, 30 * DAY);
    if lifetime <= 0 {
        return (error, warn);
    }
    (error.min(lifetime / 10), warn.min(lifetime / 3))
}

/// The time left, in hours under two days so a short-lived certificate
/// does not read as "expires in 0 days".
pub(super) fn expires_in(remaining: i128) -> String {
    if remaining < 2 * DAY {
        return format!("{} hours", remaining / HOUR);
    }
    format!("{} days", (hours(remaining) / 24.0).round() as i64)
}

fn hours(nanos: i128) -> f64 {
    (nanos / HOUR) as f64 + (nanos % HOUR) as f64 / HOUR as f64
}

fn unix_nanos(t: SystemTime) -> i128 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    }
}

/// A certificate's validity window, in nanoseconds since the epoch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Validity {
    pub not_before: i128,
    pub not_after: i128,
}

/// Reads notBefore and notAfter out of a DER certificate.
pub(super) fn validity(der: &[u8]) -> Option<Validity> {
    let (cert, _) = tlv(der, 0x30)?;
    let (tbs, _) = tlv(cert, 0x30)?;
    let mut rest = tbs;
    if rest.first() == Some(&0xa0) {
        rest = tlv(rest, 0xa0)?.1;
    }
    // serialNumber, signature, issuer
    for tag in [0x02, 0x30, 0x30] {
        rest = tlv(rest, tag)?.1;
    }
    let (window, _) = tlv(rest, 0x30)?;
    let (not_before, rest) = time(window)?;
    let (not_after, _) = time(rest)?;
    Some(Validity {
        not_before: i128::from(not_before) * 1_000_000_000,
        not_after: i128::from(not_after) * 1_000_000_000,
    })
}

/// The contents of the DER element at the start of `input` when its tag
/// is `tag`, and what follows it.
fn tlv(input: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    let (&first, rest) = input.split_first()?;
    if first != tag {
        return None;
    }
    let (&len, mut rest) = rest.split_first()?;
    let len = if len < 0x80 {
        usize::from(len)
    } else {
        let n = usize::from(len & 0x7f);
        if n == 0 || n > 4 || rest.len() < n {
            return None;
        }
        let (bytes, after) = rest.split_at(n);
        rest = after;
        bytes
            .iter()
            .fold(0usize, |acc, b| acc << 8 | usize::from(*b))
    };
    (rest.len() >= len).then(|| rest.split_at(len))
}

/// A UTCTime or GeneralizedTime in seconds since the epoch, and what
/// follows it.
fn time(input: &[u8]) -> Option<(i64, &[u8])> {
    let tag = *input.first()?;
    let year_digits = match tag {
        0x17 => 2,
        0x18 => 4,
        _ => return None,
    };
    let (text, rest) = tlv(input, tag)?;
    if text.len() != year_digits + 11 || text.last() != Some(&b'Z') {
        return None;
    }
    let digits = &text[..text.len() - 1];
    if !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let num = |s: &[u8]| s.iter().fold(0i64, |acc, d| acc * 10 + i64::from(d - b'0'));
    let mut year = num(&digits[..year_digits]);
    if year_digits == 2 {
        year += if year < 50 { 2000 } else { 1900 };
    }
    let field = |i: usize| num(&digits[year_digits + 2 * i..year_digits + 2 * i + 2]);
    let (month, day, hour, minute, second) = (field(0), field(1), field(2), field(3), field(4));
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some((days * 86_400 + hour * 3_600 + minute * 60 + second, rest))
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn skipped(message: &str) -> CheckResult {
    CheckResult {
        skipped: true,
        ..result(Severity::Info, message.into(), &[])
    }
}

fn result(severity: Severity, message: String, suggestions: &[&str]) -> CheckResult {
    CheckResult {
        details: Vec::new(),
        id: ID,
        title: TITLE,
        passed: false,
        skipped: false,
        inconclusive: false,
        severity,
        message,
        live_probe: None,
        evidence_level: None,
        file_coverage: None,
        finding_ids: Vec::new(),
        suggestions: suggestions.iter().map(|&s| s.into()).collect(),
    }
}

//! Outbound HTTP for the checks that ask a deployed site. Every request
//! refuses private, loopback, link-local and other internal addresses
//! unless the operator configured that exact `host:port` as a local site.
//! The check runs on the addresses the connection is then made to, on
//! every redirect hop, so DNS cannot answer differently between the check
//! and the connect.

use std::collections::HashSet;
use std::fmt;
use std::io::{self, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ureq::config::Config;
use ureq::http::{HeaderMap, Uri};
use ureq::tls::{Certificate, RootCerts, TlsConfig};
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{
    time, ConnectionDetails, Connector, DefaultConnector, NextTimeout, Transport,
};

use super::cancel;

pub const TIMEOUT: Duration = Duration::from_secs(10);

pub const MAX_RESPONSE_BODY: u64 = 5 << 20;

const MAX_REDIRECTS: u32 = 9;

const REDIRECT_STATUSES: [u16; 5] = [301, 302, 303, 307, 308];

/// ureq's shortest connect attempt; less than this left counts as none.
const MIN_DIAL: Duration = Duration::from_millis(10);

/// ureq parses the whole response head out of its input buffer, so
/// `input_buffer_size` must be larger than this.
const MAX_RESPONSE_HEADER: usize = 1 << 20;

const USER_AGENT: &str = "Launchkit/0.1";

const PRIVATE_V4: [(Ipv4Addr, u8); 8] = [
    (Ipv4Addr::new(0, 0, 0, 0), 8),
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
    (Ipv4Addr::new(127, 0, 0, 0), 8),
    (Ipv4Addr::new(169, 254, 0, 0), 16),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
    (Ipv4Addr::new(224, 0, 0, 0), 4),
];

/// fec0::/10 is deprecated site-local. 64:ff9b:1::/48 is local-use NAT64,
/// whose translation to IPv4 is network-specific.
const PRIVATE_V6: [(Ipv6Addr, u8); 7] = [
    (Ipv6Addr::UNSPECIFIED, 128),
    (Ipv6Addr::LOCALHOST, 128),
    (Ipv6Addr::new(0x64, 0xff9b, 1, 0, 0, 0, 0, 0), 48),
    (Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 0), 7),
    (Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0), 10),
    (Ipv6Addr::new(0xfec0, 0, 0, 0, 0, 0, 0, 0), 10),
    (Ipv6Addr::new(0xff00, 0, 0, 0, 0, 0, 0, 0), 8),
];

/// The IPv4 address an IPv6 address reaches: IPv4-mapped, NAT64
/// (64:ff9b::/96) or 6to4 (2002::/16, the IPv4 in bits 16-47).
fn embedded_v4(v6: Ipv6Addr) -> Option<Ipv4Addr> {
    let [a, b, c, d, e, f, ..] = v6.segments();
    let o = v6.octets();
    match (a, b, c, d, e, f) {
        (0x64, 0xff9b, 0, 0, 0, 0) => Some(Ipv4Addr::new(o[12], o[13], o[14], o[15])),
        (0x2002, ..) => Some(Ipv4Addr::new(o[2], o[3], o[4], o[5])),
        _ => v6.to_ipv4_mapped(),
    }
}

pub fn is_private_ip(ip: IpAddr) -> bool {
    fn within(addr: u128, net: u128, bits: u8, width: u8) -> bool {
        (addr ^ net) >> (width - bits) == 0
    }
    let v4 = match ip {
        IpAddr::V4(v4) => v4,
        IpAddr::V6(v6) => match embedded_v4(v6) {
            Some(v4) => v4,
            None => {
                return PRIVATE_V6
                    .iter()
                    .any(|(net, bits)| within(v6.into(), (*net).into(), *bits, 128))
            }
        },
    };
    PRIVATE_V4
        .iter()
        .any(|(net, bits)| within(u32::from(v4).into(), u32::from(*net).into(), *bits, 32))
}

/// Drops the private addresses from a host's resolved set and fails only
/// when none are left, so a public host whose DNS also lists a stray
/// link-local record still connects over its public address. The error is
/// the first private address.
pub fn public_ips(ips: &[IpAddr]) -> Result<Vec<IpAddr>, IpAddr> {
    let (private, public): (Vec<IpAddr>, Vec<IpAddr>) =
        ips.iter().partition(|ip| is_private_ip(**ip));
    match private.first() {
        Some(ip) if public.is_empty() => Err(*ip),
        _ => Ok(public),
    }
}

/// Set for a scan that must not go online. Every request then fails.
pub static OFFLINE: AtomicBool = AtomicBool::new(false);

#[derive(Debug)]
pub enum Error {
    PrivateAddress(IpAddr),
    /// The host name did not resolve.
    Unresolved(String),
    /// The TLS handshake rejected the server's certificate.
    Certificate(String),
    Timeout(String),
    Request(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PrivateAddress(ip) => {
                write!(
                    f,
                    "refusing to connect to private or loopback address: {ip}"
                )
            }
            Error::Unresolved(msg)
            | Error::Certificate(msg)
            | Error::Timeout(msg)
            | Error::Request(msg) => f.write_str(msg),
        }
    }
}

/// Carries a refusal out of the resolver, through ureq's error type.
#[derive(Debug)]
struct Refused(IpAddr);

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        Error::PrivateAddress(self.0).fmt(f)
    }
}

impl std::error::Error for Refused {}

/// Carries a failed name lookup out of the resolver.
#[derive(Debug)]
struct Unresolved(String);

impl fmt::Display for Unresolved {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unresolved {}

impl From<ureq::Error> for Error {
    fn from(e: ureq::Error) -> Self {
        let text = e.to_string();
        let ureq::Error::Io(io) = &e else {
            return match e {
                ureq::Error::Timeout(_) => Error::Timeout(text),
                _ => Error::Request(text),
            };
        };
        let inner = io.get_ref();
        if let Some(Refused(ip)) = inner.and_then(|i| i.downcast_ref()) {
            return Error::PrivateAddress(*ip);
        }
        if let Some(Unresolved(msg)) = inner.and_then(|i| i.downcast_ref()) {
            return Error::Unresolved(msg.clone());
        }
        if let Some(rustls::Error::InvalidCertificate(_)) = inner.and_then(|i| i.downcast_ref()) {
            return Error::Certificate(text);
        }
        if io.kind() == io::ErrorKind::TimedOut {
            return Error::Timeout(text);
        }
        Error::Request(text)
    }
}

#[derive(Debug)]
struct Guard {
    exempt: HashSet<String>,
}

impl Resolver for Guard {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        if !matches!(uri.scheme_str(), Some("http" | "https")) {
            return Err(ureq::Error::BadUri(format!(
                "unsupported protocol scheme: {uri}"
            )));
        }
        let resolved = DefaultResolver::default()
            .resolve(uri, config, timeout)
            .map_err(|e| match e {
                ureq::Error::Timeout(_) | ureq::Error::BadUri(_) => e,
                e => ureq::Error::Io(io::Error::other(Unresolved(e.to_string()))),
            })?;
        let host = uri
            .host()
            .unwrap_or_default()
            .trim_start_matches('[')
            .trim_end_matches(']');
        let port = resolved.first().map_or(0, |a| a.port());
        let target = join_host_port(&host.to_ascii_lowercase(), &port.to_string());
        if self.exempt.contains(&target) {
            return Ok(resolved);
        }
        let ips: Vec<IpAddr> = resolved.iter().map(|a| a.ip()).collect();
        let public =
            public_ips(&ips).map_err(|ip| ureq::Error::Io(io::Error::other(Refused(ip))))?;
        let mut out = self.empty();
        for addr in resolved.iter().filter(|a| public.contains(&a.ip())) {
            out.push(*addr);
        }
        Ok(out)
    }
}

/// Tries the addresses that answered before ahead of the others, so a host
/// with one dead address costs its wait once, not on every request.
#[derive(Debug, Default)]
struct Dial {
    inner: DefaultConnector,
    answered: Mutex<HashSet<SocketAddr>>,
}

impl Dial {
    fn order(&self, addrs: &[SocketAddr]) -> Vec<SocketAddr> {
        let answered = self.answered.lock().unwrap_or_else(PoisonError::into_inner);
        let mut addrs = addrs.to_vec();
        addrs.sort_by_key(|addr| !answered.contains(addr));
        addrs
    }

    fn remember(&self, addr: SocketAddr) {
        let mut answered = self.answered.lock().unwrap_or_else(PoisonError::into_inner);
        answered.insert(addr);
    }
}

impl Connector for Dial {
    type Out = Box<dyn Transport>;

    fn connect(
        &self,
        details: &ConnectionDetails,
        _: Option<()>,
    ) -> Result<Option<Self::Out>, ureq::Error> {
        let deadline = Instant::now() + *details.timeout.after;
        let mut last = ureq::Error::Timeout(details.timeout.reason);
        for (i, addr) in self.order(&details.addrs).into_iter().enumerate() {
            if cancel::requested() {
                return Err(ureq::Error::Io(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "scan cancelled",
                )));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left < MIN_DIAL {
                return Err(ureq::Error::Timeout(details.timeout.reason));
            }
            let share = halving_share(left, details.addrs.len() - i);
            let mut addrs = details.resolver.empty();
            addrs.push(addr);
            let attempt = ConnectionDetails {
                uri: details.uri,
                addrs,
                config: details.config,
                request_level: details.request_level,
                resolver: details.resolver,
                now: time::Instant::now(),
                timeout: NextTimeout {
                    after: share.into(),
                    ..details.timeout
                },
                current_time: details.current_time.clone(),
                run_connector: details.run_connector.clone(),
                register_shutdown: details.register_shutdown.clone(),
            };
            match self.inner.connect(&attempt, None) {
                Err(e @ (ureq::Error::Timeout(_) | ureq::Error::Io(_))) => last = e,
                done => {
                    if done.is_ok() {
                        self.remember(addr);
                    }
                    return done;
                }
            }
        }
        Err(last)
    }
}

/// The first of `count` attempts' slices of `left` when each slice is half
/// the one before and together they add up to `left`.
fn halving_share(left: Duration, count: usize) -> Duration {
    left.mul_f64(0.5 / (1.0 - 0.5f64.powi(count as i32)))
}

/// Checked by rustls, not the OS: the OS may fetch issuers and revocation
/// data from URLs in the server's certificate, past the address guard.
#[cfg(not(target_os = "macos"))]
pub(super) fn os_roots() -> Vec<Certificate<'static>> {
    rustls_native_certs::load_native_certs()
        .certs
        .iter()
        .map(|der| Certificate::from_der(der).to_owned())
        .collect()
}

/// Checked by rustls, not the OS: the OS may fetch issuers and revocation
/// data from URLs in the server's certificate, past the address guard.
#[cfg(target_os = "macos")]
pub(super) fn os_roots() -> Vec<Certificate<'static>> {
    use security_framework::trust_settings::{Domain, TrustSettings};

    let read = |domain| {
        let certs = TrustSettings::new(domain).iter().into_iter().flatten();
        certs
            .map(|cert| {
                let self_issued = cert.subject() == cert.issuer();
                (
                    cert.to_der(),
                    self_issued,
                    macos::trust_settings(&cert, domain),
                )
            })
            .collect()
    };
    tls_roots(
        read(Domain::User),
        read(Domain::Admin),
        read(Domain::System),
    )
    .iter()
    .map(|der| Certificate::from_der(der).to_owned())
    .collect()
}

#[cfg(any(target_os = "macos", test))]
#[derive(Clone)]
struct TrustSetting {
    policy_name: Option<String>,
    policy_oid: Option<String>,
    result: Option<i64>,
    constrained: bool,
}

#[cfg(any(target_os = "macos", test))]
#[derive(Clone)]
struct Unreadable;

#[cfg(any(target_os = "macos", test))]
type DomainSettings = Vec<(Vec<u8>, bool, Result<Vec<TrustSetting>, Unreadable>)>;

#[cfg(any(target_os = "macos", test))]
fn tls_roots(user: DomainSettings, admin: DomainSettings, system: DomainSettings) -> Vec<Vec<u8>> {
    let mut seen = HashSet::new();
    [user, admin, system]
        .into_iter()
        .flatten()
        .filter(|(der, _, _)| seen.insert(der.clone()))
        .filter(|(_, self_issued, settings)| {
            settings
                .as_deref()
                .is_ok_and(|entries| trusted_for_tls(entries, *self_issued))
        })
        .map(|(der, _, _)| der)
        .collect()
}

/// Apple's trust settings rules: an empty array means "always trust", an
/// entry without a result means TrustRoot, and TrustRoot only anchors a
/// self-issued certificate (any other needs TrustAsRoot).
#[cfg(any(target_os = "macos", test))]
fn trusted_for_tls(entries: &[TrustSetting], self_issued: bool) -> bool {
    const TRUST_ROOT: i64 = 1;
    const TRUST_AS_ROOT: i64 = 2;
    const SSL_POLICY_OID: &str = "1.2.840.113635.100.1.3";
    let anchors = |result| result == TRUST_AS_ROOT || (result == TRUST_ROOT && self_issued);
    (!entries.is_empty() || self_issued)
        && entries.iter().all(|e| {
            !e.constrained
                && e.policy_name
                    .as_deref()
                    .is_none_or(|name| name == "sslServer")
                && e.policy_oid
                    .as_deref()
                    .is_none_or(|oid| oid == SSL_POLICY_OID)
                && anchors(e.result.unwrap_or(TRUST_ROOT))
        })
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::c_void;

    use core_foundation::array::{CFArray, CFArrayRef};
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
    use core_foundation::number::CFNumber;
    use core_foundation::string::{CFString, CFStringRef};
    use security_framework::certificate::SecCertificate;
    use security_framework::policy::SecPolicy;
    use security_framework::trust_settings::Domain;
    use security_framework_sys::base::SecPolicyRef;
    use security_framework_sys::trust_settings::SecTrustSettingsCopyTrustSettings;

    use super::{TrustSetting, Unreadable};

    pub fn trust_settings(
        cert: &SecCertificate,
        domain: Domain,
    ) -> Result<Vec<TrustSetting>, Unreadable> {
        let mut array: CFArrayRef = std::ptr::null();
        let status = unsafe {
            SecTrustSettingsCopyTrustSettings(cert.as_concrete_TypeRef(), domain.into(), &mut array)
        };
        if status != 0 || array.is_null() {
            return Err(Unreadable);
        }
        // SAFETY: a Copy function hands the caller ownership (create rule).
        let array: CFArray = unsafe { CFArray::wrap_under_create_rule(array) };
        array
            .get_all_values()
            .into_iter()
            .map(|item| {
                let dict = cf(item).downcast::<CFDictionary>()?;
                let get = |key| {
                    let key = CFString::from_static_string(key);
                    dict.find(key.as_CFTypeRef()).map(|value| cf(*value))
                };
                let known = [
                    "kSecTrustSettingsPolicyName",
                    "kSecTrustSettingsPolicy",
                    "kSecTrustSettingsResult",
                ];
                Some(TrustSetting {
                    policy_name: match get("kSecTrustSettingsPolicyName") {
                        Some(name) => Some(name.downcast::<CFString>()?.to_string()),
                        None => None,
                    },
                    policy_oid: match get("kSecTrustSettingsPolicy") {
                        Some(policy) => Some(policy_oid(&policy.downcast::<SecPolicy>()?)?),
                        None => None,
                    },
                    result: match get("kSecTrustSettingsResult") {
                        Some(result) => Some(result.downcast::<CFNumber>()?.to_i64()?),
                        None => None,
                    },
                    constrained: dict.len()
                        > known.into_iter().filter(|&k| get(k).is_some()).count(),
                })
            })
            .collect::<Option<_>>()
            .ok_or(Unreadable)
    }

    fn policy_oid(policy: &SecPolicy) -> Option<String> {
        let properties = unsafe { SecPolicyCopyProperties(policy.as_concrete_TypeRef()) };
        if properties.is_null() {
            return None;
        }
        // SAFETY: a Copy function hands the caller ownership (create rule).
        let properties: CFDictionary = unsafe { CFDictionary::wrap_under_create_rule(properties) };
        let oid = properties.find(unsafe { kSecPolicyOid }.cast())?;
        Some(cf(*oid).downcast::<CFString>()?.to_string())
    }

    #[link(name = "Security", kind = "framework")]
    extern "C" {
        static kSecPolicyOid: CFStringRef;
        fn SecPolicyCopyProperties(policy: SecPolicyRef) -> CFDictionaryRef;
    }

    fn cf(value: *const c_void) -> CFType {
        // SAFETY: CF containers hold non-null CF objects; the get rule retains it.
        unsafe { CFType::wrap_under_get_rule(value) }
    }
}

/// A blocking client for one scan. It never uses a proxy: through one, the
/// address check would only ever see the proxy.
#[derive(Clone)]
pub struct Client {
    agent: ureq::Agent,
    /// The same agent with no exemptions, for a chain that has left them.
    public: ureq::Agent,
    exempt: Arc<HashSet<String>>,
    timeout: Duration,
    deadline: Option<Instant>,
    follow_redirects: bool,
}

impl Client {
    /// `exempt` lists the `host:port` targets (see [`addr_from_url`]) the
    /// operator configured as local sites; only those may resolve to
    /// private addresses.
    pub fn new(timeout: Duration, exempt: &[String]) -> Client {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .proxy(None)
            .max_redirects(0)
            .max_idle_connections(0)
            .max_response_header_size(MAX_RESPONSE_HEADER)
            .input_buffer_size(MAX_RESPONSE_HEADER + (64 << 10))
            .user_agent(USER_AGENT)
            .tls_config(
                TlsConfig::builder()
                    .root_certs(RootCerts::Specific(Arc::new(os_roots())))
                    .build(),
            )
            .build();
        let exempt: HashSet<String> = exempt
            .iter()
            .filter(|a| !a.is_empty())
            .map(|a| normalize_addr(a))
            .collect();
        let agent =
            |exempt| ureq::Agent::with_parts(config.clone(), Dial::default(), Guard { exempt });
        Client {
            agent: agent(exempt.clone()),
            public: agent(HashSet::new()),
            exempt: Arc::new(exempt),
            timeout,
            deadline: None,
            follow_redirects: true,
        }
    }

    /// The same client, with every request ending by `deadline`.
    pub fn with_deadline(&self, deadline: Instant) -> Client {
        Client {
            deadline: Some(deadline),
            ..self.clone()
        }
    }

    /// Whether too little of this client's deadline is left to open a
    /// connection.
    pub fn expired(&self) -> bool {
        self.deadline
            .is_some_and(|d| Instant::now() + MIN_DIAL >= d)
    }

    /// The client for the next hop of a redirect chain, at `url`. A chain
    /// keeps the exemptions only while every hop is on an exempt
    /// `host:port`: once it leaves them, a host there could send it back.
    pub fn for_hop(&self, url: &str) -> Client {
        if self.exempt.contains(&addr_from_url(url)) {
            return self.clone();
        }
        Client {
            agent: self.public.clone(),
            exempt: Arc::default(),
            ..self.clone()
        }
    }

    /// The same client, returning each redirect instead of following it.
    pub fn without_redirects(&self) -> Client {
        Client {
            follow_redirects: false,
            ..self.clone()
        }
    }

    pub fn get(&self, url: &str) -> Result<Response, Error> {
        self.request(false, url)
    }

    /// A HEAD request, kept as HEAD across redirects.
    pub fn head(&self, url: &str) -> Result<Response, Error> {
        self.request(true, url)
    }

    fn request(&self, head: bool, url: &str) -> Result<Response, Error> {
        if OFFLINE.load(Ordering::Relaxed) {
            return Err(Error::Request("this scan stays offline".into()));
        }
        let deadline = self
            .deadline
            .unwrap_or_else(|| Instant::now() + self.timeout);
        let mut client = self.clone();
        let mut url = url.to_string();
        let mut redirects = 0;
        loop {
            client = client.for_hop(&url);
            let left = deadline.saturating_duration_since(Instant::now());
            let response = if head {
                client
                    .agent
                    .head(&url)
                    .config()
                    .timeout_global(Some(left))
                    .build()
                    .call()
            } else {
                client
                    .agent
                    .get(&url)
                    .config()
                    .timeout_global(Some(left))
                    .build()
                    .call()
            }?;
            let (parts, body) = response.into_parts();
            let response = Response {
                status: parts.status.as_u16(),
                headers: parts.headers,
                url: url.clone(),
                body,
            };
            let location = response.header("location");
            let location = location.trim();
            if !self.follow_redirects
                || !REDIRECT_STATUSES.contains(&response.status)
                || location.is_empty()
            {
                return Ok(response);
            }
            if redirects == MAX_REDIRECTS {
                return Err(Error::Request("too many redirects".into()));
            }
            redirects += 1;
            let mut next = Url::parse(&url)
                .zip(Url::parse(location))
                .map(|(base, reference)| base.resolve(&reference))
                .ok_or_else(|| {
                    Error::Request(format!("failed to parse Location header {location:?}"))
                })?;
            next.fragment = None;
            url = next.to_string();
        }
    }
}

pub struct Response {
    pub status: u16,
    pub headers: HeaderMap,
    /// The URL that answered, after any redirects.
    pub url: String,
    body: ureq::Body,
}

impl Response {
    pub fn header(&self, name: &str) -> String {
        header(&self.headers, name)
    }

    pub fn into_body(self) -> impl Read {
        let encoding = self.header("content-encoding");
        let reader = self.body.into_reader();
        let reader: Box<dyn Read + Send> =
            if encoding != "gzip" && encoding.eq_ignore_ascii_case("gzip") {
                Box::new(flate2::read::MultiGzDecoder::new(reader))
            } else {
                Box::new(reader)
            };
        reader.take(MAX_RESPONSE_BODY)
    }
}

/// The first value of a header, or "" when the response has none.
pub fn header(headers: &HeaderMap, name: &str) -> String {
    headers
        .get(name)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
        .unwrap_or_default()
}

/// The `host:port` a URL connects to, with the scheme's default port
/// filled in. A bare `localhost:3000` is read as http. "" when the URL has
/// no host.
pub fn addr_from_url(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let candidate = if lower.starts_with("http://") || lower.starts_with("https://") {
        raw.to_string()
    } else {
        format!("http://{raw}")
    };
    Url::parse(&candidate).map(|u| u.addr()).unwrap_or_default()
}

pub fn is_local_url(raw: &str) -> bool {
    let candidate = if raw.starts_with("http://") || raw.starts_with("https://") {
        raw.to_string()
    } else {
        format!("http://{raw}")
    };
    let Some(url) = Url::parse(&candidate) else {
        return false;
    };
    let host = url.hostname().to_lowercase();
    if host.is_empty() {
        return false;
    }
    if matches!(host.as_str(), "localhost" | "127.0.0.1" | "0.0.0.0" | "::1") {
        return true;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return ip.to_canonical().is_loopback();
    }
    [".test", ".localhost", ".ddev.site", ".lndo.site"]
        .iter()
        .any(|tld| host.ends_with(tld))
}

fn join_host_port(host: &str, port: &str) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn normalize_addr(addr: &str) -> String {
    let lower = addr.to_ascii_lowercase();
    match lower.rsplit_once(':') {
        Some((host, port)) if !port.contains(']') => {
            join_host_port(host.trim_start_matches('[').trim_end_matches(']'), port)
        }
        _ => lower,
    }
}

/// A URL split the way RFC 3986 does: the path, query and fragment stay
/// escaped as written.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Url {
    pub scheme: String,
    opaque: String,
    pub user: Option<String>,
    /// Host and port as written, IPv6 literals in brackets.
    pub host: String,
    pub path: String,
    /// `Some("")` for a URL that ends in a bare `?`.
    pub query: Option<String>,
    pub fragment: Option<String>,
}

impl Url {
    pub fn parse(raw: &str) -> Option<Url> {
        if raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return None;
        }
        let (mut rest, fragment) = match raw.split_once('#') {
            Some((r, f)) => (r, Some(f)),
            None => (raw, None),
        };
        if !fragment.is_none_or(valid_escapes) {
            return None;
        }
        let mut url = Url {
            fragment: fragment.map(str::to_string),
            ..Url::default()
        };
        if rest.starts_with(':') {
            return None;
        }
        if let Some((scheme, after)) = split_scheme(rest) {
            url.scheme = scheme.to_ascii_lowercase();
            rest = after;
        }
        if rest.ends_with('?') && rest.matches('?').count() == 1 {
            url.query = Some(String::new());
            rest = &rest[..rest.len() - 1];
        } else if let Some((before, query)) = rest.split_once('?') {
            url.query = Some(query.to_string());
            rest = before;
        }
        if !rest.starts_with('/') {
            if !url.scheme.is_empty() {
                url.opaque = rest.to_string();
                return Some(url);
            }
            let first_segment = rest.split('/').next().unwrap_or_default();
            if first_segment.contains(':') {
                return None;
            }
        }
        if (!url.scheme.is_empty() || !rest.starts_with("///")) && rest.starts_with("//") {
            let after = &rest[2..];
            let (authority, path) = after.split_at(after.find('/').unwrap_or(after.len()));
            let host = match authority.rsplit_once('@') {
                Some((user, host)) => {
                    url.user = Some(user.to_string());
                    host
                }
                None => authority,
            };
            url.host = parse_host(host)?.to_string();
            rest = path;
        }
        if !valid_escapes(rest) {
            return None;
        }
        url.path = rest.to_string();
        Some(url)
    }

    /// The host without its port or IPv6 brackets.
    pub fn hostname(&self) -> &str {
        let host = split_host_port(&self.host).0;
        host.strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(host)
    }

    pub fn port(&self) -> &str {
        split_host_port(&self.host).1
    }

    fn addr(&self) -> String {
        let host = self.hostname();
        if host.is_empty() {
            return String::new();
        }
        let port = match self.port() {
            "" if self.scheme == "https" => "443".to_string(),
            "" => "80".to_string(),
            port => port
                .parse::<u16>()
                .map_or(port.to_string(), |n| n.to_string()),
        };
        join_host_port(&host.to_lowercase(), &port)
    }

    pub fn resolve(&self, reference: &Url) -> Url {
        let mut url = reference.clone();
        if reference.scheme.is_empty() {
            url.scheme = self.scheme.clone();
        }
        if !reference.scheme.is_empty() || !reference.host.is_empty() || reference.user.is_some() {
            url.path = resolve_path(&reference.path, "");
            return url;
        }
        if !reference.opaque.is_empty() {
            url.user = None;
            url.host.clear();
            url.path.clear();
            return url;
        }
        if reference.path.is_empty() && reference.query.is_none() {
            url.query = self.query.clone();
            if reference.fragment.is_none() {
                url.fragment = self.fragment.clone();
            }
        }
        url.host = self.host.clone();
        url.user = self.user.clone();
        url.path = resolve_path(&self.path, &reference.path);
        url
    }
}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::new();
        if !self.scheme.is_empty() {
            out.push_str(&self.scheme);
            out.push(':');
        }
        if !self.opaque.is_empty() {
            out.push_str(&self.opaque);
        } else {
            if (!self.scheme.is_empty() || !self.host.is_empty() || self.user.is_some())
                && (!self.host.is_empty() || !self.path.is_empty() || self.user.is_some())
            {
                out.push_str("//");
                if let Some(user) = &self.user {
                    out.push_str(user);
                    out.push('@');
                }
                out.push_str(&self.host);
            }
            let path = escape_path(&self.path);
            if !path.is_empty() && !path.starts_with('/') && !self.host.is_empty() {
                out.push('/');
            }
            if out.is_empty() && path.split('/').next().unwrap_or_default().contains(':') {
                out.push_str("./");
            }
            out.push_str(&path);
        }
        if let Some(query) = &self.query {
            out.push('?');
            out.push_str(query);
        }
        if let Some(fragment) = self.fragment.as_deref().filter(|f| !f.is_empty()) {
            out.push('#');
            out.push_str(&escape_path(fragment));
        }
        f.write_str(&out)
    }
}

fn split_scheme(raw: &str) -> Option<(&str, &str)> {
    for (i, c) in raw.bytes().enumerate() {
        match c {
            b'a'..=b'z' | b'A'..=b'Z' => {}
            b'0'..=b'9' | b'+' | b'-' | b'.' if i > 0 => {}
            b':' if i > 0 => return Some((&raw[..i], &raw[i + 1..])),
            _ => return None,
        }
    }
    None
}

fn parse_host(host: &str) -> Option<&str> {
    let port = if host.starts_with('[') {
        &host[host.rfind(']')? + 1..]
    } else {
        host.rfind(':').map_or("", |i| &host[i..])
    };
    let port_ok =
        port.is_empty() || (port.starts_with(':') && port[1..].bytes().all(|b| b.is_ascii_digit()));
    let chars_ok = host
        .bytes()
        .all(|b| b >= 0x80 || b.is_ascii_alphanumeric() || b"!$&'()*+,;=:[]<>\"-_.~%".contains(&b));
    (port_ok && chars_ok && valid_escapes(host)).then_some(host)
}

fn split_host_port(host: &str) -> (&str, &str) {
    match host.rfind(':') {
        Some(i) if host[i + 1..].bytes().all(|b| b.is_ascii_digit()) => {
            (&host[..i], &host[i + 1..])
        }
        _ => (host, ""),
    }
}

fn valid_escapes(s: &str) -> bool {
    let b = s.as_bytes();
    (0..b.len())
        .filter(|&i| b[i] == b'%')
        .all(|i| b.len() > i + 2 && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit())
}

fn escape_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@/%[]".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// RFC 3986 merge and dot-segment removal.
fn resolve_path(base: &str, reference: &str) -> String {
    let full = if reference.is_empty() {
        base.to_string()
    } else if !reference.starts_with('/') {
        format!(
            "{}{}",
            &base[..base.rfind('/').map_or(0, |i| i + 1)],
            reference
        )
    } else {
        reference.to_string()
    };
    if full.is_empty() {
        return String::new();
    }
    let mut out: Vec<&str> = Vec::new();
    let segments: Vec<&str> = full.split('/').collect();
    for segment in &segments {
        match *segment {
            "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    if matches!(segments.last(), Some(&".") | Some(&"..")) {
        out.push("");
    }
    let resolved = format!("/{}", out.join("/"));
    match resolved.strip_prefix("//") {
        Some(rest) => format!("/{rest}"),
        None => resolved,
    }
}

#[cfg(test)]
#[path = "http_tests.rs"]
pub(crate) mod tests;

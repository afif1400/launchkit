use super::{
    addr_from_url, is_local_url, is_private_ip, public_ips, tls_roots, trusted_for_tls, Client,
    Dial, Error, TrustSetting, Unreadable, Url,
};
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use ureq::unversioned::resolver::{DefaultResolver, Resolver};
use ureq::unversioned::transport::{time, ConnectionDetails, Connector, NextTimeout, Transport};

pub(crate) fn serve(respond: impl Fn(&str, &mut TcpStream) + Send + Sync + 'static) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let respond = Arc::new(respond);
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let respond = respond.clone();
            thread::spawn(move || {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && head.len() < 65536 {
                    match stream.read(&mut byte) {
                        Ok(1) if head.is_empty() && byte[0] == 0x16 => return,
                        Ok(1) => head.push(byte[0]),
                        _ => return,
                    }
                }
                let head = String::from_utf8_lossy(&head);
                let path = head.split(' ').nth(1).unwrap_or("/").to_string();
                respond(&path, &mut stream);
            });
        }
    });
    addr
}

pub(crate) fn reply(stream: &mut TcpStream, status: &str, headers: &str, body: &str) {
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

fn ok_server() -> SocketAddr {
    serve(|_, s| reply(s, "200 OK", "", "ok"))
}

fn redirect_server(location: String) -> SocketAddr {
    serve(move |_, s| reply(s, "302 Found", &format!("Location: {location}\r\n"), ""))
}

fn client(exempt: &[SocketAddr]) -> Client {
    let exempt: Vec<String> = exempt.iter().map(|a| a.to_string()).collect();
    Client::new(Duration::from_secs(2), &exempt)
}

fn body(client: &Client, url: &str) -> Result<(u16, String), Error> {
    let response = client.get(url)?;
    let status = response.status;
    let mut text = String::new();
    response.into_body().read_to_string(&mut text).unwrap();
    Ok((status, text))
}

fn refused(result: Result<(u16, String), Error>) -> String {
    match result {
        Err(Error::PrivateAddress(ip)) => ip.to_string(),
        other => panic!("want a private-address refusal, got {other:?}"),
    }
}

#[test]
fn private_address_rules() {
    let private = [
        "127.0.0.1",
        "::1",
        "10.0.0.1",
        "172.16.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "169.254.0.1",
        "fc00::1",
        "fe80::1",
        "0.0.0.0",
        "::",
        "224.0.0.1",
        "ff02::1",
        "0.0.0.1",
        "0.255.255.255",
        "100.64.0.1",
        "100.127.255.254",
        "::ffff:127.0.0.1",
        "::ffff:10.1.2.3",
        "::ffff:169.254.169.254",
    ];
    let public = [
        "8.8.8.8",
        "1.1.1.1",
        "2606:4700:4700::1111",
        "100.63.255.255",
        "100.128.0.0",
        "172.32.0.1",
        "::ffff:8.8.8.8",
        "::127.0.0.1",
    ];
    for ip in private {
        assert!(is_private_ip(ip.parse().unwrap()), "{ip} should be private");
    }
    for ip in public {
        assert!(!is_private_ip(ip.parse().unwrap()), "{ip} should be public");
    }
}

#[test]
fn nat64_addresses_are_judged_by_their_ipv4() {
    for (ip, want) in [
        ("64:ff9b::a00:1", true),
        ("64:ff9b::7f00:1", true),
        ("64:ff9b::a9fe:a9fe", true),
        ("64:ff9b::808:808", false),
    ] {
        assert_eq!(is_private_ip(ip.parse().unwrap()), want, "{ip}");
    }
}

#[test]
fn local_use_nat64_is_refused() {
    for (ip, want) in [
        ("64:ff9b:1::1", true),
        ("64:ff9b:1:ffff:ffff:ffff:808:808", true),
        ("64:ff9b:2::1", false),
    ] {
        assert_eq!(is_private_ip(ip.parse().unwrap()), want, "{ip}");
    }
}

#[test]
fn six_to_four_addresses_are_judged_by_their_ipv4() {
    for (ip, want) in [
        ("2002:a00:1::1", true),
        ("2002:7f00:1::", true),
        ("2002:c0a8:101::1", true),
        ("2002:808:808::1", false),
    ] {
        assert_eq!(is_private_ip(ip.parse().unwrap()), want, "{ip}");
    }
}

#[test]
fn site_local_ipv6_is_refused() {
    for (ip, want) in [
        ("fec0::1", true),
        ("feff:ffff::1", true),
        ("fe7f::1", false),
    ] {
        assert_eq!(is_private_ip(ip.parse().unwrap()), want, "{ip}");
    }
}

#[test]
fn a_host_with_one_public_address_keeps_only_that_address() {
    let ips: Vec<IpAddr> = ["fe80::a423:90ff:fe66:bcdb", "157.245.130.183", "127.0.0.1"]
        .iter()
        .map(|s| s.parse().unwrap())
        .collect();
    assert_eq!(
        public_ips(&ips).unwrap(),
        vec!["157.245.130.183".parse::<IpAddr>().unwrap()]
    );
    let private: Vec<IpAddr> = vec![
        "127.0.0.1".parse().unwrap(),
        "169.254.169.254".parse().unwrap(),
    ];
    assert_eq!(public_ips(&private), Err("127.0.0.1".parse().unwrap()));
}

#[test]
fn addr_from_url_fills_in_the_default_port() {
    for (raw, want) in [
        ("http://localhost:3000", "localhost:3000"),
        ("http://localhost:03000", "localhost:3000"),
        ("https://example.com", "example.com:443"),
        ("http://example.com", "example.com:80"),
        ("https://example.com:8443/some/path", "example.com:8443"),
        ("localhost:3000", "localhost:3000"),
        ("HTTP://LocalHost:3000", "localhost:3000"),
        ("http://[::1]:8080", "[::1]:8080"),
        ("", ""),
        ("http://", ""),
    ] {
        assert_eq!(addr_from_url(raw), want, "{raw}");
    }
}

#[test]
fn local_urls() {
    for raw in [
        "http://localhost:3000",
        "localhost:8080",
        "https://127.0.0.1",
        "http://127.0.0.2:4000",
        "http://[::1]:3000",
        "http://0.0.0.0",
        "myapp.test",
        "https://shop.ddev.site",
        "http://site.lndo.site",
        "http://app.localhost",
    ] {
        assert!(is_local_url(raw), "{raw} should be local");
    }
    for raw in [
        "https://example.com",
        "http://10.0.0.1",
        "",
        "http://",
        "example.com",
    ] {
        assert!(!is_local_url(raw), "{raw} should not be local");
    }
}

#[test]
fn refuses_a_loopback_site_nobody_configured() {
    let addr = ok_server();
    let err = client(&[]).get(&format!("http://{addr}/")).err().unwrap();
    assert_eq!(
        err.to_string(),
        "refusing to connect to private or loopback address: 127.0.0.1"
    );
}

#[test]
fn refuses_a_name_that_resolves_to_loopback() {
    let addr = ok_server();
    let url = format!("http://localhost:{}/", addr.port());
    assert!(matches!(
        client(&[]).get(&url),
        Err(Error::PrivateAddress(_))
    ));
    let exempt = Client::new(
        Duration::from_secs(2),
        &[format!("localhost:{}", addr.port())],
    );
    assert_eq!(body(&exempt, &url).unwrap(), (200, "ok".to_string()));
}

#[test]
fn reaches_the_configured_local_site() {
    let addr = ok_server();
    assert_eq!(
        body(&client(&[addr]), &format!("http://{addr}/")).unwrap(),
        (200, "ok".to_string())
    );
}

#[test]
fn a_configured_local_site_does_not_unlock_other_local_ports() {
    let configured = ok_server();
    let internal = serve(|_, s| reply(s, "200 OK", "", "secret"));
    assert_eq!(
        refused(body(&client(&[configured]), &format!("http://{internal}/"))),
        "127.0.0.1"
    );
}

#[test]
fn a_redirect_from_the_configured_site_to_another_local_port_is_refused() {
    let internal = serve(|_, s| reply(s, "200 OK", "", "secret"));
    let configured = redirect_server(format!("http://{internal}/"));
    assert_eq!(
        refused(body(
            &client(&[configured]),
            &format!("http://{configured}/")
        )),
        "127.0.0.1"
    );
}

#[test]
fn a_redirect_chain_that_left_the_local_site_cannot_come_back_to_it() {
    let local = ok_server();
    let elsewhere = ok_server();
    let client = client(&[local]);
    let home = format!("http://{local}/");
    assert_eq!(
        body(&client.for_hop(&home).for_hop(&home), &home).unwrap(),
        (200, "ok".to_string())
    );
    let returned = client
        .for_hop(&home)
        .for_hop(&format!("http://{elsewhere}/"))
        .for_hop(&home);
    assert_eq!(refused(body(&returned, &home)), "127.0.0.1");
}

#[test]
fn a_redirect_within_the_configured_site_is_followed() {
    let addr = serve(|path, s| match path {
        "/start" => reply(s, "301 Moved Permanently", "Location: /end\r\n", ""),
        _ => reply(s, "200 OK", "", path),
    });
    assert_eq!(
        body(&client(&[addr]), &format!("http://{addr}/start")).unwrap(),
        (200, "/end".to_string())
    );
}

#[test]
fn a_redirect_to_the_metadata_address_is_refused() {
    let configured = redirect_server("http://169.254.169.254/latest/meta-data/".into());
    assert_eq!(
        refused(body(
            &client(&[configured]),
            &format!("http://{configured}/")
        )),
        "169.254.169.254"
    );
}

#[test]
fn a_redirect_to_ipv6_loopback_is_refused() {
    let configured = redirect_server("http://[::1]:9/".into());
    assert_eq!(
        refused(body(
            &client(&[configured]),
            &format!("http://{configured}/")
        )),
        "::1"
    );
}

#[test]
fn follows_nine_redirects_and_refuses_the_tenth() {
    let addr = serve(|path, s| {
        let n: u32 = path.trim_start_matches('/').parse().unwrap_or(0);
        if n == 0 {
            reply(s, "200 OK", "", "landed");
        } else {
            reply(s, "302 Found", &format!("Location: /{}\r\n", n - 1), "");
        }
    });
    let client = client(&[addr]);
    assert_eq!(
        body(&client, &format!("http://{addr}/9")).unwrap(),
        (200, "landed".to_string())
    );
    assert_eq!(
        body(&client, &format!("http://{addr}/10"))
            .unwrap_err()
            .to_string(),
        "too many redirects"
    );
}

#[test]
fn a_redirect_loop_ends_in_an_error() {
    let addr = serve(|_, s| reply(s, "302 Found", "Location: /\r\n", ""));
    let start = Instant::now();
    assert!(matches!(
        body(&client(&[addr]), &format!("http://{addr}/")),
        Err(Error::Request(_))
    ));
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn never_follows_a_redirect_off_http() {
    for location in [
        "file:///etc/passwd",
        "ftp://example.com/",
        "gopher://127.0.0.1:70/",
    ] {
        let addr = redirect_server(location.into());
        assert!(
            matches!(
                body(&client(&[addr]), &format!("http://{addr}/")),
                Err(Error::Request(_))
            ),
            "{location} was followed"
        );
    }
    assert!(matches!(
        client(&[]).get("file:///etc/passwd"),
        Err(Error::Request(_))
    ));
}

#[test]
fn a_proxy_scheme_cannot_reach_a_port_the_exemption_does_not_name() {
    let redirect = redirect_server("socks5://127.0.0.1/".into());
    let client = Client::new(
        Duration::from_secs(2),
        &["127.0.0.1:80".into(), redirect.to_string()],
    );
    for url in [
        "socks5://127.0.0.1/".to_string(),
        format!("http://{redirect}/"),
    ] {
        assert_eq!(
            client.get(&url).err().map(|e| e.to_string()).as_deref(),
            Some("bad uri: unsupported protocol scheme: socks5://127.0.0.1/"),
            "{url}"
        );
    }
}

#[test]
fn redirects_resolve_against_the_request_and_need_a_location() {
    let addr = serve(|path, s| match path {
        "/a/b?x=1" => reply(s, "302 Found", "Location: ?y=2\r\n", ""),
        "/none" => reply(s, "302 Found", "", ""),
        "/empty" => reply(s, "302 Found", "Location: \r\n", ""),
        "/choices" => reply(s, "300 Multiple Choices", "Location: /landed\r\n", ""),
        "/endless" => {
            let _ = write!(
                s,
                "HTTP/1.1 302 Found\r\nLocation: /landed\r\nConnection: close\r\n\r\n"
            );
            while s.write_all(&[b'x'; 1 << 16]).is_ok() {}
        }
        other => reply(s, "200 OK", "", other),
    });
    let client = client(&[addr]);
    let get = |path: &str| body(&client, &format!("http://{addr}{path}")).unwrap();
    assert_eq!(get("/a/b?x=1"), (200, "/a/b?y=2".to_string()));
    assert_eq!(get("/none"), (302, String::new()));
    assert_eq!(get("/empty"), (302, String::new()));
    assert_eq!(get("/choices"), (300, String::new()));
    let start = Instant::now();
    assert_eq!(get("/endless"), (200, "/landed".to_string()));
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[test]
fn one_deadline_covers_every_redirect_hop() {
    let addr = serve(|path, s| {
        thread::sleep(Duration::from_millis(400));
        let n: u32 = path.trim_start_matches('/').parse().unwrap_or(0);
        reply(s, "302 Found", &format!("Location: /{}\r\n", n + 1), "");
    });
    let client = Client::new(Duration::from_secs(1), &[addr.to_string()]);
    let start = Instant::now();
    assert_eq!(
        client
            .get(&format!("http://{addr}/0"))
            .err()
            .map(|e| e.to_string())
            .as_deref(),
        Some("timeout: global")
    );
    let elapsed = start.elapsed();
    assert!(elapsed < Duration::from_millis(1600), "took {elapsed:?}");
}

/// Dials `addrs` in order, and returns the error text if none answered.
fn dial(dial: &Dial, addrs: &[SocketAddr], after: Duration) -> Option<String> {
    let uri = format!("http://{}/", addrs[0]).parse().unwrap();
    let config = ureq::Agent::config_builder().build();
    let resolver = DefaultResolver::default();
    let mut resolved = resolver.empty();
    addrs.iter().for_each(|addr| resolved.push(*addr));
    let details = ConnectionDetails {
        uri: &uri,
        addrs: resolved,
        config: &config,
        request_level: false,
        resolver: &resolver,
        now: time::Instant::now(),
        timeout: NextTimeout {
            after: after.into(),
            ..NextTimeout::default()
        },
        current_time: Arc::new(time::Instant::now),
        run_connector: Arc::new(
            |_: &ConnectionDetails| -> Result<Box<dyn Transport>, ureq::Error> { unreachable!() },
        ),
        register_shutdown: Arc::new(|_| Ok(())),
    };
    dial.connect(&details, None).err().map(|e| e.to_string())
}

fn dialed(listener: &TcpListener) -> bool {
    listener.set_nonblocking(true).unwrap();
    listener.accept().is_ok()
}

#[test]
fn no_connection_starts_once_the_deadline_has_passed() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    assert_eq!(
        dial(&Dial::default(), &[addr], Duration::ZERO).as_deref(),
        Some("timeout: global")
    );
    assert!(!dialed(&listener));
}

#[test]
fn an_address_that_answered_is_dialed_first_from_then_on() {
    let live = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead = TcpListener::bind("127.0.0.1:0").unwrap();
    let addrs = [dead.local_addr().unwrap(), live.local_addr().unwrap()];
    drop(dead);
    let client = Dial::default();
    assert_eq!(dial(&client, &addrs, Duration::from_secs(10)), None);
    assert!(dialed(&live));
    let dead = TcpListener::bind(addrs[0]).unwrap();
    assert_eq!(dial(&client, &addrs, Duration::from_secs(10)), None);
    assert!(dialed(&live) && !dialed(&dead));
}

#[test]
#[cfg_attr(not(unix), ignore = "Unix signals only")]
fn a_cancelled_scan_opens_no_new_connection() {
    #[cfg(unix)]
    {
        use std::sync::atomic::{AtomicUsize, Ordering};
        if std::env::var_os("LAUNCHKIT_TEST_IN_CHILD").is_some() {
            let hits = Arc::new(AtomicUsize::new(0));
            let counted = hits.clone();
            let addr = serve(move |_, s| {
                counted.fetch_add(1, Ordering::SeqCst);
                reply(s, "200 OK", "", "ok");
            });
            super::cancel::watch();
            unsafe { libc::raise(libc::SIGINT) };
            assert_eq!(
                client(&[addr])
                    .get(&format!("http://{addr}/"))
                    .err()
                    .map(|e| e.to_string())
                    .as_deref(),
                Some("io: scan cancelled")
            );
            assert_eq!(hits.load(Ordering::SeqCst), 0);
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "engine::http::tests::a_cancelled_scan_opens_no_new_connection",
            ])
            .env("LAUNCHKIT_TEST_IN_CHILD", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}

#[test]
fn the_body_stops_at_the_response_cap() {
    let addr = serve(|_, s| {
        let _ = write!(s, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
        for _ in 0..96 {
            if s.write_all(&[b'a'; 1 << 16]).is_err() {
                return;
            }
        }
    });
    let mut body = Vec::new();
    client(&[addr])
        .get(&format!("http://{addr}/"))
        .unwrap()
        .into_body()
        .read_to_end(&mut body)
        .unwrap();
    assert_eq!(body.len(), 5 << 20);
}

#[test]
fn a_gzip_body_is_decoded_and_capped() {
    use flate2::{write::GzEncoder, Compression};
    let addr = serve(|path, s| {
        let (name, encoding) = path[1..].split_once('/').unwrap_or_default();
        let plain = if name == "page" {
            b"<title>Home</title>".to_vec()
        } else {
            vec![0; 6 << 20]
        };
        let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
        gzip.write_all(&plain).unwrap();
        let gzip = gzip.finish().unwrap();
        let _ = write!(
            s,
            "HTTP/1.1 200 OK\r\nContent-Encoding: {encoding}\r\nContent-Length: {}\r\n\r\n",
            gzip.len()
        );
        let _ = s.write_all(&gzip);
    });
    let client = client(&[addr]);
    for encoding in ["gzip", "GZip"] {
        assert_eq!(
            body(&client, &format!("http://{addr}/page/{encoding}")).unwrap(),
            (200, "<title>Home</title>".to_string()),
            "{encoding}"
        );
        let mut zeros = Vec::new();
        client
            .get(&format!("http://{addr}/zeros/{encoding}"))
            .unwrap()
            .into_body()
            .read_to_end(&mut zeros)
            .unwrap();
        assert_eq!(zeros.len(), 5 << 20, "{encoding}");
    }
}

#[test]
fn without_redirects_returns_the_redirect_itself() {
    let addr = redirect_server("/elsewhere".into());
    let response = client(&[addr])
        .without_redirects()
        .get(&format!("http://{addr}/"))
        .unwrap();
    assert_eq!(response.status, 302);
    assert_eq!(response.header("location"), "/elsewhere");
}

#[test]
fn the_timeout_covers_a_body_that_never_finishes() {
    let addr = serve(|_, s| {
        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: 100000\r\n\r\n");
        for _ in 0..100 {
            if s.write_all(b"x").is_err() {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
    });
    let client = Client::new(Duration::from_secs(1), &[addr.to_string()]);
    let start = Instant::now();
    let response = client.get(&format!("http://{addr}/")).unwrap();
    let mut sink = Vec::new();
    assert!(response.into_body().read_to_end(&mut sink).is_err());
    let elapsed = start.elapsed();
    assert!(elapsed < Duration::from_millis(1600), "took {elapsed:?}");
}

#[test]
fn the_timeout_covers_a_server_that_never_answers() {
    let addr = serve(|_, _| thread::sleep(Duration::from_secs(5)));
    let client = Client::new(Duration::from_secs(1), &[addr.to_string()]);
    let start = Instant::now();
    assert!(matches!(
        client.get(&format!("http://{addr}/")),
        Err(Error::Timeout(_))
    ));
    let elapsed = start.elapsed();
    assert!(elapsed < Duration::from_millis(1600), "took {elapsed:?}");
}

#[test]
fn large_headers_are_read_and_endless_headers_are_refused() {
    let addr = serve(|path, s| {
        let size = if path == "/large" {
            1000 << 10
        } else {
            64 << 20
        };
        let _ = write!(s, "HTTP/1.1 200 OK\r\nX-Big: ");
        let chunk = vec![b'a'; 1 << 16];
        for _ in 0..size / chunk.len() {
            if s.write_all(&chunk).is_err() {
                return;
            }
        }
        let _ = write!(s, "\r\nContent-Length: 2\r\n\r\nok");
    });
    let client = client(&[addr]);
    assert_eq!(
        body(&client, &format!("http://{addr}/large")).unwrap(),
        (200, "ok".to_string())
    );
    assert!(matches!(
        body(&client, &format!("http://{addr}/endless")),
        Err(Error::Request(_))
    ));
}

#[test]
fn a_response_with_more_than_128_headers_is_refused() {
    let addr = serve(|path, s| {
        let count: usize = path[1..].parse().unwrap();
        let headers: String = (0..count).map(|i| format!("X-{i}: v\r\n")).collect();
        reply(s, "200 OK", &headers, "ok");
    });
    let client = client(&[addr]);
    assert_eq!(
        body(&client, &format!("http://{addr}/126")).unwrap(),
        (200, "ok".to_string())
    );
    assert_eq!(
        body(&client, &format!("http://{addr}/127"))
            .err()
            .map(|e| e.to_string())
            .as_deref(),
        Some("protocol: http parse resulted in too many headers")
    );
}

#[test]
fn never_uses_a_proxy() {
    assert!(client(&[]).agent.config().proxy().is_none());
}

#[test]
fn urls_resolve_like_rfc_3986() {
    let base = Url::parse("http://a/b/c/d;p?q").unwrap();
    for (reference, want) in [
        ("g", "http://a/b/c/g"),
        ("./g", "http://a/b/c/g"),
        ("g/", "http://a/b/c/g/"),
        ("/g", "http://a/g"),
        ("//g", "http://g"),
        ("?y", "http://a/b/c/d;p?y"),
        ("g?y", "http://a/b/c/g?y"),
        ("#s", "http://a/b/c/d;p?q#s"),
        ("", "http://a/b/c/d;p?q"),
        (".", "http://a/b/c/"),
        ("..", "http://a/b/"),
        ("../g", "http://a/b/g"),
        ("../../../g", "http://a/g"),
        ("/./g", "http://a/g"),
        ("g;x=1/../y", "http://a/b/c/y"),
        ("https://other.example/x/../y", "https://other.example/y"),
        ("/a b", "http://a/a%20b"),
    ] {
        let resolved = base.resolve(&Url::parse(reference).unwrap());
        assert_eq!(resolved.to_string(), want, "{reference}");
    }
}

#[test]
fn url_parsing() {
    let url = Url::parse("HTTPS://user:pw@Example.com:8443/p?q#f").unwrap();
    assert_eq!(
        (
            url.scheme.as_str(),
            url.user.as_deref(),
            url.hostname(),
            url.port(),
            url.path.as_str()
        ),
        ("https", Some("user:pw"), "Example.com", "8443", "/p")
    );
    assert_eq!(Url::parse("http://[::1]:80/").unwrap().hostname(), "::1");
    for bad in [
        ":nope",
        "http://a b/",
        "http://host:port/",
        "http://x/%zz",
        "1:2",
        "http://x/\n",
    ] {
        assert_eq!(Url::parse(bad), None, "{bad}");
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn new_ca(
    name: &str,
    parent: Option<&rcgen::Issuer<'static, rcgen::KeyPair>>,
) -> (rcgen::Certificate, rcgen::Issuer<'static, rcgen::KeyPair>) {
    let mut params = rcgen::CertificateParams::new(Vec::new()).unwrap();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, name);
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = match parent {
        Some(parent) => params.signed_by(&key, parent),
        None => params.self_signed(&key),
    }
    .unwrap();
    (cert, rcgen::Issuer::new(params, key))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn serve_without_chain(cert: &rcgen::Certificate, key: &rcgen::KeyPair) -> SocketAddr {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = Arc::new(
        rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into()),
            )
            .unwrap(),
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let config = config.clone();
            thread::spawn(move || {
                let conn = rustls::ServerConnection::new(config).unwrap();
                let mut tls = rustls::StreamOwned::new(conn, stream);
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if tls.read(&mut byte).unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                let _ = tls.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                );
            });
        }
    });
    addr
}

#[test]
#[cfg(target_os = "linux")]
fn a_certificate_from_a_ca_the_system_trusts_is_accepted() {
    if let Some(addr) = std::env::var_os("LAUNCHKIT_TEST_TLS_ADDR") {
        let addr = addr.into_string().unwrap();
        let client = Client::new(Duration::from_secs(5), std::slice::from_ref(&addr));
        let outcome = match body(&client, &format!("https://{addr}/")) {
            Ok((status, text)) => format!("{status} {text}"),
            Err(e) => e.to_string(),
        };
        assert_eq!(outcome, std::env::var("LAUNCHKIT_TEST_EXPECT").unwrap());
        return;
    }
    let (ca, issuer) = new_ca("Local site CA", None);
    let (other_ca, _) = new_ca("Some other CA", None);
    let server_key = rcgen::KeyPair::generate().unwrap();
    let server_cert = rcgen::CertificateParams::new(vec!["127.0.0.1".into()])
        .unwrap()
        .signed_by(&server_key, &issuer)
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let trusted = dir.path().join("trusted.pem");
    let other = dir.path().join("other.pem");
    std::fs::write(&trusted, ca.pem()).unwrap();
    std::fs::write(&other, other_ca.pem()).unwrap();
    let addr = serve_without_chain(&server_cert, &server_key);

    for (ca_file, expect) in [
        (&trusted, "200 ok"),
        (&other, "io: invalid peer certificate: UnknownIssuer"),
    ] {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "engine::http::tests::a_certificate_from_a_ca_the_system_trusts_is_accepted",
            ])
            .env("LAUNCHKIT_TEST_TLS_ADDR", addr.to_string())
            .env("LAUNCHKIT_TEST_EXPECT", expect)
            .env("SSL_CERT_FILE", ca_file)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn a_certificate_cannot_make_the_client_fetch_its_issuer_or_revocation() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let recorder = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", recorder.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let counted = hits.clone();
    thread::spawn(move || {
        for _ in recorder.incoming() {
            counted.fetch_add(1, Ordering::SeqCst);
        }
    });

    let der = |tag: u8, body: &[u8]| [&[tag, u8::try_from(body.len()).unwrap()], body].concat();
    let access = |method: u8, url: String| {
        let oid = der(0x06, &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x30, method]);
        der(0x30, &[oid, der(0x86, url.as_bytes())].concat())
    };
    let ca_issuers = access(2, format!("{base}/issuer.cer"));
    let ocsp = access(1, format!("{base}/ocsp"));
    let authority_info_access = der(0x30, &[ca_issuers, ocsp].concat());

    let (_, root) = new_ca("Unknown root CA", None);
    let (_, intermediate) = new_ca("Missing intermediate CA", Some(&root));
    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let mut leaf = rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).unwrap();
    leaf.custom_extensions
        .push(rcgen::CustomExtension::from_oid_content(
            &[1, 3, 6, 1, 5, 5, 7, 1, 1],
            authority_info_access,
        ));
    leaf.crl_distribution_points = vec![rcgen::CrlDistributionPoint {
        uris: vec![format!("{base}/crl")],
    }];
    let leaf = leaf.signed_by(&leaf_key, &intermediate).unwrap();
    let addr = serve_without_chain(&leaf, &leaf_key);

    let outcome = body(&client(&[addr]), &format!("https://{addr}/"));
    assert_eq!(
        outcome.unwrap_err().to_string(),
        "io: invalid peer certificate: UnknownIssuer"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn a_self_signed_certificate_is_refused() {
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec!["127.0.0.1".into()])
        .unwrap()
        .self_signed(&key)
        .unwrap();
    let addr = serve_without_chain(&cert, &key);
    let outcome = body(&client(&[addr]), &format!("https://{addr}/"));
    assert!(
        matches!(&outcome, Err(Error::Certificate(_))),
        "{outcome:?}"
    );
    assert_eq!(
        outcome.unwrap_err().to_string(),
        "io: invalid peer certificate: UnknownIssuer"
    );
}

const SSL_OID: &str = "1.2.840.113635.100.1.3";
const BASIC_X509_OID: &str = "1.2.840.113635.100.1.2";

fn entry(name: Option<&str>, oid: Option<&str>, result: Option<i64>) -> TrustSetting {
    TrustSetting {
        policy_name: name.map(str::to_owned),
        policy_oid: oid.map(str::to_owned),
        result,
        constrained: false,
    }
}

fn constrained(setting: TrustSetting) -> TrustSetting {
    TrustSetting {
        constrained: true,
        ..setting
    }
}

#[test]
fn macos_trust_settings_make_a_tls_root_only_when_every_entry_is_clean_tls_trust() {
    let ssl_root = entry(Some("sslServer"), None, Some(1));
    let any_root = entry(None, None, Some(1));
    for (name, entries, expect) in [
        ("empty array", vec![], true),
        ("sslServer TrustRoot", vec![ssl_root.clone()], true),
        (
            "sslServer TrustAsRoot",
            vec![entry(Some("sslServer"), None, Some(2))],
            true,
        ),
        (
            "sslServer no result",
            vec![entry(Some("sslServer"), None, None)],
            true,
        ),
        ("no policy TrustRoot", vec![any_root.clone()], true),
        (
            "sslServer by OID only",
            vec![entry(None, Some(SSL_OID), Some(1))],
            true,
        ),
        (
            "sslServer by name and OID",
            vec![entry(Some("sslServer"), Some(SSL_OID), Some(1))],
            true,
        ),
        (
            "two clean entries",
            vec![ssl_root.clone(), any_root.clone()],
            true,
        ),
        (
            "Basic X.509 OID without name, then TrustRoot",
            vec![entry(None, Some(BASIC_X509_OID), Some(1)), any_root.clone()],
            false,
        ),
        (
            "host-scoped Deny, then TrustRoot",
            vec![
                constrained(entry(Some("sslServer"), None, Some(3))),
                any_root.clone(),
            ],
            false,
        ),
        (
            "Unspecified, then TrustRoot",
            vec![entry(None, None, Some(4)), ssl_root.clone()],
            false,
        ),
        (
            "sslServer name with another OID",
            vec![entry(Some("sslServer"), Some(BASIC_X509_OID), Some(1))],
            false,
        ),
        (
            "sslServer TrustRoot for one host",
            vec![constrained(ssl_root.clone())],
            false,
        ),
        (
            "EAP-only",
            vec![entry(Some("eapServer"), None, Some(1))],
            false,
        ),
        (
            "sslServer Deny",
            vec![entry(Some("sslServer"), None, Some(3))],
            false,
        ),
        (
            "sslServer Unspecified",
            vec![entry(Some("sslServer"), None, Some(4))],
            false,
        ),
        (
            "sslServer Invalid",
            vec![entry(Some("sslServer"), None, Some(0))],
            false,
        ),
        (
            "clean entry, then EAP",
            vec![ssl_root, entry(Some("eapServer"), None, Some(1))],
            false,
        ),
    ] {
        assert_eq!(trusted_for_tls(&entries, true), expect, "{name}");
    }
}

#[test]
fn macos_trust_root_anchors_only_a_self_issued_certificate() {
    for (name, entries, expect) in [
        ("empty array", vec![], false),
        ("TrustRoot", vec![entry(None, None, Some(1))], false),
        (
            "no result",
            vec![entry(Some("sslServer"), None, None)],
            false,
        ),
        (
            "TrustAsRoot",
            vec![entry(Some("sslServer"), None, Some(2))],
            true,
        ),
        (
            "TrustAsRoot, then TrustRoot",
            vec![entry(None, None, Some(2)), entry(None, None, Some(1))],
            false,
        ),
    ] {
        assert_eq!(trusted_for_tls(&entries, false), expect, "{name}");
    }
}

#[test]
fn macos_user_trust_settings_override_admin_and_system() {
    let eap_only = Ok(vec![entry(Some("eapServer"), None, Some(1))]);
    let deny = Ok(vec![entry(Some("sslServer"), None, Some(3))]);
    let always = Ok(vec![]);
    let user = vec![
        (b"user EAP-only".to_vec(), true, eap_only.clone()),
        (b"user deny".to_vec(), true, deny),
        (b"user unreadable".to_vec(), true, Err(Unreadable)),
    ];
    let admin = vec![(b"admin trusted".to_vec(), true, always.clone())];
    let system = vec![
        (b"user EAP-only".to_vec(), true, always.clone()),
        (b"user deny".to_vec(), true, always.clone()),
        (b"user unreadable".to_vec(), true, always.clone()),
        (b"admin trusted".to_vec(), true, eap_only),
        (b"system only".to_vec(), true, always),
    ];
    assert_eq!(
        tls_roots(user, admin, system),
        vec![b"admin trusted".to_vec(), b"system only".to_vec()]
    );
}

#[test]
#[cfg(target_os = "macos")]
fn macos_system_roots_load() {
    assert!(!super::os_roots().is_empty());
}

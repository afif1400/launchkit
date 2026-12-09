use super::{answers, message, parse, question, servers_in, txt, txt_from, Error, SERVER_ENV};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, UdpSocket};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(2);

/// A reply to `query` with `rcode`, the truncation bit when `truncated`,
/// and one TXT answer per entry, each entry its character-strings.
fn reply(query: &[u8], rcode: u8, truncated: bool, answers: &[&[&[u8]]]) -> Vec<u8> {
    let question_end = 12 + query[12..].iter().position(|&b| b == 0).unwrap() + 5;
    let mut r = query[..2].to_vec();
    r.push(0x81 | if truncated { 0x02 } else { 0 });
    r.push(0x80 | rcode);
    r.extend_from_slice(&[0, 1, 0, answers.len() as u8, 0, 0, 0, 0]);
    r.extend_from_slice(&query[12..question_end]);
    for strings in answers {
        let data: Vec<u8> = strings
            .iter()
            .flat_map(|s| [&[s.len() as u8][..], s].concat())
            .collect();
        r.extend_from_slice(&[0xc0, 12, 0, 16, 0, 1, 0, 0, 0, 60]);
        r.extend_from_slice(&(data.len() as u16).to_be_bytes());
        r.extend_from_slice(&data);
    }
    r
}

/// The name a query asks about, as dotted text.
fn asked_name(query: &[u8]) -> String {
    let mut labels = Vec::new();
    let mut at = 12;
    while query[at] != 0 {
        let len = query[at] as usize;
        labels.push(String::from_utf8_lossy(&query[at + 1..at + 1 + len]).into_owned());
        at += 1 + len;
    }
    labels.join(".")
}

type Asked = Arc<Mutex<Vec<String>>>;

/// A UDP server on 127.0.0.1 that sends what `respond` returns for each
/// query, in order, and records each name asked.
fn serve_udp(respond: impl Fn(&[u8]) -> Vec<Vec<u8>> + Send + 'static) -> (SocketAddr, Asked) {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = socket.local_addr().unwrap();
    let asked = Asked::default();
    let log = asked.clone();
    thread::spawn(move || {
        let mut buf = [0; 512];
        while let Ok((n, from)) = socket.recv_from(&mut buf) {
            log.lock().unwrap().push(asked_name(&buf[..n]));
            for datagram in respond(&buf[..n]) {
                let _ = socket.send_to(&datagram, from);
            }
        }
    });
    (addr, asked)
}

fn answered(records: &'static [&'static [&'static [u8]]]) -> SocketAddr {
    serve_udp(move |q| vec![reply(q, 0, false, records)]).0
}

#[test]
fn joins_each_records_strings() {
    let server = answered(&[&[b"v=spf1 ", b"include:_spf.mail.test -all"], &[b"other"]]);
    assert_eq!(
        txt_from(&[server], "mail.test", WAIT),
        Ok(vec![
            b"v=spf1 include:_spf.mail.test -all".to_vec(),
            b"other".to_vec()
        ])
    );
}

#[test]
fn a_missing_name_and_a_name_without_txt_records_are_not_found() {
    let nxdomain = serve_udp(|q| vec![reply(q, 3, false, &[])]).0;
    assert_eq!(
        txt_from(&[nxdomain], "none.test", WAIT),
        Err(Error::NotFound)
    );
    let nodata = answered(&[]);
    assert_eq!(
        txt_from(&[nodata], "empty.test", WAIT),
        Err(Error::NotFound)
    );
}

#[test]
fn a_server_failure_names_the_server() {
    let server = serve_udp(|q| vec![reply(q, 2, false, &[])]).0;
    assert_eq!(
        txt_from(&[server], "_dmarc.mail.test", WAIT),
        Err(Error::Failed(format!(
            "lookup _dmarc.mail.test on {server}: server misbehaving"
        )))
    );
}

#[test]
fn a_server_that_never_answers_costs_one_timeout() {
    let (server, asked) = serve_udp(|_| Vec::new());
    let start = Instant::now();
    let got = txt_from(&[server], "slow.test", Duration::from_millis(300));
    let took = start.elapsed();
    assert_eq!(
        got,
        Err(Error::Failed(format!(
            "lookup slow.test on {server}: i/o timeout"
        )))
    );
    assert!(took < Duration::from_secs(1), "took {took:?}");
    assert_eq!(*asked.lock().unwrap(), ["slow.test"]);
}

#[test]
fn replies_to_another_query_are_ignored() {
    let server = serve_udp(|q| {
        let mut stale = reply(q, 0, false, &[&[b"stale"]]);
        stale[0] ^= 0xff;
        let mut other = reply(q, 0, false, &[&[b"other"]]);
        other[13] ^= 0x01;
        vec![stale, other, reply(q, 0, false, &[&[b"v=spf1 -all"]])]
    })
    .0;
    assert_eq!(
        txt_from(&[server], "mail.test", WAIT),
        Ok(vec![b"v=spf1 -all".to_vec()])
    );
}

#[test]
fn a_truncated_answer_is_asked_again_over_tcp() {
    let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = udp.local_addr().unwrap();
    let tcp = TcpListener::bind(addr).unwrap();
    let long: &'static [u8] = Box::leak(vec![b'x'; 255].into_boxed_slice());
    let strings: &'static [&'static [u8]] = Box::leak(vec![long; 8].into_boxed_slice());
    thread::spawn(move || {
        let mut buf = [0; 512];
        let (n, from) = udp.recv_from(&mut buf).unwrap();
        udp.send_to(&reply(&buf[..n], 0, true, &[]), from).unwrap();
    });
    thread::spawn(move || {
        let (mut stream, _) = tcp.accept().unwrap();
        let mut len = [0; 2];
        stream.read_exact(&mut len).unwrap();
        let mut query = vec![0; u16::from_be_bytes(len).into()];
        stream.read_exact(&mut query).unwrap();
        let answer = reply(&query, 0, false, &[strings]);
        stream
            .write_all(&(answer.len() as u16).to_be_bytes())
            .unwrap();
        stream.write_all(&answer).unwrap();
    });
    assert_eq!(
        txt_from(&[addr], "big.test", WAIT),
        Ok(vec![vec![b'x'; 2040]])
    );
}

#[test]
fn a_tcp_answer_that_trickles_in_stops_at_the_deadline() {
    let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = udp.local_addr().unwrap();
    let tcp = TcpListener::bind(addr).unwrap();
    thread::spawn(move || {
        let mut buf = [0; 512];
        let (n, from) = udp.recv_from(&mut buf).unwrap();
        udp.send_to(&reply(&buf[..n], 0, true, &[]), from).unwrap();
    });
    thread::spawn(move || {
        let (mut stream, _) = tcp.accept().unwrap();
        let _ = stream.write_all(&[0xff, 0xff]);
        while stream.write_all(b"x").is_ok() {
            thread::sleep(Duration::from_millis(20));
        }
    });
    let start = Instant::now();
    let got = txt_from(&[addr], "drip.test", Duration::from_millis(400));
    assert_eq!(
        got,
        Err(Error::Failed(format!(
            "lookup drip.test on {addr}: i/o timeout"
        )))
    );
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn a_reply_that_runs_past_its_end_is_a_failure() {
    let server = serve_udp(|q| {
        let mut r = reply(q, 0, false, &[&[b"v=spf1 -all"]]);
        r.truncate(r.len() - 3);
        vec![r]
    })
    .0;
    assert_eq!(
        txt_from(&[server], "cut.test", WAIT),
        Err(Error::Failed(format!(
            "lookup cut.test on {server}: cannot unmarshal DNS message"
        )))
    );
}

#[test]
fn the_next_server_is_asked_when_one_fails() {
    let failing = serve_udp(|q| vec![reply(q, 5, false, &[])]).0;
    let working = answered(&[&[b"v=DMARC1; p=none"]]);
    assert_eq!(
        txt_from(&[failing, working], "_dmarc.mail.test", WAIT),
        Ok(vec![b"v=DMARC1; p=none".to_vec()])
    );
}

/// Known difference dns-names-are-absolute in tests/parity/known_differences.json.
#[test]
fn asks_only_the_name_itself() {
    let (server, asked) = serve_udp(|q| vec![reply(q, 3, false, &[])]);
    assert_eq!(
        txt_from(&[server], "mail.test.", WAIT),
        Err(Error::NotFound)
    );
    assert_eq!(*asked.lock().unwrap(), ["mail.test"]);
}

#[test]
fn names_a_query_cannot_carry_are_absent_without_asking() {
    let (server, asked) = serve_udp(|q| vec![reply(q, 0, false, &[&[b"x"]])]);
    let long_label = format!("{}.test", "a".repeat(64));
    let long_name = format!("{}test", "abcdefghi.".repeat(25));
    for name in [
        "",
        "a b.test",
        "-x.test",
        "x-.test",
        "a..test",
        "123.456",
        "caf\u{e9}.test",
        &long_label,
        &long_name,
    ] {
        assert_eq!(
            txt_from(&[server], name, WAIT),
            Err(Error::NotFound),
            "{name:?}"
        );
    }
    assert!(asked.lock().unwrap().is_empty());
    assert_eq!(
        txt_from(&[server], "_dmarc.a-b.test", WAIT),
        Ok(vec![b"x".to_vec()])
    );
}

#[test]
fn the_servers_of_a_resolv_conf() {
    let conf = "# generated\nsearch corp.test\nnameserver 10.0.0.2\nnameserver fd00::53\n\
                nameserver fe80::1%en0\nnameserver   192.0.2.9  # third\nnameserver 192.0.2.10\n";
    assert_eq!(
        servers_in(conf),
        ["10.0.0.2:53", "[fd00::53]:53", "192.0.2.9:53"].map(|s| s.parse::<SocketAddr>().unwrap())
    );
    assert_eq!(
        servers_in("search corp.test\n"),
        ["127.0.0.1:53", "[::1]:53"].map(|s| s.parse::<SocketAddr>().unwrap())
    );
}

/// The only test that sets the variable, so no other test sees it.
#[test]
fn the_server_variable_replaces_the_system_servers() {
    let server = answered(&[&[b"v=spf1 -all"]]);
    unsafe { std::env::set_var(SERVER_ENV, server.to_string()) };
    let found = txt("mail.test");
    unsafe { std::env::set_var(SERVER_ENV, "fixture") };
    let invalid = txt("mail.test");
    unsafe { std::env::remove_var(SERVER_ENV) };
    assert_eq!(found, Ok(vec![b"v=spf1 -all".to_vec()]));
    assert_eq!(
        invalid,
        Err(Error::Failed(
            "LAUNCHKIT_DNS_SERVER is not an ip:port".into()
        ))
    );
}

#[test]
#[cfg_attr(not(unix), ignore = "Unix signals only")]
fn a_cancelled_scan_stops_waiting_for_an_answer() {
    #[cfg(unix)]
    {
        if std::env::var_os("LAUNCHKIT_TEST_IN_CHILD").is_some() {
            let (server, _) = serve_udp(|_| Vec::new());
            crate::engine::cancel::watch();
            unsafe { libc::raise(libc::SIGINT) };
            let start = Instant::now();
            let got = txt_from(&[server], "slow.test", Duration::from_secs(5));
            assert_eq!(
                got,
                Err(Error::Failed(format!(
                    "lookup slow.test on {server}: scan cancelled"
                )))
            );
            assert!(start.elapsed() < Duration::from_secs(1));
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "engine::dns::tests::a_cancelled_scan_stops_waiting_for_an_answer",
            ])
            .env("LAUNCHKIT_TEST_IN_CHILD", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }
}

#[test]
fn every_mangled_reply_is_read_or_refused_without_a_panic() {
    let q = question("mail.test");
    let good = reply(
        &message(7, &q),
        0,
        false,
        &[&[b"v=spf1 ", b"-all"], &[b"v=DMARC1; p=none"]],
    );
    let mut read = 0;
    for at in 0..good.len() {
        for byte in [0x00, 0x01, 0x3f, 0x40, 0xc0, 0xff] {
            let mut mangled = good.clone();
            mangled[at] = byte;
            for end in [mangled.len(), at + 1] {
                let r = &mangled[..end];
                if answers(r, 7, &q) {
                    read += usize::from(parse(r, &q).is_ok());
                }
            }
        }
    }
    assert!(read > good.len(), "only {read} mangled replies parsed");
}

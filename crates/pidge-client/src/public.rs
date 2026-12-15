//! Requests to addresses that come from mail: only to public hosts, and only
//! to the address that was checked. Used for one-click unsubscribes and for
//! the pictures of a mail the user wants as a PDF.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use url::{Host, Url};

/// Which targets [`pin`] accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reach {
    /// https to a host name that resolves only to public addresses.
    PublicOnly,
    /// Also plain http and loopback (an IP literal or a name), for tests
    /// against a local mock server. Every other non-public address is still
    /// refused.
    AllowLoopback,
}

/// A client that can only connect to the addresses just checked for `url`
/// (a second DNS answer cannot swap them), follows no redirects, keeps no
/// cookies and uses no proxy. `None` when `url` may not be asked.
pub(crate) async fn pinned_client(
    url: &Url,
    reach: Reach,
    timeout: Duration,
) -> Option<reqwest::Client> {
    let loopback_ok = reach == Reach::AllowLoopback;
    match url.scheme() {
        "https" => {}
        "http" if loopback_ok => {}
        _ => return None,
    }
    let (host, is_name) = match url.host()? {
        Host::Domain(name) => (name.to_string(), true),
        Host::Ipv4(ip) if loopback_ok && ip.is_loopback() => (ip.to_string(), false),
        _ => return None,
    };
    let port = url.port_or_known_default()?;
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .ok()?
        .collect();
    if addrs.is_empty() || addrs.iter().any(|a| !allowed(a.ip(), loopback_ok)) {
        return None;
    }
    let mut builder = reqwest::Client::builder()
        .user_agent(format!("pidge/{}", env!("CARGO_PKG_VERSION")))
        .timeout(timeout)
        .referer(false)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none());
    if is_name {
        builder = builder.resolve_to_addrs(&host, &addrs);
    }
    builder.build().ok()
}

/// Whether `ip` is public unicast (loopback too when `loopback_ok`). IPv4
/// carried inside IPv6 (mapped, NAT64, 6to4) is judged as IPv4.
pub(crate) fn allowed(ip: IpAddr, loopback_ok: bool) -> bool {
    let ip = match ip {
        IpAddr::V6(v6) => {
            let s = v6.segments();
            let v4 = |a: u16, b: u16| {
                let ([a, b], [c, d]) = (a.to_be_bytes(), b.to_be_bytes());
                IpAddr::from([a, b, c, d])
            };
            match (v6.to_ipv4_mapped(), s) {
                (Some(m), _) => IpAddr::V4(m),
                (_, [0x64, 0xff9b, 0, 0, 0, 0, a, b]) | (_, [0x2002, a, b, ..]) => v4(a, b),
                _ => IpAddr::V6(v6),
            }
        }
        v4 => v4,
    };
    if ip.is_loopback() {
        return loopback_ok;
    }
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !(v4.is_private()
                || v4.is_link_local()
                || v4.is_multicast()
                || a == 0
                // Reserved, and broadcast.
                || a >= 240
                // 100.64.0.0/10, carrier-grade NAT.
                || (a == 100 && (b & 0xc0) == 64)
                // 192.0.0.0/24, protocol assignments.
                || (a == 192 && b == 0 && c == 0)
                // 198.18.0.0/15, benchmarking.
                || (a == 198 && (b & 0xfe) == 18))
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            !(v6.is_unspecified()
                || v6.is_multicast()
                // fc00::/7, unique local.
                || (first & 0xfe00) == 0xfc00
                // fe80::/10, link local.
                || (first & 0xffc0) == 0xfe80)
        }
    }
}

/// A picture fetched for a mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// What the bytes are, whatever the server called them.
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

impl Picture {
    /// `bytes` as a picture, when they are one a page may show.
    pub fn new(bytes: Vec<u8>) -> Option<Self> {
        let content_type = match bytes.as_slice() {
            [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, ..] => "image/png",
            [0xff, 0xd8, 0xff, ..] => "image/jpeg",
            [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => "image/gif",
            [
                b'R',
                b'I',
                b'F',
                b'F',
                _,
                _,
                _,
                _,
                b'W',
                b'E',
                b'B',
                b'P',
                ..,
            ] => "image/webp",
            _ => return None,
        };
        Some(Self {
            content_type,
            bytes,
        })
    }
}

/// Most pictures fetched for one mail.
pub const MAX_PICTURES: usize = 40;
/// Largest single picture.
pub const MAX_PICTURE_BYTES: usize = 5 * 1024 * 1024;
/// Largest sum of one mail's pictures.
pub const MAX_PICTURES_BYTES: usize = 20 * 1024 * 1024;
const PICTURES_TIME: Duration = Duration::from_secs(10);
const MAX_REDIRECTS: usize = 3;
const AT_ONCE: usize = 8;

/// The pictures at `urls`, in their order; `None` for those that could not be
/// had within the limits. Only public https hosts are asked (`http` is
/// upgraded), each redirect is checked like the first address, and nothing
/// about the user is sent.
pub async fn pictures(urls: &[String]) -> Vec<Option<Picture>> {
    pictures_within(urls, Reach::PublicOnly, PICTURES_TIME).await
}

async fn pictures_within(urls: &[String], reach: Reach, time: Duration) -> Vec<Option<Picture>> {
    let mut out: Vec<Option<Picture>> = vec![None; urls.len()];
    let mut left: Vec<(usize, String)> = urls
        .iter()
        .take(MAX_PICTURES)
        .cloned()
        .enumerate()
        .rev()
        .collect();
    let mut tasks = tokio::task::JoinSet::new();
    let mut total = 0;
    let all = async {
        loop {
            while tasks.len() < AT_ONCE
                && let Some((i, url)) = left.pop()
            {
                tasks.spawn(async move { (i, picture(&url, reach, time).await) });
            }
            let Some(done) = tasks.join_next().await else {
                return;
            };
            if let Ok((i, Some(p))) = done
                && total + p.bytes.len() <= MAX_PICTURES_BYTES
            {
                total += p.bytes.len();
                out[i] = Some(p);
            }
        }
    };
    // Out of time: what has arrived is used, the rest is dropped.
    let _ = tokio::time::timeout(time, all).await;
    out
}

async fn picture(url: &str, reach: Reach, time: Duration) -> Option<Picture> {
    let mut url = Url::parse(url).ok()?;
    for _ in 0..=MAX_REDIRECTS {
        if url.scheme() == "http" && reach == Reach::PublicOnly {
            url.set_scheme("https").ok()?;
        }
        // A name and password in an address are nobody's here.
        url.set_username("").ok()?;
        url.set_password(None).ok()?;
        let client = pinned_client(&url, reach, time).await?;
        let mut resp = client
            .get(url.clone())
            .header("accept", "image/png, image/jpeg, image/gif, image/webp")
            .send()
            .await
            .ok()?;
        if resp.status().is_redirection() {
            let to = resp.headers().get("location")?.to_str().ok()?;
            url = url.join(to).ok()?;
            continue;
        }
        if !resp.status().is_success()
            || resp
                .content_length()
                .is_some_and(|n| n > MAX_PICTURE_BYTES as u64)
        {
            return None;
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = resp.chunk().await.ok()? {
            if bytes.len() + chunk.len() > MAX_PICTURE_BYTES {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        return Picture::new(bytes);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";
    const TIME: Duration = Duration::from_secs(5);

    async fn serve(server: &MockServer, at: &str, response: ResponseTemplate) -> String {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(response)
            .mount(server)
            .await;
        format!("{}{at}", server.uri())
    }

    async fn one(url: &str) -> Option<Picture> {
        pictures_within(&[url.to_string()], Reach::AllowLoopback, TIME)
            .await
            .remove(0)
    }

    #[tokio::test]
    async fn a_picture_is_known_by_its_content_and_nothing_about_the_user_is_sent() {
        let server = MockServer::start().await;
        let png = serve(
            &server,
            "/a",
            ResponseTemplate::new(200).set_body_bytes(PNG),
        )
        .await;
        let html = serve(
            &server,
            "/b",
            ResponseTemplate::new(200).set_body_raw("<html>", "image/png"),
        )
        .await;
        assert_eq!(one(&png).await.unwrap().content_type, "image/png");
        assert_eq!(one(&html).await, None);
        for r in server.received_requests().await.unwrap() {
            for h in ["cookie", "referer", "authorization"] {
                assert!(!r.headers.contains_key(h), "{h}");
            }
        }
    }

    #[tokio::test]
    async fn redirects_are_checked_and_counted() {
        let server = MockServer::start().await;
        let to = |l: &str| ResponseTemplate::new(302).insert_header("location", l);
        serve(
            &server,
            "/0",
            ResponseTemplate::new(200).set_body_bytes(PNG),
        )
        .await;
        for i in 1..=4 {
            serve(&server, &format!("/{i}"), to(&format!("/{}", i - 1))).await;
        }
        let inward = serve(&server, "/in", to("http://10.0.0.1/x")).await;
        assert!(one(&format!("{}/3", server.uri())).await.is_some());
        assert!(one(&format!("{}/4", server.uri())).await.is_none());
        assert!(one(&inward).await.is_none());
    }

    #[tokio::test]
    async fn a_picture_over_the_limit_is_left_out() {
        let server = MockServer::start().await;
        let mut big = PNG.to_vec();
        big.resize(MAX_PICTURE_BYTES + 1, 0);
        let url = serve(
            &server,
            "/big",
            ResponseTemplate::new(200).set_body_bytes(big),
        )
        .await;
        assert_eq!(one(&url).await, None);
    }

    #[tokio::test]
    async fn a_slow_host_does_not_cost_the_others() {
        let server = MockServer::start().await;
        let slow = serve(
            &server,
            "/slow",
            ResponseTemplate::new(200)
                .set_body_bytes(PNG)
                .set_delay(Duration::from_secs(30)),
        )
        .await;
        let quick = serve(
            &server,
            "/quick",
            ResponseTemplate::new(200).set_body_bytes(PNG),
        )
        .await;
        let started = std::time::Instant::now();
        let got = pictures_within(
            &[slow, quick],
            Reach::AllowLoopback,
            Duration::from_millis(700),
        )
        .await;
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(got[0].is_none());
        assert!(got[1].is_some());
    }

    #[tokio::test]
    async fn only_public_https_names_are_asked() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(PNG))
            .expect(0)
            .mount(&server)
            .await;
        let port = server.address().port();
        let urls: Vec<String> = [
            format!("http://127.0.0.1:{port}/x"),
            format!("http://localhost:{port}/x"),
            format!("https://localhost:{port}/x"),
            "https://169.254.169.254/x".into(),
            "https://[::1]/x".into(),
            "https://93.184.215.14/x".into(),
            "ftp://example.com/x".into(),
            "file:///etc/passwd".into(),
            "not a url".into(),
        ]
        .into();
        assert!(pictures(&urls).await.iter().all(Option::is_none));
    }

    #[test]
    fn private_addresses_are_refused_in_every_dress() {
        for ip in [
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.100.100.200",
            "0.0.0.0",
            "255.255.255.255",
            "198.18.0.1",
            "224.0.0.1",
            "::",
            "fe80::1",
            "fd00::1",
            "ff02::1",
            "::ffff:10.0.0.1",
            "64:ff9b::a9fe:a9fe",
            "2002:a00:1::1",
        ] {
            assert!(!allowed(ip.parse().unwrap(), true), "{ip}");
        }
        assert!(!allowed("127.0.0.1".parse().unwrap(), false));
        assert!(!allowed("::1".parse().unwrap(), false));
        for ip in ["93.184.215.14", "2606:2800:21f::1", "::ffff:8.8.8.8"] {
            assert!(allowed(ip.parse().unwrap(), false), "{ip}");
        }
    }
}

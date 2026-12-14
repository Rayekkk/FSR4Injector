// SPDX-License-Identifier: BSD-3-Clause
// Shared from DeckyKit (shared/rust/dk): change it there, then `kit sync`.

//! HTTPS a plugin can trust (`dk_net.py`), on the client of DeckyReloaded's core (`drl-core/src/net.rs`): rustls
//! with graviola, hyper, `.local` names through the system.
//!
//! - Only `https://` URLs on port 443, without `user:password@`, a `#fragment` or control characters. Every call
//!   names its `hosts` (`None` only on purpose); the first URL and every redirect pass the same check; with
//!   [`Redirects::Never`] any redirect is refused, with [`Redirects::To`] it must also go to one of those hosts.
//! - TLS is always verified (hostname and chain) against the Mozilla roots of `webpki-roots`, never turned off.
//!   (Python used the system's store: a server only a locally added root trusts is a difference.) As Python's `ssl`
//!   does, a PEM file named by `SSL_CERT_FILE` replaces them ([`roots_from`]); one without a certificate is ignored.
//! - The processor is checked before any TLS ([`cpu_supported`]): graviola stops the whole program on a processor
//!   without AES, AVX2, ADX, BMI2 (x86-64) or AES, SHA2, PMULL (ARM); there the request is refused instead.
//! - The whole request has a deadline (default 120 s, at most 1800 s) and can be cancelled ([`Cancel`]); each
//!   connect and read waits at most 30 s. A cancelled request never connects.
//! - At most `limit` bytes are accepted (`TooLarge`); a body shorter than its Content-Length or cut by the
//!   connection is an error, never a short body; [`get`] takes only HTTP 200 (`NetError` with `status`).
//! - With `sha256` given, other content is refused (`Mismatch`).
//! - Requests carry a User-Agent (some CDNs refuse a missing one).
//! - Errors say what went wrong without the URL; a failed certificate check is told apart by [`NetError::tls`].
//!
//! - One part of a file (`range`, FSR4Injector's slice of AMD's installer): exactly HTTP 206 whose Content-Range
//!   names it and exactly that many bytes; a server that sends the whole file instead is refused.
//! - [`spool`] hands the checked body over as an open anonymous file in a folder of the caller's choice (on the
//!   destination's disk: SteamOS's /tmp is RAM), with its progress; nothing is left on disk after it is closed or after
//!   a failure, and a full disk is a `NetError` without the path.
//!
//! - [`download`] saves the checked body to a path through `fs::write_atomic`: the old file stays until the new one
//!   is whole, and nothing is left beside it after a failure.
//! - Their file work (writes, hashing, the atomic save) runs on tokio's blocking pool, never on the runtime's thread
//!   (Python's `asyncio.to_thread`): other calls are answered and a cancel works while a large file is saved.
//!
//! Deliberately not here: retries, proxies, cookies, HTTP auth.

use std::fs::File;
use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::Request;
use hyper::header::{HeaderName, HeaderValue};
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;
use tokio::sync::Notify;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};

use crate::Error;

/// Each connect and read.
pub const TIMEOUT: Duration = Duration::from_secs(30);
/// The whole request, by default.
pub const DEADLINE: Duration = Duration::from_secs(120);
/// The largest deadline: a large file over a slow link (45 MB at 25 kB/s).
pub const MAX_DEADLINE: Duration = Duration::from_secs(1800);
/// The largest body.
pub const MAX_BODY: usize = 256 * 1024 * 1024;
/// Sent with every request.
pub const USER_AGENT: &str = "DeckyKit/1 (Decky Loader plugin)";
const MAX_REDIRECTS: usize = 10;

/// A request that failed or was refused (`dk_net.NetError`, `TooLarge`, `Mismatch`; a bad bound is a `ValueError`).
#[derive(Clone, Debug, PartialEq)]
pub struct NetError {
    /// Python's class: `NetError`, `TooLarge`, `Mismatch` or `ValueError`.
    pub kind: &'static str,
    /// Why, without the URL.
    pub message: String,
    /// The HTTP status when the server answered with anything but 200.
    pub status: Option<u16>,
    /// The server's certificate failed verification.
    pub tls: bool,
}

impl NetError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            kind: "NetError",
            message: message.into(),
            status: None,
            tls: false,
        }
    }

    pub(crate) fn of(kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind,
            ..Self::new(message)
        }
    }
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<NetError> for Error {
    fn from(e: NetError) -> Self {
        Error::new(e.kind, e.message)
    }
}

/// `dk_net.is_certificate_error`: the request failed on the server's certificate.
pub fn is_certificate_error(error: &NetError) -> bool {
    error.tls
}

/// Stops a request: from the plugin's unload or the user's button.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<(AtomicBool, Notify)>);

impl Cancel {
    /// Not cancelled yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Cancel every request that has it.
    pub fn cancel(&self) {
        self.0.0.store(true, Ordering::SeqCst);
        self.0.1.notify_waiters();
    }

    /// Whether it was cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.0.0.load(Ordering::SeqCst)
    }

    async fn cancelled(&self) {
        loop {
            let notified = self.0.1.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

/// Where a redirect may lead (`redirects=` of dk_net).
#[derive(Clone, Debug, PartialEq)]
pub enum Redirects {
    /// Wherever the first URL's `hosts` allow.
    Follow,
    /// Nowhere: a redirect is refused.
    Never,
    /// Only to these hosts (and the first URL's).
    To(Vec<String>),
}

// ---- addresses (drl-core's Url, normalized like aiohttp's yarl) ----

/// A checked `https://` address.
#[derive(Clone, Debug, PartialEq)]
pub struct Url {
    /// The host, lower case.
    pub host: String,
    port: u16,
    /// Path and query.
    target: String,
}

impl Url {
    fn parse(text: &str) -> Option<Self> {
        let (scheme, rest) = text.trim().split_once("://")?;
        if !scheme.eq_ignore_ascii_case("https") {
            return None;
        }
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, target) = rest.split_at(end);
        if authority.contains('@') {
            return None;
        }
        let (host, port) = match authority.strip_prefix('[') {
            Some(rest) => {
                let (host, port) = rest.split_once(']')?;
                host.parse::<std::net::Ipv6Addr>().ok()?;
                match port {
                    "" => (host, ""),
                    port => (host, port.strip_prefix(':')?),
                }
            }
            None => {
                let (host, port) = authority.split_once(':').unwrap_or((authority, ""));
                let valid = |c: char| c.is_ascii_alphanumeric() || "-._".contains(c);
                // shortcut: a host that is not ASCII counts as none; needs IDNA tables, worth them once a plugin asks such a one
                if host.is_empty() || !host.chars().all(valid) {
                    return None;
                }
                (host, port)
            }
        };
        Some(Self {
            host: host.to_ascii_lowercase(),
            port: match port {
                "" => 443,
                port => port.parse().ok()?,
            },
            target: normalize(target),
        })
    }

    /// Where a `Location` header leads, as Python's `urljoin`: a scheme (RFC 3986) makes it absolute, except `https:`
    /// without `//`, which is resolved like the rest; `/dl?next=https://x` is a path.
    fn join(&self, location: &str) -> Option<String> {
        let scheme = location.split_once(':').map(|(s, _)| s).filter(|s| {
            s.starts_with(|c: char| c.is_ascii_alphabetic())
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        });
        let mut location = location;
        if let Some(scheme) = scheme {
            let rest = &location[scheme.len() + 1..];
            if !scheme.eq_ignore_ascii_case("https") || rest.starts_with("//") {
                return Some(location.to_owned());
            }
            location = rest;
        }
        if let Some(rest) = location.strip_prefix("//") {
            return Some(format!("https://{rest}"));
        }
        let path = self.target.split('?').next().unwrap_or("/");
        let target = match location.chars().next() {
            None | Some('#') => self.target.clone(),
            Some('/') => location.to_owned(),
            Some('?') => format!("{path}{location}"),
            Some(_) => format!("{}/{location}", path.rsplit_once('/').map_or("", |p| p.0)),
        };
        Some(format!(
            "https://{}{}",
            self.host_header(),
            normalize(&target)
        ))
    }

    fn host_header(&self) -> String {
        let host = match self.host.contains(':') {
            true => format!("[{}]", self.host),
            false => self.host.clone(),
        };
        match self.port {
            443 => host,
            port => format!("{host}:{port}"),
        }
    }
}

fn normalize(target: &str) -> String {
    let target = target.split('#').next().unwrap_or_default();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let path = quote(path, false);
    let mut parts: Vec<&str> = vec![];
    let mut segments = path.split('/').skip(1).peekable();
    while let Some(part) = segments.next() {
        if part != "." && part != ".." {
            parts.push(part);
            continue;
        }
        if part == ".." {
            parts.pop();
        }
        if segments.peek().is_none() {
            parts.push("");
        }
    }
    let path = format!("/{}", parts.join("/"));
    if query.is_empty() {
        return path;
    }
    format!("{path}?{}", quote(query, true))
}

/// Percent-encodes what is not allowed; what is already encoded stays so, unless it did not need it.
fn quote(text: &str, query: bool) -> String {
    let bytes = text.as_bytes();
    let (safe, protected): (&[u8], &[u8]) = if query {
        (b"-._~!$'()*,?/:@", b"=+&;")
    } else {
        (b"-._~!$'()*,@:=&;", b"/+")
    };
    let is_safe = |b: u8| b.is_ascii_alphanumeric() || safe.contains(&b);
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%'
            && let Some(decoded) = hex(bytes, i + 1)
        {
            if is_safe(decoded) {
                out.push(decoded as char);
            } else {
                out.push_str(&format!("%{decoded:02X}"));
            }
            i += 3;
            continue;
        }
        if is_safe(b) || protected.contains(&b) {
            out.push(b as char);
        } else if b == b' ' && query {
            out.push('+');
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
        i += 1;
    }
    out
}

fn hex(bytes: &[u8], at: usize) -> Option<u8> {
    let digit = |i| char::from(*bytes.get(i)?).to_digit(16);
    u8::try_from(digit(at)? * 16 + digit(at + 1)?).ok()
}

#[cfg(test)]
thread_local! {
    /// Tests reach a local server: its port, and the roots that trust it.
    static TEST: std::cell::RefCell<Option<(u16, Arc<ClientConfig>)>> = const { std::cell::RefCell::new(None) };
}

fn allowed_port(port: u16) -> bool {
    #[cfg(test)]
    if TEST.with(|t| t.borrow().as_ref().map(|t| t.0)) == Some(port) {
        return true;
    }
    port == 443
}

/// `url` when it is an allowed https URL (see the module's guarantees).
pub fn check_url(url: &str, hosts: Option<&[&str]>) -> Result<Url, NetError> {
    if url.len() > 8192 || url.chars().any(|c| (c as u32) < 32 || c as u32 == 127) {
        return Err(NetError::new("not a valid address"));
    }
    let plain = || NetError::new("only plain https:// addresses are allowed");
    let parsed = Url::parse(url)
        .filter(|u| allowed_port(u.port))
        .ok_or_else(plain)?;
    if url.contains('#') {
        return Err(plain());
    }
    if let Some(hosts) = hosts
        && !hosts.iter().any(|h| h.eq_ignore_ascii_case(&parsed.host))
    {
        return Err(NetError::new(format!(
            "{} is not an allowed host",
            parsed.host
        )));
    }
    Ok(parsed)
}

// ---- the client ----

/// What graviola needs; it stops the program on any other processor.
pub fn cpu_supported() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        use std::is_x86_feature_detected as has;
        has!("aes")
            && has!("ssse3")
            && has!("avx")
            && has!("avx2")
            && has!("adx")
            && has!("bmi1")
            && has!("bmi2")
            && has!("pclmulqdq")
    }
    #[cfg(target_arch = "aarch64")]
    {
        use std::arch::is_aarch64_feature_detected as has;
        has!("aes") && has!("sha2") && has!("pmull") && has!("neon")
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    false
}

/// Only on a processor graviola supports ([`cpu_supported`]).
fn tls_config() -> Arc<ClientConfig> {
    #[cfg(test)]
    if let Some(config) = TEST.with(|t| t.borrow().as_ref().map(|t| t.1.clone())) {
        return config;
    }
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let file = std::env::var_os("SSL_CERT_FILE").filter(|v| !v.is_empty());
            config_with(roots_from(
                file.and_then(|f| std::fs::read(f).ok()).as_deref(),
            ))
        })
        .clone()
}

/// The roots in `pem` (the file `SSL_CERT_FILE` names); webpki's when there is none or it holds no certificate.
pub fn roots_from(pem: Option<&[u8]>) -> RootCertStore {
    use tokio_rustls::rustls::pki_types::{CertificateDer, pem::PemObject};
    let mut roots = RootCertStore::empty();
    for cert in CertificateDer::pem_slice_iter(pem.unwrap_or_default()).flatten() {
        let _ = roots.add(cert); // as OpenSSL does, a certificate it cannot use is skipped
    }
    if roots.is_empty() {
        roots.roots = webpki_roots::TLS_SERVER_ROOTS.to_vec();
    }
    roots
}

fn config_with(roots: RootCertStore) -> Arc<ClientConfig> {
    let provider = Arc::new(rustls_graviola::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("the provider has TLS 1.2 and 1.3")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(config)
}

/// A static program only asks the DNS server; names the system finds in other ways (`.local` over mDNS) it asks the
/// system's own program for.
async fn lookup(host: &str, port: u16) -> std::io::Result<Vec<std::net::SocketAddr>> {
    let mut asked = Err(std::io::ErrorKind::NotFound.into());
    if !host.ends_with(".local") {
        asked = tokio::net::lookup_host((host, port)).await;
    }
    let error = match asked {
        Ok(addresses) => return Ok(addresses.collect()),
        Err(e) => e,
    };
    let argv = ["getent", "ahosts", "--", host];
    let found = crate::process::run(&argv, Duration::from_secs(5), Default::default()).await;
    let mut addresses = vec![];
    for line in found.map(|o| o.stdout_text()).unwrap_or_default().lines() {
        let address = line.split_whitespace().next().and_then(|a| a.parse().ok());
        if let Some(address) = address.map(|ip| std::net::SocketAddr::new(ip, port))
            && !addresses.contains(&address)
        {
            addresses.push(address);
        }
    }
    match addresses.is_empty() {
        true => Err(error),
        false => Ok(addresses),
    }
}

/// The first address that answers; the next one starts when one fails or after 250 ms.
async fn connect(host: &str, port: u16) -> std::io::Result<TcpStream> {
    let addresses = lookup(host, port).await?;
    let mut attempts = tokio::task::JoinSet::new();
    let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, "no address found");
    for address in addresses {
        attempts.spawn(TcpStream::connect(address));
        match tokio::time::timeout(Duration::from_millis(250), attempts.join_next()).await {
            Ok(Some(Ok(Ok(stream)))) => return Ok(stream),
            Ok(Some(Ok(Err(e)))) => last = e,
            _ => {}
        }
    }
    while let Some(attempt) = attempts.join_next().await {
        match attempt {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(e)) => last = e,
            Err(_) => {}
        }
    }
    Err(last)
}

/// A request: [`request`] answers whatever the server answers.
#[derive(Clone, Debug)]
pub struct Options<'a> {
    /// Hosts the URL and its redirects may name; `None`: any https host, on purpose.
    pub hosts: Option<&'a [&'a str]>,
    /// Where redirects may lead.
    pub redirects: Redirects,
    /// More headers (a User-Agent is added unless given).
    pub headers: Vec<(String, String)>,
    /// The whole request, at most [`MAX_DEADLINE`].
    pub deadline: Duration,
    /// Stops it.
    pub cancel: Option<Cancel>,
    /// The largest body accepted, at most [`MAX_BODY`].
    pub limit: usize,
    /// Only this part of the file, `(first, last)` byte, at most `limit` bytes ([`get`], [`spool`]): exactly HTTP 206
    /// whose Content-Range names it, with exactly that many bytes.
    pub range: Option<(u64, u64)>,
}

impl Options<'_> {
    /// For these hosts, with the defaults: follow redirects among them, 120 s, 1 MiB.
    pub fn hosts<'a>(hosts: &'a [&'a str]) -> Options<'a> {
        Options {
            hosts: Some(hosts),
            redirects: Redirects::Follow,
            headers: vec![],
            deadline: DEADLINE,
            cancel: None,
            limit: 1 << 20,
            range: None,
        }
    }
}

/// What the server answered.
#[derive(Clone, Debug, PartialEq)]
pub struct Response {
    /// The HTTP status.
    pub status: u16,
    /// Its headers, names in lower case.
    pub headers: Vec<(String, String)>,
    /// The whole body.
    pub body: Vec<u8>,
}

impl Response {
    /// The first value of a header.
    pub fn header(&self, name: &str) -> Option<&str> {
        header(&self.headers, name)
    }
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn check_bounds(options: &Options) -> Result<(), NetError> {
    let (limit, deadline) = (options.limit, options.deadline);
    if !(1..=MAX_BODY).contains(&limit) {
        return Err(NetError::of(
            "ValueError",
            format!("limit must be 1..{MAX_BODY}"),
        ));
    }
    if deadline.is_zero() || deadline > MAX_DEADLINE {
        let message = format!(
            "deadline must be in (0, {}] seconds",
            MAX_DEADLINE.as_secs()
        );
        return Err(NetError::of("ValueError", message));
    }
    if let Some((first, last)) = options.range
        && (first > last || last - first >= limit as u64)
    {
        let message =
            "byte_range must be (first, last) with 0 <= first <= last, at most limit bytes";
        return Err(NetError::of("ValueError", message));
    }
    Ok(())
}

/// The status line and headers of an answer, its body still to be read.
struct Head {
    status: u16,
    headers: Vec<(String, String)>,
    body: hyper::body::Incoming,
}

/// Checks the request, then runs `work` within the deadline, stopped by a cancel.
async fn guarded<T>(
    url: &str,
    options: &Options<'_>,
    work: impl Future<Output = Result<T, NetError>>,
) -> Result<T, NetError> {
    check_url(url, options.hosts)?;
    check_bounds(options)?;
    if options.cancel.as_ref().is_some_and(Cancel::is_cancelled) {
        return Err(NetError::new("cancelled")); // never start a request nobody waits for
    }
    if !cpu_supported() {
        return Err(NetError::new(
            "could not connect (this processor lacks the instructions secure connections need)",
        ));
    }
    tokio::select! {
        result = tokio::time::timeout(options.deadline, work) => {
            result.unwrap_or_else(|_| Err(NetError::new("the server took too long")))
        }
        () = cancelled(options) => Err(NetError::new("cancelled")),
    }
}

/// Returns once `options.cancel` is cancelled; never without one.
async fn cancelled(options: &Options<'_>) {
    match &options.cancel {
        Some(cancel) => cancel.cancelled().await,
        None => std::future::pending().await,
    }
}

/// `method url` up to the final answer's head: redirects followed as `options` allow.
async fn open(
    method: &str,
    url: &str,
    body: &[u8],
    options: &Options<'_>,
) -> Result<Head, NetError> {
    let mut url_now = check_url(url, options.hosts)?;
    let mut method = hyper::Method::from_bytes(method.as_bytes())
        .map_err(|_| NetError::of("ValueError", "not an HTTP method"))?;
    let mut body = Bytes::copy_from_slice(body);
    for redirect in 0..=MAX_REDIRECTS {
        let head = send_once(&method, &url_now, body.clone(), options).await?;
        let status = head.status;
        let location = header(&head.headers, "location").map(str::to_owned);
        let Some(location) = location.filter(|_| matches!(status, 301 | 302 | 303 | 307 | 308))
        else {
            return Ok(head);
        };
        if redirect == MAX_REDIRECTS {
            return Err(NetError {
                status: Some(status),
                ..NetError::new(format!("HTTP {status}"))
            });
        }
        if options.redirects == Redirects::Never {
            return Err(NetError::new(
                "the server redirected the request, which is not allowed here",
            ));
        }
        let next = url_now.join(&location).unwrap_or(location);
        let checked = check_url(&next, options.hosts)?;
        if let Redirects::To(hosts) = &options.redirects {
            let hosts: Vec<&str> = hosts.iter().map(String::as_str).collect();
            check_url(&next, Some(&hosts))?;
        }
        if (status == 303 && method != hyper::Method::HEAD)
            || (matches!(status, 301 | 302) && method == hyper::Method::POST)
        {
            method = hyper::Method::GET;
            body = Bytes::new();
        }
        url_now = checked;
    }
    unreachable!("the loop returns")
}

/// `method url` with `body`; any status is an answer, a redirect is followed as `options` allow.
pub async fn request(
    method: &str,
    url: &str,
    body: &[u8],
    options: &Options<'_>,
) -> Result<Response, NetError> {
    guarded(url, options, async {
        let head = open(method, url, body, options).await?;
        let (status, headers) = (head.status, head.headers.clone());
        let mut data = vec![];
        read_body(head, options.limit, &mut async |chunk: Bytes| {
            data.extend_from_slice(&chunk);
            Ok(())
        })
        .await?;
        Ok(Response {
            status,
            headers,
            body: data,
        })
    })
    .await
}

fn network(e: &dyn std::fmt::Display) -> NetError {
    let reason = e.to_string();
    let reason: String = reason.chars().take(200).collect();
    NetError::new(format!("could not connect ({reason})"))
}

/// getaddrinfo's errors as glibc (SteamOS, Python's `socket.gaierror`) names them: (musl's text, code, glibc's text).
const GAI: [(&str, i32, &str); 11] = [
    ("Invalid flags", -1, "Bad value for ai_flags"),
    ("Name does not resolve", -2, "Name or service not known"),
    ("Try again", -3, "Temporary failure in name resolution"),
    (
        "Non-recoverable error",
        -4,
        "Non-recoverable failure in name resolution",
    ),
    (
        "No address associated with hostname",
        -5,
        "No address associated with hostname",
    ),
    (
        "Unrecognized address family or invalid length",
        -6,
        "ai_family not supported",
    ),
    ("Unrecognized socket type", -7, "ai_socktype not supported"),
    (
        "Unrecognized service",
        -8,
        "Servname not supported for ai_socktype",
    ),
    ("Out of memory", -10, "Memory allocation failure"),
    ("System error", -11, "System error"),
    ("Overflow", -12, "Argument buffer overflow"),
];

/// Python's `str()` of a connection's OS error: `[Errno N] <glibc's text>`, a failed name lookup as
/// `socket.gaierror` shows it (`[Errno -2] Name or service not known`), anything else (TLS) as it is.
fn reason(e: &std::io::Error) -> String {
    #[cfg(unix)]
    if let Some(n) = e.raw_os_error() {
        return Error::os(Some(n), "").message().to_owned();
    }
    let text = e.to_string();
    if let Some(gai) = text.strip_prefix("failed to lookup address information: ") {
        let found = GAI
            .iter()
            .find(|(musl, _, glibc)| gai == *musl || gai == *glibc);
        if let Some((_, code, glibc)) = found {
            return format!("[Errno {code}] {glibc}");
        }
    }
    text
}

/// Whether an I/O error of the TLS handshake is a certificate that failed verification.
fn certificate(e: &std::io::Error) -> bool {
    use tokio_rustls::rustls::Error as Tls;
    let inner = e.get_ref().and_then(|inner| inner.downcast_ref::<Tls>());
    matches!(
        inner,
        Some(Tls::InvalidCertificate(_) | Tls::NoCertificatesPresented)
    )
}

async fn send_once(
    method: &hyper::Method,
    url: &Url,
    body: Bytes,
    options: &Options<'_>,
) -> Result<Head, NetError> {
    let connecting = async {
        let tcp = connect(&url.host, url.port).await?;
        let _ = tcp.set_nodelay(true);
        let name = url.host.clone().try_into().map_err(std::io::Error::other)?;
        TlsConnector::from(tls_config()).connect(name, tcp).await
    };
    let stream = match tokio::time::timeout(TIMEOUT, connecting).await {
        Err(_) => return Err(network(&"timed out")),
        Ok(Err(e)) => {
            let tls = certificate(&e);
            return Err(NetError {
                tls,
                ..network(&reason(&e))
            });
        }
        Ok(Ok(stream)) => stream,
    };
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|e| network(&e))?;
    tokio::spawn(connection); // ends when the body is read or dropped
    let mut request = Request::new(Full::new(body));
    *request.method_mut() = method.clone();
    *request.uri_mut() = url
        .target
        .parse()
        .map_err(|_| NetError::new("not a valid address"))?;
    let headers = request.headers_mut();
    let host = HeaderValue::from_str(&url.host_header())
        .map_err(|_| NetError::new("not a valid address"))?;
    headers.insert(hyper::header::HOST, host);
    headers.insert(
        hyper::header::USER_AGENT,
        HeaderValue::from_static(USER_AGENT),
    );
    headers.insert(
        hyper::header::ACCEPT_ENCODING,
        HeaderValue::from_static("identity"),
    );
    headers.insert(hyper::header::CONNECTION, HeaderValue::from_static("close"));
    if let Some((first, last)) = options.range {
        let range = HeaderValue::from_str(&format!("bytes={first}-{last}"))
            .map_err(|_| NetError::of("ValueError", "not a header value"))?;
        headers.insert(hyper::header::RANGE, range);
    }
    for (name, value) in &options.headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| NetError::of("ValueError", "not a header name"))?;
        let value = HeaderValue::from_str(value)
            .map_err(|_| NetError::of("ValueError", "not a header value"))?;
        headers.insert(name, value);
    }
    let reply = tokio::time::timeout(TIMEOUT, sender.send_request(request)).await;
    let reply = match reply {
        Err(_) => return Err(network(&"timed out")),
        Ok(reply) => reply.map_err(|e| network(&e))?,
    };
    let status = reply.status().as_u16();
    let headers: Vec<(String, String)> = reply
        .headers()
        .iter()
        .map(|(n, v)| {
            (
                n.as_str().to_owned(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    Ok(Head {
        status,
        headers,
        body: reply.into_body(),
    })
}

/// Hands the body to `sink` chunk by chunk: at most `limit` bytes, all that Content-Length announced. Its size.
async fn read_body(
    head: Head,
    limit: usize,
    sink: &mut impl AsyncFnMut(Bytes) -> Result<(), NetError>,
) -> Result<u64, NetError> {
    let expected = header(&head.headers, "content-length")
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<u64>().ok());
    let too_large = || NetError::of("TooLarge", "larger than expected");
    if expected.is_some_and(|n| n > limit as u64) {
        return Err(too_large());
    }
    let short = || NetError::new("the connection dropped before the end");
    let mut incoming = head.body;
    let mut size = 0u64;
    loop {
        let frame = match tokio::time::timeout(TIMEOUT, incoming.frame()).await {
            Err(_) => return Err(network(&"The read operation timed out")),
            Ok(None) => break,
            Ok(Some(Err(_))) => return Err(short()), // the connection ended inside the body
            Ok(Some(Ok(frame))) => frame,
        };
        if let Ok(chunk) = frame.into_data() {
            size += chunk.len() as u64;
            if size > limit as u64 {
                return Err(too_large());
            }
            sink(chunk).await?;
        }
    }
    if expected.is_some_and(|n| n != size) {
        return Err(short());
    }
    Ok(size)
}

/// GET `url` into `sink`: HTTP 200, or with `options.range` exactly that part.
async fn fetch(
    url: &str,
    options: &Options<'_>,
    sink: &mut impl AsyncFnMut(Bytes) -> Result<(), NetError>,
) -> Result<(), NetError> {
    guarded(url, options, async {
        let head = open("GET", url, b"", options).await?;
        if let Some((first, last)) = options.range {
            let named = header(&head.headers, "content-range").unwrap_or("");
            let named = named.split('/').next().unwrap_or("").trim();
            if head.status == 200
                || (head.status == 206 && named != format!("bytes {first}-{last}"))
            {
                return Err(NetError::new(
                    "the server did not send the requested part of the file",
                ));
            }
        }
        let status = head.status;
        if status != if options.range.is_some() { 206 } else { 200 } {
            return Err(NetError {
                status: Some(status),
                ..NetError::new(format!("HTTP {status}"))
            });
        }
        let size = read_body(head, options.limit, sink).await?;
        if options
            .range
            .is_some_and(|(first, last)| size != last - first + 1)
        {
            return Err(NetError::new("the connection dropped before the end"));
        }
        Ok(())
    })
    .await
}

fn mismatch(sha256: Option<&str>, digest: &str) -> Result<(), NetError> {
    match sha256 {
        Some(expected) if !expected.is_empty() && digest != expected.to_ascii_lowercase() => Err(
            NetError::of("Mismatch", "not the expected file (SHA-256 differs)"),
        ),
        _ => Ok(()),
    }
}

/// The body of `url` (at most `options.limit` bytes); only HTTP 200 is an answer (HTTP 206 of `options.range`).
/// With `sha256`, other content is refused (`Mismatch`).
pub async fn get(
    url: &str,
    sha256: Option<&str>,
    options: &Options<'_>,
) -> Result<Vec<u8>, NetError> {
    use sha2::Digest;
    let mut body = vec![];
    fetch(url, options, &mut async |chunk: Bytes| {
        body.extend_from_slice(&chunk);
        Ok(())
    })
    .await?;
    mismatch(sha256, &crate::fs::hex(&sha2::Sha256::digest(&body)))?;
    Ok(body)
}

/// A local file error as a `NetError`, without its path (`dk_net._disk`).
fn disk(e: std::io::Error) -> NetError {
    NetError::new(format!(
        "the file could not be saved ({})",
        Error::from(e).shown()
    ))
}

/// The checked body of `url` ([`get`]'s rules) in an anonymous file in `folder` (the system's temp folder when it is
/// not one), read from its start (`dk_net.spool`): content to decode or unpack, never kept as it is. Nothing is left
/// on disk once it is closed or after a failure; a full disk is a `NetError`. `progress` hears the bytes so far.
pub async fn spool(
    url: &str,
    folder: &Path,
    sha256: Option<&str>,
    options: &Options<'_>,
    progress: Option<&dyn Fn(u64)>,
) -> Result<File, NetError> {
    use sha2::Digest;
    use std::io::{Seek, Write};
    // File work runs on the blocking pool, the network on the runtime: other tasks and a cancel go on meanwhile.
    let folder = folder.to_owned();
    let mut file = blocking(move || anonymous(&folder)).await?;
    let (sender, mut chunks) = tokio::sync::mpsc::channel::<Bytes>(64);
    let writer = tokio::task::spawn_blocking(move || {
        let mut digest = sha2::Sha256::new();
        while let Some(chunk) = chunks.blocking_recv() {
            file.write_all(&chunk)?;
            digest.update(&chunk);
        }
        file.flush()?;
        file.rewind()?;
        Ok((file, crate::fs::hex(&digest.finalize())))
    });
    let mut done = 0u64;
    let mut stopped = false; // the writer failed: its error is the answer
    let fetched = fetch(url, options, &mut async |chunk: Bytes| {
        done += chunk.len() as u64;
        if sender.send(chunk).await.is_err() {
            stopped = true;
            return Err(NetError::new("the file could not be saved"));
        }
        if let Some(progress) = progress {
            progress(done);
        }
        Ok(())
    })
    .await;
    drop(sender);
    if let Err(e) = fetched
        && !stopped
    {
        return Err(e); // the writer ends on its own and the anonymous file goes with it
    }
    let (file, digest) = joined(writer.await)?;
    mismatch(sha256, &digest)?;
    Ok(file)
}

/// `work`'s answer from the blocking pool; a local file error as a `NetError` without its path.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> Result<T, NetError> {
    joined(tokio::task::spawn_blocking(work).await)
}

fn joined<T>(result: Result<std::io::Result<T>, tokio::task::JoinError>) -> Result<T, NetError> {
    result
        .unwrap_or_else(|e| Err(std::io::Error::other(e)))
        .map_err(disk)
}

/// The checked body of `url` ([`get`]'s rules) saved to `dest` (`dk_net.download`): spooled beside it, then written
/// atomically with `mode` (`None`: the replaced file's, 0644 for a new one). A local file error is a `NetError`
/// without the path.
pub async fn download(
    url: &str,
    dest: &Path,
    sha256: Option<&str>,
    options: &Options<'_>,
    mode: Option<u32>,
) -> Result<(), NetError> {
    let folder = std::path::absolute(dest)
        .ok()
        .and_then(|p| p.parent().map(Path::to_owned))
        .unwrap_or_default();
    let mut body = spool(url, &folder, sha256, options, None).await?;
    let dest = dest.to_owned();
    let saved = tokio::task::spawn_blocking(move || {
        let write = crate::fs::WriteOptions {
            mode,
            ..Default::default()
        };
        crate::fs::write_atomic(&dest, crate::fs::Content::Reader(&mut body), &write)
    });
    let saved = tokio::select! {
        saved = saved => saved.unwrap_or_else(|e| Err(Error::from(std::io::Error::other(e)))),
        // answers a cancel at once; the copy still ends whole or not at all (dest then holds the checked file)
        () = cancelled(options) => return Err(NetError::new("cancelled")),
    };
    saved
        .map(|_| ())
        .map_err(|e| NetError::new(format!("the file could not be saved ({})", e.shown())))
}

/// A file with no name in `folder` (else the temp folder): `O_TMPFILE`, or a fresh name removed at once.
fn anonymous(folder: &Path) -> std::io::Result<File> {
    let folder = match folder.is_dir() {
        true => folder.to_owned(),
        false => std::env::temp_dir(),
    };
    let mut open = std::fs::OpenOptions::new();
    open.read(true).write(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut unnamed = open.clone();
        unnamed.mode(0o600).custom_flags(nix::libc::O_TMPFILE);
        match unnamed.open(&folder) {
            Ok(file) => return Ok(file),
            // a file system without O_TMPFILE
            Err(e)
                if matches!(
                    e.raw_os_error(),
                    Some(nix::libc::EOPNOTSUPP | nix::libc::EISDIR | nix::libc::EINVAL)
                ) => {}
            Err(e) => return Err(e),
        }
    }
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // GENERIC_READ | GENERIC_WRITE | DELETE, FILE_FLAG_DELETE_ON_CLOSE: gone when closed
        open.access_mode(0xC001_0000)
            .share_mode(7)
            .custom_flags(0x0400_0000);
    }
    let path = folder.join(format!(".dk-spool-{}.tmp", crate::fs::token(6)));
    let file = open.create_new(true).open(&path)?;
    #[cfg(unix)]
    std::fs::remove_file(&path)?;
    Ok(file)
}

#[cfg(test)]
mod tests;

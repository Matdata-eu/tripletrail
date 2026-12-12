//! The server's outbound HTTP(S) calls through a forward proxy, off by default (#141).
//!
//! Single sign-on (OIDC discovery, JWKS, the token endpoint), OTLP export, replication from a
//! leader, shapes from git and shape reviews on a forge all build their agents from
//! [`crate::http_config`]. Without `--outbound-proxy` those agents connect directly, as before,
//! even when `HTTPS_PROXY` is set. With it they go through the proxy: HTTPS (and plain HTTP)
//! targets through an HTTP CONNECT tunnel, with Basic credentials when the proxy URL or
//! `--outbound-proxy-password(-file)` has them, except for the hosts of the bypass list.
//!
//! A SOCKS5 proxy (`socks5://`, or `socks5h://` to let the proxy resolve host names) takes the
//! place of the CONNECT tunnel, with a user name and password when the URL has them (#433).
//!
//! `--outbound-ca FILE|DIR` adds CA certificates to the roots those agents trust, Mozilla's
//! (webpki), as a TLS-inspecting proxy needs; `--outbound-ca-system` adds the operating system's
//! trust store. Without either, the roots are Mozilla's alone, as before (#433).
//!
//! The bypass list is matched here, before ureq picks the connection, since ureq's own
//! `NO_PROXY` matching knows neither CIDR ranges nor ports: a request to a host on the list
//! gets a request-level configuration without the proxy.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use tripletrail::geo::sync::RwLockUnpoisoned;
use ureq3 as ureq;

/// What `--outbound-proxy` and its companions say, before they are checked.
#[derive(Clone, Debug, Default)]
pub struct ProxyOptions {
    /// `env`, or the proxy's URL (`http://proxy.corp:8080`, `http://user:pass@proxy:8080`).
    pub proxy: Option<String>,
    /// The bypass list, comma-separated. Without it, `env` takes `NO_PROXY` / `no_proxy`.
    pub no_proxy: Option<String>,
    /// The proxy's password, instead of one in its URL (from an environment variable or a
    /// file, so it is not in the configuration).
    pub password: Option<String>,
}

/// The proxy every outbound call uses, with its bypass list.
#[derive(Clone)]
pub struct Outbound {
    proxy: ureq::Proxy,
    shown: String,
    bypass: Bypass,
}

/// Shows the proxy without its password.
impl std::fmt::Debug for Outbound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Outbound")
            .field("proxy", &self.shown)
            .field("bypass", &self.bypass.given)
            .finish()
    }
}

impl Outbound {
    /// The proxy of `options`, or `None` when it is off. `env` reads the environment through
    /// `var`: `HTTPS_PROXY`, then `ALL_PROXY`, then `HTTP_PROXY` (each upper case, then lower).
    pub fn from_options(
        options: &ProxyOptions,
        var: impl Fn(&str) -> Option<String>,
    ) -> Result<Option<Self>, String> {
        let var = |name: &str| {
            var(name)
                .or_else(|| var(&name.to_ascii_lowercase()))
                .filter(|v| !v.trim().is_empty())
        };
        let Some(setting) = options.proxy.as_deref().map(str::trim) else {
            return Ok(None);
        };
        let (url, no_proxy) = match setting {
            "" | "off" | "none" => return Ok(None),
            "env" => {
                let url = ["HTTPS_PROXY", "ALL_PROXY", "HTTP_PROXY"]
                    .iter()
                    .find_map(|n| var(n))
                    .ok_or(
                        "--outbound-proxy env: none of HTTPS_PROXY, ALL_PROXY and HTTP_PROXY is set",
                    )?;
                let no_proxy = options.no_proxy.clone().or_else(|| var("NO_PROXY"));
                (url, no_proxy)
            }
            url => (url.to_owned(), options.no_proxy.clone()),
        };
        let mut uri: ureq::http::Uri = url
            .trim()
            .parse()
            .map_err(|_| format!("--outbound-proxy: {} is not a URL", redact(&url)))?;
        if uri.scheme().is_none() {
            uri = format!("http://{}", url.trim())
                .parse()
                .map_err(|_| format!("--outbound-proxy: {} is not a URL", redact(&url)))?;
        }
        let protocol = match uri.scheme_str() {
            Some("http") => ureq::ProxyProtocol::Http,
            Some("https") => ureq::ProxyProtocol::Https,
            // socks5h:// lets the proxy resolve the host name; socks5:// resolves it here.
            Some("socks5") => ureq::ProxyProtocol::Socks5,
            Some("socks5h") => ureq::ProxyProtocol::Socks5h,
            _ => {
                return Err(format!(
                    "--outbound-proxy: {} is not an http://, https://, socks5:// or socks5h:// \
                     proxy URL",
                    redact(&url)
                ));
            }
        };
        let authority = uri
            .authority()
            .ok_or_else(|| format!("--outbound-proxy: {} names no host", redact(&url)))?;
        let (user, password) = match authority.as_str().rsplit_once('@') {
            Some((userinfo, _)) => match userinfo.split_once(':') {
                Some((u, p)) => (Some(decode(u)?), Some(decode(p)?)),
                None => (Some(decode(userinfo)?), None),
            },
            None => (None, None),
        };
        let password = options.password.clone().or(password);
        if password.is_some() && user.is_none() {
            return Err(
                "--outbound-proxy: a proxy password needs a user name in the proxy URL \
                 (http://user@proxy:8080)"
                    .into(),
            );
        }
        let scheme = uri.scheme_str().unwrap_or("http");
        let mut builder = ureq::Proxy::builder(protocol).host(authority.host());
        if let Some(port) = authority.port_u16() {
            builder = builder.port(port);
        }
        if let Some(u) = &user {
            builder = builder.username(u);
        }
        if let Some(p) = &password {
            builder = builder.password(p);
        }
        let proxy = builder
            .build()
            .map_err(|e| format!("--outbound-proxy: {e}"))?;
        let port = authority
            .port_u16()
            .map_or(String::new(), |p| format!(":{p}"));
        let shown = match &user {
            Some(u) => format!("{scheme}://{u}:***@{}{port}", authority.host()),
            None => format!("{scheme}://{}{port}", authority.host()),
        };
        Ok(Some(Self {
            proxy,
            shown,
            bypass: Bypass::parse(no_proxy.as_deref().unwrap_or(""))?,
        }))
    }

    /// The proxy's URL without its password, for logs and errors.
    pub fn shown(&self) -> &str {
        &self.shown
    }

    /// The bypass list as given, for the log line.
    pub fn bypass(&self) -> &Bypass {
        &self.bypass
    }

    /// The start-up log line: which proxy, and what bypasses it.
    pub fn log_line(&self) -> String {
        format!(
            "outbound proxy: {} for single sign-on, OTLP, replication, shapes git and reviews; \
             bypassed: localhost, 127.0.0.0/8, ::1{}",
            self.shown,
            if self.bypass.given.is_empty() {
                String::new()
            } else {
                format!(", {}", self.bypass.given.join(", "))
            }
        )
    }
}

/// The URL `url` with the password of its user info replaced.
fn redact(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let (authority, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    match authority.rsplit_once('@') {
        Some((userinfo, host)) => {
            let user = userinfo.split(':').next().unwrap_or("");
            let sep = if scheme.is_empty() { "" } else { "://" };
            format!("{scheme}{sep}{user}:***@{host}{path}")
        }
        None => url.to_owned(),
    }
}

fn decode(s: &str) -> Result<String, String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .ok_or("--outbound-proxy: a bad %-escape in the proxy's user name or password")?;
            out.push(hex);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out)
        .map_err(|_| "--outbound-proxy: the proxy's user name or password is not UTF-8".into())
}

/// The hosts that bypass the proxy: `localhost`, 127.0.0.0/8 and `::1` always, and the
/// entries of `--outbound-no-proxy` (or `NO_PROXY`).
#[derive(Clone, Debug, Default)]
pub struct Bypass {
    entries: Vec<(Entry, Option<u16>)>,
    given: Vec<String>,
}

#[derive(Clone, Debug)]
enum Entry {
    All,
    /// A host name and its subdomains (`corp.local`, `.corp.local` and `*.corp.local` alike).
    Domain(String),
    Net(IpAddr, u8),
}

impl Bypass {
    /// Parses a comma- (or space-) separated list: `*`, host names and domain suffixes
    /// (`corp.local`, `.corp.local`, `*.corp.local`), IP addresses, CIDR ranges
    /// (`10.0.0.0/8`, `fd00::/8`), each optionally with `:port` (`[::1]:8080` for IPv6).
    pub fn parse(list: &str) -> Result<Self, String> {
        let mut bypass = Self::default();
        for item in list
            .split([',', ' ', '\t', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            bypass.entries.push(entry(item)?);
            bypass.given.push(item.to_owned());
        }
        Ok(bypass)
    }

    /// Whether a request to `host` (a name or an IP literal, IPv6 with or without brackets)
    /// on `port` goes direct.
    pub fn matches(&self, host: &str, port: u16) -> bool {
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim_end_matches('.')
            .to_ascii_lowercase();
        let ip: Option<IpAddr> = host.parse().ok();
        if host == "localhost"
            || host.ends_with(".localhost")
            || ip.is_some_and(|i| i.is_loopback())
        {
            return true;
        }
        self.entries.iter().any(|(e, p)| {
            p.is_none_or(|p| p == port)
                && match e {
                    Entry::All => true,
                    Entry::Domain(d) => {
                        host == *d
                            || (host.len() > d.len()
                                && host.ends_with(d.as_str())
                                && host.as_bytes()[host.len() - d.len() - 1] == b'.')
                    }
                    Entry::Net(net, bits) => ip.is_some_and(|ip| in_net(ip, *net, *bits)),
                }
        })
    }
}

fn entry(item: &str) -> Result<(Entry, Option<u16>), String> {
    let bad =
        || format!("--outbound-no-proxy: {item} is not a host, domain, IP address or CIDR range");
    if item == "*" {
        return Ok((Entry::All, None));
    }
    // [v6]:port, [v6], v6 (two colons or more), host:port, host.
    let (host, port) = if let Some(rest) = item.strip_prefix('[') {
        let (h, after) = rest.split_once(']').ok_or_else(bad)?;
        let port = match after.strip_prefix(':') {
            Some(p) => Some(p.parse::<u16>().map_err(|_| bad())?),
            None if after.is_empty() => None,
            None => return Err(bad()),
        };
        (h, port)
    } else if item.matches(':').count() >= 2 {
        (item, None)
    } else if let Some((h, p)) = item.rsplit_once(':') {
        (h, Some(p.parse::<u16>().map_err(|_| bad())?))
    } else {
        (item, None)
    };
    if let Some((net, bits)) = host.split_once('/') {
        let net: IpAddr = net.parse().map_err(|_| bad())?;
        let bits: u8 = bits.parse().map_err(|_| bad())?;
        let max = if net.is_ipv4() { 32 } else { 128 };
        if bits > max {
            return Err(bad());
        }
        return Ok((Entry::Net(net, bits), port));
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        let bits = if ip.is_ipv4() { 32 } else { 128 };
        return Ok((Entry::Net(ip, bits), port));
    }
    let domain = host
        .trim_start_matches('*')
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if domain.is_empty()
        || !domain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b'_')
    {
        return Err(bad());
    }
    Ok((Entry::Domain(domain), port))
}

fn in_net(ip: IpAddr, net: IpAddr, bits: u8) -> bool {
    match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(n)) => {
            let mask = u32::MAX.checked_shl(32 - u32::from(bits)).unwrap_or(0);
            u32::from(a) & mask == u32::from(n) & mask
        }
        (IpAddr::V6(a), IpAddr::V6(n)) => {
            let mask = u128::MAX.checked_shl(128 - u32::from(bits)).unwrap_or(0);
            u128::from(a) & mask == u128::from(n) & mask
        }
        // An IPv4 address mapped into IPv6 against an IPv4 range.
        (IpAddr::V6(a), IpAddr::V4(_)) => a
            .to_ipv4_mapped()
            .is_some_and(|a| in_net(IpAddr::V4(a), net, bits)),
        _ => false,
    }
}

/// What `--outbound-ca` and `--outbound-ca-system` say.
#[derive(Clone, Debug, Default)]
pub struct TrustOptions {
    /// PEM or DER files of CA certificates, or directories of them.
    pub ca: Vec<PathBuf>,
    /// Also trust the operating system's trust store.
    pub system: bool,
}

/// The root certificates of every outbound call, when they are more than Mozilla's.
#[derive(Clone)]
pub struct Roots {
    certs: Arc<Vec<ureq::tls::Certificate<'static>>>,
    mozilla: usize,
    system: usize,
    files: Vec<(PathBuf, usize)>,
}

impl std::fmt::Debug for Roots {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Roots")
            .field("mozilla", &self.mozilla)
            .field("system", &self.system)
            .field("files", &self.files)
            .finish()
    }
}

/// The files a `--outbound-ca` path stands for: itself, or a directory's `.pem`, `.crt`,
/// `.cer` and `.der` files in name order.
fn ca_files(path: &Path) -> Result<Vec<PathBuf>, String> {
    let shown = path.display();
    let meta = std::fs::metadata(path).map_err(|e| format!("--outbound-ca {shown}: {e}"))?;
    if !meta.is_dir() {
        return Ok(vec![path.to_owned()]);
    }
    let mut files = Vec::new();
    for entry in std::fs::read_dir(path).map_err(|e| format!("--outbound-ca {shown}: {e}"))? {
        let file = entry
            .map_err(|e| format!("--outbound-ca {shown}: {e}"))?
            .path();
        let ext = file
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        if file.is_file() && matches!(ext.as_deref(), Some("pem" | "crt" | "cer" | "der")) {
            files.push(file);
        }
    }
    if files.is_empty() {
        return Err(format!(
            "--outbound-ca {shown}: the directory has no .pem, .crt, .cer or .der file"
        ));
    }
    files.sort();
    Ok(files)
}

/// The CA certificates of one file, PEM (any number) or DER (one), each checked as webpki
/// checks a root: an error names the setting, the file and the certificate.
fn ca_certs(file: &Path) -> Result<Vec<ureq::tls::Certificate<'static>>, String> {
    let shown = file.display();
    let bytes = std::fs::read(file).map_err(|e| format!("--outbound-ca {shown}: {e}"))?;
    let pem = bytes.trim_ascii_start().starts_with(b"-----BEGIN");
    let certs: Vec<ureq::tls::Certificate<'static>> = if pem {
        let mut certs = Vec::new();
        for item in ureq::tls::parse_pem(&bytes) {
            match item {
                Ok(ureq::tls::PemItem::Certificate(c)) => certs.push(c),
                Ok(_) => {}
                Err(e) => return Err(format!("--outbound-ca {shown}: not readable as PEM: {e}")),
            }
        }
        certs
    } else {
        vec![ureq::tls::Certificate::from_der(&bytes).to_owned()]
    };
    if certs.is_empty() {
        return Err(format!(
            "--outbound-ca {shown}: no certificate in it (a PEM file needs \
             -----BEGIN CERTIFICATE-----)"
        ));
    }
    for (i, cert) in certs.iter().enumerate() {
        let mut store = rustls::RootCertStore::empty();
        if let Err(e) = store.add(rustls::pki_types::CertificateDer::from(cert.der().to_vec())) {
            let which = if certs.len() > 1 {
                format!("certificate {} of {}", i + 1, certs.len())
            } else {
                "the certificate".to_owned()
            };
            return Err(format!(
                "--outbound-ca {shown}: {which} is not a CA certificate webpki accepts: {e}"
            ));
        }
    }
    Ok(certs)
}

impl Roots {
    /// The roots of `options`: Mozilla's, then the operating system's with `system`, then the
    /// certificates of each `ca` path. `None` when there is nothing to add.
    pub fn from_options(options: &TrustOptions) -> Result<Option<Self>, String> {
        if options.ca.is_empty() && !options.system {
            return Ok(None);
        }
        let mut certs: Vec<ureq::tls::Certificate<'static>> =
            webpki_root_certs::TLS_SERVER_ROOT_CERTS
                .iter()
                .map(|c| ureq::tls::Certificate::from_der(c.as_ref()))
                .collect();
        let mozilla = certs.len();
        let mut system = 0;
        if options.system {
            let found = rustls_native_certs::load_native_certs();
            if found.certs.is_empty() {
                let why = found
                    .errors
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ");
                return Err(format!(
                    "--outbound-ca-system: no certificate found in the operating system's trust \
                     store{}",
                    if why.is_empty() {
                        String::new()
                    } else {
                        format!(" ({why})")
                    }
                ));
            }
            for cert in found.certs {
                // The store's own oddities are skipped, as rustls skips them.
                let mut store = rustls::RootCertStore::empty();
                if store.add(cert.clone()).is_ok() {
                    certs.push(ureq::tls::Certificate::from_der(cert.as_ref()).to_owned());
                    system += 1;
                }
            }
        }
        let mut files = Vec::new();
        for path in &options.ca {
            for file in ca_files(path)? {
                let found = ca_certs(&file)?;
                files.push((file, found.len()));
                certs.extend(found);
            }
        }
        Ok(Some(Self {
            certs: Arc::new(certs),
            mozilla,
            system,
            files,
        }))
    }

    /// The start-up log line: how many roots, from where.
    pub fn log_line(&self) -> String {
        let mut parts = vec![format!("{} from Mozilla", self.mozilla)];
        if self.system > 0 {
            parts.push(format!("{} from the system trust store", self.system));
        }
        for (file, n) in &self.files {
            parts.push(format!("{n} from {}", file.display()));
        }
        format!(
            "outbound TLS roots: {} (single sign-on, OTLP, replication, shapes git and reviews)",
            parts.join(", ")
        )
    }
}

static ROOTS: RwLock<Option<Arc<Vec<ureq::tls::Certificate<'static>>>>> = RwLock::new(None);

/// Makes every agent built from now on trust `roots` (or Mozilla's roots alone with `None`).
pub fn install_roots(roots: Option<Roots>) {
    *ROOTS.write_unpoisoned() = roots.map(|r| r.certs);
}

static ACTIVE: RwLock<Option<Arc<Outbound>>> = RwLock::new(None);

/// Makes every agent built from now on use `outbound` (or connect directly with `None`).
pub fn install(outbound: Option<Outbound>) {
    *ACTIVE.write_unpoisoned() = outbound.map(Arc::new);
}

/// The proxy in use, if any.
pub fn active() -> Option<Arc<Outbound>> {
    ACTIVE.read_unpoisoned().clone()
}

/// Adds the proxy in use, if any, to an agent's settings: the proxy itself, and a middleware
/// that sends the hosts of the bypass list direct and names the proxy in its errors.
pub(crate) fn apply(
    config: ureq::config::ConfigBuilder<ureq::typestate::AgentScope>,
) -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    let config = match ROOTS.read_unpoisoned().clone() {
        Some(certs) => config.tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::Specific(certs))
                .build(),
        ),
        None => config,
    };
    let Some(outbound) = active() else {
        return config.proxy(None);
    };
    config
        .proxy(Some(outbound.proxy.clone()))
        .middleware(ProxyMiddleware(outbound))
}

struct ProxyMiddleware(Arc<Outbound>);

impl ureq::middleware::Middleware for ProxyMiddleware {
    fn handle(
        &self,
        request: ureq::http::Request<ureq::SendBody>,
        next: ureq::middleware::MiddlewareNext,
    ) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
        use ureq::RequestExt;
        let uri = request.uri();
        let host = uri.host().unwrap_or("").to_owned();
        let port = uri
            .port_u16()
            .unwrap_or(if uri.scheme_str() == Some("https") {
                443
            } else {
                80
            });
        if self.0.bypass.matches(&host, port) {
            let request = match request.middleware_config() {
                Some(c) => c.proxy(None).build(),
                None => unreachable!("a middleware's request has its agent"),
            };
            return next.handle(request);
        }
        next.handle(request)
            .map_err(|e| proxy_error(&self.0, &host, e))
    }
}

/// `e`, from a request to `host` through the proxy, with the proxy named when it is the
/// proxy that failed: it could not be reached, refused the tunnel, or asked for credentials.
fn proxy_error(outbound: &Outbound, host: &str, e: ureq::Error) -> ureq::Error {
    let hint = |what: String| {
        ureq::Error::ConnectProxyFailed(format!(
            "{what} (outbound proxy {}, for {host}: check the proxy's address and credentials, \
             or add {host} to --outbound-no-proxy if it should be reached directly)",
            outbound.shown
        ))
    };
    match e {
        ureq::Error::ConnectProxyFailed(reason) if reason.contains("407") => hint(format!(
            "the proxy asks for credentials or refused them ({reason})"
        )),
        ureq::Error::ConnectProxyFailed(reason) => hint(reason),
        ureq::Error::Io(io)
            if matches!(
                io.kind(),
                std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::ConnectionReset
            ) =>
        {
            hint(format!("could not connect to the proxy: {io}"))
        }
        ureq::Error::HostNotFound => hint("the proxy's host name does not resolve".into()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    /// rustls' provider on *ring* (#1151). rustls 0.23.48 deprecates `ring::default_provider` for
    /// lacking post-quantum key exchange and names no other way to build it: the build keeps *ring*
    /// (aws-lc-rs would be a new dependency), so the deprecation is allowed here, once.
    #[allow(deprecated)]
    fn ring_provider() -> rustls::crypto::CryptoProvider {
        rustls::crypto::ring::default_provider()
    }

    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |k| map.get(k).cloned()
    }

    fn options(proxy: Option<&str>, no_proxy: Option<&str>) -> ProxyOptions {
        ProxyOptions {
            proxy: proxy.map(str::to_owned),
            no_proxy: no_proxy.map(str::to_owned),
            password: None,
        }
    }

    #[test]
    fn off_unless_asked_even_with_the_variables_set() {
        let vars = env(&[("HTTPS_PROXY", "http://proxy:8080")]);
        assert!(
            Outbound::from_options(&options(None, None), &vars)
                .unwrap()
                .is_none()
        );
        assert!(
            Outbound::from_options(&options(Some("off"), None), &vars)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn env_reads_the_variables_in_order_and_no_proxy() {
        let vars = env(&[
            ("http_proxy", "http://plain:3128"),
            ("ALL_PROXY", "http://all:3128"),
            ("no_proxy", ".corp.local,10.0.0.0/8"),
        ]);
        let o = Outbound::from_options(&options(Some("env"), None), &vars)
            .unwrap()
            .unwrap();
        assert_eq!(o.shown(), "http://all:3128");
        assert!(o.bypass().matches("git.corp.local", 443));
        assert!(o.bypass().matches("10.1.2.3", 443));
        let vars = env(&[
            ("HTTPS_PROXY", "proxy.corp:8080"),
            ("NO_PROXY", "corp.local"),
        ]);
        let o = Outbound::from_options(&options(Some("env"), Some("other.example")), &vars)
            .unwrap()
            .unwrap();
        assert_eq!(o.shown(), "http://proxy.corp:8080");
        assert!(
            !o.bypass().matches("corp.local", 443),
            "the option wins over NO_PROXY"
        );
        assert!(o.bypass().matches("other.example", 443));
        let err = Outbound::from_options(&options(Some("env"), None), env(&[])).unwrap_err();
        assert!(err.contains("HTTPS_PROXY"), "{err}");
    }

    #[test]
    fn credentials_are_never_shown() {
        let o = Outbound::from_options(
            &options(Some("http://alice:s%40cret@proxy.corp:8080"), None),
            env(&[]),
        )
        .unwrap()
        .unwrap();
        assert_eq!(o.shown(), "http://alice:***@proxy.corp:8080");
        assert_eq!(o.proxy.username(), Some("alice"));
        assert_eq!(o.proxy.password(), Some("s@cret"));
        assert!(!o.log_line().contains("cret"));
        assert!(!format!("{o:?}").contains("cret"));
        // A password from a file or variable wins over the URL's.
        let o = Outbound::from_options(
            &ProxyOptions {
                proxy: Some("http://alice@proxy.corp:8080".into()),
                no_proxy: None,
                password: Some("from-file".into()),
            },
            env(&[]),
        )
        .unwrap()
        .unwrap();
        assert_eq!(o.proxy.password(), Some("from-file"));
        let err = Outbound::from_options(
            &ProxyOptions {
                proxy: Some("http://proxy.corp:8080".into()),
                no_proxy: None,
                password: Some("x".into()),
            },
            env(&[]),
        )
        .unwrap_err();
        assert!(err.contains("user name"), "{err}");
        let err = Outbound::from_options(
            &options(Some("socks4://bob:hunter2@proxy:1080"), None),
            env(&[]),
        )
        .unwrap_err();
        assert!(
            !err.contains("hunter2") && err.contains("bob:***@proxy:1080"),
            "{err}"
        );
    }

    #[test]
    fn bypass_forms() {
        let b = Bypass::parse(
            "corp.local, .example.org,*.svc.cluster.local ,10.0.0.0/8,192.168.1.7, fd00::/8, \
             [2001:db8::1]:8443, metrics.internal:4318",
        )
        .unwrap();
        for (host, port, direct) in [
            ("localhost", 443, true),
            ("127.0.0.53", 443, true),
            ("::1", 443, true),
            ("[::1]", 443, true),
            ("corp.local", 443, true),
            ("git.corp.local", 443, true),
            ("GIT.Corp.Local", 443, true),
            ("notcorp.local", 443, false),
            ("example.org", 443, true),
            ("www.example.org", 443, true),
            ("api.svc.cluster.local", 443, true),
            ("10.20.30.40", 443, true),
            ("11.0.0.1", 443, false),
            ("192.168.1.7", 80, true),
            ("192.168.1.8", 80, false),
            ("fd12::5", 443, true),
            ("2001:db8::1", 8443, true),
            ("2001:db8::1", 443, false),
            ("metrics.internal", 4318, true),
            ("metrics.internal", 443, false),
            ("login.microsoftonline.com", 443, false),
        ] {
            assert_eq!(b.matches(host, port), direct, "{host}:{port}");
        }
        assert!(Bypass::parse("*").unwrap().matches("anything.example", 1));
        assert!(Bypass::parse("").unwrap().matches("localhost", 1));
        assert!(!Bypass::parse("").unwrap().matches("example.org", 443));
        for bad in ["10.0.0.0/33", "host:port", "exa mple/x", "[::1"] {
            assert!(Bypass::parse(bad).is_err(), "{bad}");
        }
    }

    /// A forward proxy on a local port that answers CONNECT (after checking the Basic
    /// credentials, base64-encoded, if any are expected) and then plays the target server in the tunnel. It
    /// records each request line it saw.
    fn fake_proxy(
        credentials: Option<&'static str>,
    ) -> (u16, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = Vec::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    head.push(line.trim_end().to_owned());
                }
                let Some(first) = head.first().cloned() else {
                    continue;
                };
                log.lock().unwrap().push(first.clone());
                let mut out = stream;
                if !first.starts_with("CONNECT ") {
                    // A direct request: answer it as the target would.
                    let _ = out.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\ndirect",
                    );
                    continue;
                }
                let auth = head
                    .iter()
                    .find_map(|h| h.strip_prefix("Proxy-Authorization: Basic "))
                    .map(str::to_owned);
                if let Some(expected) = credentials {
                    let want = expected;
                    if auth.as_deref() != Some(want) {
                        let _ = out.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"test\"\r\nContent-Length: 0\r\n\r\n");
                        continue;
                    }
                }
                let _ = out.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n");
                // The request in the tunnel.
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if !line.contains(':') {
                        log.lock()
                            .unwrap()
                            .push(format!("tunnel: {}", line.trim_end()));
                    }
                }
                let _ = out.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\ntunnel!",
                );
            }
        });
        (port, seen)
    }

    fn get(url: &str) -> Result<String, String> {
        let agent: ureq::Agent = crate::http_config()
            .timeout_global(Some(std::time::Duration::from_secs(10)))
            .build()
            .into();
        agent
            .get(url)
            .call()
            .map_err(|e| e.to_string())?
            .body_mut()
            .read_to_string()
            .map_err(|e| e.to_string())
    }

    /// The agents of [`crate::http_config`]: direct without the setting; with it, a CONNECT
    /// tunnel through the proxy with Basic credentials, a clear error for a 407 and for a
    /// proxy that is down, and direct for the bypass list. One test, since the setting is
    /// global to the process.
    /// The proxy and the roots are global to the process: one test at a time changes them.
    static GLOBAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn agents_go_through_the_proxy_only_when_set() {
        let _one = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        let (port, seen) = fake_proxy(Some("YWxpY2U6czNjcmV0")); // alice:s3cret
        let proxy_url = |userinfo: &str| format!("http://{userinfo}127.0.0.1:{port}");
        let set = |url: String, no_proxy: Option<&str>| {
            install(Outbound::from_options(&options(Some(&url), no_proxy), env(&[])).unwrap())
        };
        // Off: a direct request (to the fake proxy's port, which answers it as a server).
        install(None);
        assert_eq!(
            get(&format!("http://127.0.0.1:{port}/x")).unwrap(),
            "direct"
        );
        // Through the proxy, with its credentials: CONNECT, then the request in the tunnel.
        set(proxy_url("alice:s3cret@"), None);
        assert_eq!(
            get("http://sso.example.test/.well-known/openid-configuration").unwrap(),
            "tunnel!"
        );
        {
            let seen = seen.lock().unwrap();
            assert!(
                seen.contains(&"CONNECT sso.example.test:80 HTTP/1.1".to_owned()),
                "{seen:?}"
            );
            assert!(
                seen.iter()
                    .any(|l| l.starts_with("tunnel: GET /.well-known/openid-configuration")),
                "{seen:?}"
            );
        }
        // Wrong credentials: the error names the proxy (without the password) and the cause.
        set(proxy_url("alice:wrong@"), None);
        let err = get("http://sso.example.test/").unwrap_err();
        assert!(err.contains("407") && err.contains("credentials"), "{err}");
        assert!(
            err.contains(&format!("http://alice:***@127.0.0.1:{port}")) && !err.contains("wrong"),
            "{err}"
        );
        // The bypass list: straight to the host, no CONNECT.
        set(proxy_url("alice:s3cret@"), Some("127.0.0.0/8"));
        let before = seen.lock().unwrap().len();
        assert_eq!(
            get(&format!("http://127.0.0.1:{port}/y")).unwrap(),
            "direct"
        );
        assert_eq!(seen.lock().unwrap()[before], "GET /y HTTP/1.1");
        // A proxy that is down.
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        set(format!("http://127.0.0.1:{closed}"), None);
        let err = get("http://sso.example.test/").unwrap_err();
        assert!(
            err.contains(&format!("outbound proxy http://127.0.0.1:{closed}")),
            "{err}"
        );
        install(None);
    }

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/tls-fixtures")
            .join(name)
    }

    /// A TLS-inspecting proxy on a local port: it answers CONNECT, then ends the tunnel's TLS
    /// itself with a certificate for sso.example.test from its own CA, proxy-ca.pem (as such a proxy re-signs every site) and
    /// answers the request in it.
    fn intercepting_proxy() -> u16 {
        use rustls::pki_types::pem::PemObject;
        use std::io::{BufRead, BufReader, Read, Write};
        let certs: Vec<_> =
            rustls::pki_types::CertificateDer::pem_file_iter(fixture("proxy-site.pem"))
                .unwrap()
                .map(Result::unwrap)
                .collect();
        let key =
            rustls::pki_types::PrivateKeyDer::from_pem_file(fixture("proxy-site.key")).unwrap();
        let config = Arc::new(
            rustls::ServerConfig::builder_with_provider(Arc::new(ring_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(certs, key)
                .unwrap(),
        );
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let config = config.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                            break;
                        }
                    }
                    let mut out = stream;
                    if out
                        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                        .is_err()
                    {
                        return;
                    }
                    let mut conn = rustls::ServerConnection::new(config).unwrap();
                    let mut tls = rustls::Stream::new(&mut conn, &mut out);
                    let mut buf = [0u8; 4096];
                    let mut seen = Vec::new();
                    while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                        match tls.read(&mut buf) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => seen.extend_from_slice(&buf[..n]),
                        }
                    }
                    let _ = tls.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\ninspected",
                    );
                    let _ = tls.flush();
                    tls.conn.send_close_notify();
                    let _ = tls.flush();
                });
            }
        });
        port
    }

    /// `--outbound-ca`: through a TLS-inspecting proxy, HTTPS fails on Mozilla's roots alone
    /// and works with the proxy's CA added; a directory works as the file does, and a file
    /// without a usable CA certificate is an error that names the setting and the file.
    #[test]
    fn extra_cas_let_https_through_an_inspecting_proxy() {
        let _one = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        let port = intercepting_proxy();
        install(
            Outbound::from_options(
                &options(Some(&format!("http://127.0.0.1:{port}")), None),
                env(&[]),
            )
            .unwrap(),
        );
        install_roots(None);
        let err = get("https://sso.example.test/").unwrap_err();
        assert!(err.contains("UnknownIssuer"), "{err}");
        let roots = |ca: Vec<PathBuf>| Roots::from_options(&TrustOptions { ca, system: false });
        let with_file = roots(vec![fixture("proxy-ca.pem")]).unwrap().unwrap();
        assert!(
            with_file.log_line().contains("1 from "),
            "{}",
            with_file.log_line()
        );
        assert!(with_file.mozilla > 100);
        install_roots(Some(with_file));
        assert_eq!(get("https://sso.example.test/").unwrap(), "inspected");
        // Another CA does not do.
        install_roots(Some(roots(vec![fixture("ca2.pem")]).unwrap().unwrap()));
        let err = get("https://sso.example.test/").unwrap_err();
        assert!(err.contains("UnknownIssuer"), "{err}");
        // A directory: each .pem, .crt, .cer and .der file in it.
        let dir = tripletrail_testdir::tempdir("outbound-ca");
        std::fs::copy(fixture("proxy-ca.pem"), dir.path().join("corp.crt")).unwrap();
        std::fs::write(dir.path().join("notes.txt"), "not a certificate").unwrap();
        let from_dir = roots(vec![dir.path().to_owned()]).unwrap().unwrap();
        assert_eq!(from_dir.files.len(), 1);
        install_roots(Some(from_dir));
        assert_eq!(get("https://sso.example.test/").unwrap(), "inspected");
        install_roots(None);
        install(None);
        // Errors name the setting and the file.
        let bad = dir.path().join("bad.pem");
        std::fs::write(
            &bad,
            "-----BEGIN CERTIFICATE-----\nTUlJQm9ndXM=\n-----END CERTIFICATE-----\n",
        )
        .unwrap();
        let err = roots(vec![bad.clone()]).unwrap_err();
        assert!(
            err.starts_with("--outbound-ca ")
                && err.contains(&bad.display().to_string())
                && err.contains("BadEncoding"),
            "{err}"
        );
        let err = roots(vec![dir.path().join("notes.txt")]).unwrap_err();
        assert!(err.contains("BadEncoding"), "{err}");
        let empty = dir.path().join("empty.pem");
        std::fs::write(
            &empty,
            "-----BEGIN PRIVATE KEY-----\nAA==\n-----END PRIVATE KEY-----\n",
        )
        .unwrap();
        let err = roots(vec![empty]).unwrap_err();
        assert!(err.contains("no certificate"), "{err}");
        let err = roots(vec![dir.path().join("missing.pem")]).unwrap_err();
        assert!(err.contains("missing.pem"), "{err}");
        assert!(roots(Vec::new()).unwrap().is_none());
        // The operating system's store, beside Mozilla's (the CI runners and this image have one).
        let system = Roots::from_options(&TrustOptions {
            ca: Vec::new(),
            system: true,
        })
        .unwrap()
        .unwrap();
        assert!(system.system > 0, "{system:?}");
        assert!(system.log_line().contains("from the system trust store"));
    }

    /// A SOCKS5 proxy on a local port, without authentication or with `user`/`pass`: it
    /// records the address each CONNECT asks for (a name with socks5h, an IP address with
    /// socks5) and then plays the target server.
    fn socks5_proxy(
        credentials: Option<(&'static str, &'static str)>,
    ) -> (u16, Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let mut head = [0u8; 2];
                if s.read_exact(&mut head).is_err() || head[0] != 5 {
                    continue;
                }
                let mut methods = vec![0u8; usize::from(head[1])];
                s.read_exact(&mut methods).unwrap();
                if let Some((user, pass)) = credentials {
                    if !methods.contains(&2) {
                        let _ = s.write_all(&[5, 0xff]);
                        continue;
                    }
                    s.write_all(&[5, 2]).unwrap();
                    let mut ver_len = [0u8; 2];
                    s.read_exact(&mut ver_len).unwrap();
                    let mut u = vec![0u8; usize::from(ver_len[1])];
                    s.read_exact(&mut u).unwrap();
                    let mut plen = [0u8; 1];
                    s.read_exact(&mut plen).unwrap();
                    let mut p = vec![0u8; usize::from(plen[0])];
                    s.read_exact(&mut p).unwrap();
                    let ok = u == user.as_bytes() && p == pass.as_bytes();
                    s.write_all(&[1, if ok { 0 } else { 1 }]).unwrap();
                    if !ok {
                        continue;
                    }
                } else {
                    s.write_all(&[5, 0]).unwrap();
                }
                let mut req = [0u8; 4];
                s.read_exact(&mut req).unwrap();
                let target = match req[3] {
                    1 => {
                        let mut a = [0u8; 4];
                        s.read_exact(&mut a).unwrap();
                        std::net::Ipv4Addr::from(a).to_string()
                    }
                    3 => {
                        let mut len = [0u8; 1];
                        s.read_exact(&mut len).unwrap();
                        let mut name = vec![0u8; usize::from(len[0])];
                        s.read_exact(&mut name).unwrap();
                        String::from_utf8(name).unwrap()
                    }
                    _ => {
                        let mut a = [0u8; 16];
                        s.read_exact(&mut a).unwrap();
                        std::net::Ipv6Addr::from(a).to_string()
                    }
                };
                let mut p = [0u8; 2];
                s.read_exact(&mut p).unwrap();
                log.lock()
                    .unwrap()
                    .push(format!("{target}:{}", u16::from_be_bytes(p)));
                s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
                let mut reader = BufReader::new(s.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                let _ = s.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nsocks",
                );
            }
        });
        (port, seen)
    }

    /// `socks5h://` hands the proxy the host name, `socks5://` the address resolved here, and
    /// a user name and password in the URL authenticate (RFC 1929).
    #[test]
    fn agents_go_through_a_socks5_proxy() {
        let _one = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        let (port, seen) = socks5_proxy(None);
        let set = |url: String| {
            install(Outbound::from_options(&options(Some(&url), None), env(&[])).unwrap())
        };
        set(format!("socks5h://127.0.0.1:{port}"));
        assert_eq!(get("http://sso.example.test/x").unwrap(), "socks");
        assert_eq!(seen.lock().unwrap().last().unwrap(), "sso.example.test:80");
        set(format!("socks5://127.0.0.1:{port}"));
        assert_eq!(
            active().unwrap().shown(),
            format!("socks5://127.0.0.1:{port}")
        );
        assert_eq!(get("http://10.9.8.7:81/").unwrap(), "socks");
        assert_eq!(seen.lock().unwrap().last().unwrap(), "10.9.8.7:81");
        let (port, seen) = socks5_proxy(Some(("alice", "s3cret")));
        set(format!("socks5h://alice:s3cret@127.0.0.1:{port}"));
        assert_eq!(get("http://sso.example.test:8080/").unwrap(), "socks");
        assert_eq!(
            seen.lock().unwrap().last().unwrap(),
            "sso.example.test:8080"
        );
        set(format!("socks5h://alice:wrong@127.0.0.1:{port}"));
        let err = get("http://sso.example.test/").unwrap_err();
        assert!(!err.contains("wrong"), "{err}");
        install(None);
    }
}

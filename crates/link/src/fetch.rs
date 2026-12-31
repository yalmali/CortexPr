//! Reads an address on the internet that the user chose: a feed, a calendar,
//! or the page of one.
//!
//! What comes back is untrusted. A site must not lead this computer to
//! programs in the user's own network, by its name or by a redirect, so only
//! public addresses are asked. The user can still type a local one.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use cortex_core::{CortexError, Result};
use url::{Host, Url};

use crate::wire::Wire;
use crate::{Head, Piece, Reply};

const CONNECT_TIME: Duration = Duration::from_secs(8);
const WHOLE_TIME: Duration = Duration::from_secs(30);
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
/// Longest pause that a site can ask for.
const MAX_WAIT: Duration = Duration::from_secs(24 * 3600);

/// What the site said last time, so that it need not send the same again.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Known {
    pub etag: String,
    pub modified: String,
}

#[derive(Debug)]
pub struct Page {
    /// Where it was in the end.
    pub address: String,
    pub body: Vec<u8>,
    pub known: Known,
}

#[derive(Debug)]
pub enum Fetched {
    /// Nothing changed since.
    Same,
    Page(Page),
    /// Another answer than the content, with the pause that the site wants.
    Refused {
        status: u16,
        wait: Option<Duration>,
    },
}

/// The address as it is stored; `https://` is assumed.
pub fn clean(address: &str) -> Result<Url> {
    let address = address.trim();
    // Links of feeds and calendars that are meant for a program.
    let rest = ["feed://", "webcal://", "webcals://"]
        .iter()
        .find_map(|scheme| address.strip_prefix(scheme));
    let full = match rest {
        Some(rest) => format!("https://{rest}"),
        None if address.contains("://") => address.to_string(),
        None => format!("https://{address}"),
    };
    let wrong = || CortexError::invalid("this is not an address of the internet");
    let url = Url::parse(&full).map_err(|_| wrong())?;
    let named = matches!(url.scheme(), "http" | "https") && url.host().is_some();
    if !named || !url.username().is_empty() || url.password().is_some() {
        return Err(wrong());
    }
    Ok(url)
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        || a == 0
        || a >= 224
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b == 18 || b == 19)))
}

fn is_public(ip: IpAddr) -> bool {
    let ip = match ip {
        IpAddr::V4(ip) => return is_public_v4(ip),
        IpAddr::V6(ip) => ip,
    };
    let s = ip.segments();
    let inner = |high: u16, low: u16| {
        let ([a, b], [c, d]) = (high.to_be_bytes(), low.to_be_bytes());
        is_public_v4(Ipv4Addr::new(a, b, c, d))
    };
    // Addresses that carry one of the older kind.
    if s[..5] == [0; 5] && s[5] == 0xffff || s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        return inner(s[6], s[7]);
    }
    if s[0] == 0x2002 {
        return inner(s[1], s[2]);
    }
    // 2000::/3 is what is given out for the internet.
    s[0] & 0xe000 == 0x2000 && s[..2] != [0x2001, 0xdb8]
}

/// Whether the address itself says that it is in the user's own network.
pub fn is_local(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => !is_public(ip.into()),
        Some(Host::Ipv6(ip)) => !is_public(ip.into()),
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            !name.contains('.')
                || [".local", ".lan", ".internal", ".home.arpa", ".localhost"]
                    .iter()
                    .any(|end| name.ends_with(end))
        }
        None => false,
    }
}

pub(crate) fn sockets(url: &Url, local: bool) -> Result<Vec<SocketAddr>> {
    let host = url.host_str().unwrap_or_default();
    let port = url.port_or_known_default().unwrap_or(443);
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let found: Vec<SocketAddr> = (bare, port)
        .to_socket_addrs()
        .map_err(|_| {
            CortexError::Unavailable(format!("{host} was not found; is this computer online?"))
        })?
        .collect();
    // Exactly these are connected to, so a second look cannot differ.
    let usable: Vec<_> = found
        .iter()
        .filter(|a| local || is_public(a.ip()))
        .copied()
        .collect();
    if usable.is_empty() {
        return Err(CortexError::security(format!(
            "{host} leads into the local network"
        )));
    }
    Ok(usable)
}

fn site_error(error: CortexError) -> CortexError {
    match error {
        CortexError::Security(_) => error,
        _ => CortexError::Unavailable("the site does not answer, or not completely".into()),
    }
}

/// What a request says besides the address. Empty values are left out.
pub(crate) struct Asked<'a> {
    pub agent: &'a str,
    pub accept: &'a str,
    pub lines: &'a [(&'a str, &'a str)],
}

const READER: &str = "Mozilla/5.0 (compatible; Cortex feed reader)";

/// One request without following where it leads.
pub(crate) fn get_once(url: &Url, local: bool, asked: &Asked) -> Result<(u16, Vec<u8>)> {
    let (head, body) = one(url, local, asked)?;
    Ok((head.status, body))
}

fn one(url: &Url, local: bool, asked: &Asked) -> Result<(Head, Vec<u8>)> {
    let mut body = Vec::new();
    let head = pour(url, local, asked, WHOLE_TIME, &mut |_, bytes| {
        body.extend_from_slice(bytes);
        if body.len() > MAX_BYTES {
            return Err(too_large());
        }
        Ok(())
    })?;
    Ok((head, body))
}

fn too_large() -> CortexError {
    CortexError::Unavailable("what the site sends is too large".into())
}

/// One request; `take` gets the status and each piece of the content.
fn pour(
    url: &Url,
    local: bool,
    asked: &Asked,
    time: Duration,
    take: &mut dyn FnMut(u16, &[u8]) -> Result<()>,
) -> Result<Head> {
    let host = url.host_str().unwrap_or_default();
    let name = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    };
    let stream = sockets(url, local)?
        .iter()
        .find_map(|a| TcpStream::connect_timeout(a, CONNECT_TIME).ok())
        .ok_or_else(|| CortexError::Unavailable(format!("nothing answers at {name}")))?;
    stream.set_write_timeout(Some(WHOLE_TIME))?;
    stream.set_read_timeout(Some(WHOLE_TIME))?;
    let mut stream = match (url.scheme(), url.host()) {
        ("https", Some(host)) => Wire::encrypted(stream, &host.to_owned())?,
        _ => Wire::Plain(stream),
    };
    let query = url.query().map(|q| format!("?{q}")).unwrap_or_default();
    let mut head = format!(
        "GET {}{query} HTTP/1.1\r\nHost: {name}\r\nUser-Agent: {}\r\nAccept: {}\r\nAccept-Encoding: identity\r\nConnection: close\r\n",
        url.path(),
        asked.agent,
        asked.accept
    );
    for (line, value) in asked.lines {
        // It can come from the site; it must not become a line of its own.
        if !value.is_empty() && value.bytes().all(|b| (b' '..=b'~').contains(&b)) {
            head.push_str(&format!("{line}: {value}\r\n"));
        }
    }
    head.push_str("\r\n");
    use std::io::Write;
    stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.flush())
        .map_err(crate::broken)
        .map_err(site_error)?;
    let mut reply = Reply::new(stream);
    let deadline = Instant::now() + time;
    loop {
        // A site that sends nothing for long is given up before the end.
        let left = crate::left(deadline).map_err(site_error)?.min(WHOLE_TIME);
        match reply.next(left).map_err(site_error)? {
            Piece::Some(bytes) => {
                let head = reply.head.as_ref().ok_or_else(crate::unreadable)?;
                take(head.status, &bytes)?;
            }
            Piece::Quiet => return Err(site_error(crate::too_slow())),
            Piece::End => break,
        }
    }
    reply.head.take().ok_or_else(crate::unreadable)
}

/// Pour a file of at most `most` bytes into `to`. The caller checks what it is.
pub fn download(address: &str, most: u64, to: &mut dyn std::io::Write) -> Result<()> {
    match try_download(address, most, to)? {
        200 => Ok(()),
        status => Err(CortexError::Unavailable(format!(
            "the site answers {status}"
        ))),
    }
}

/// The same; gives the answer of the site, which only sent the file with 200.
pub fn try_download(address: &str, most: u64, to: &mut dyn std::io::Write) -> Result<u16> {
    const TIME: Duration = Duration::from_secs(30 * 60);
    let mut url = clean(address)?;
    let mut local = is_local(&url);
    for _ in 0..=MAX_REDIRECTS {
        if url.scheme() != "https" && !local {
            return Err(CortexError::security("programs only come over https://"));
        }
        let asked = Asked {
            agent: "cortex",
            accept: "*/*",
            lines: &[],
        };
        let mut left = most;
        let head = pour(&url, local, &asked, TIME, &mut |status, bytes| {
            if status == 200 {
                left = left.checked_sub(bytes.len() as u64).ok_or_else(too_large)?;
                to.write_all(bytes)?;
            }
            Ok(())
        })?;
        match head.status {
            301 | 302 | 303 | 307 | 308 => (url, local) = leads_to(&url, local, &head)?,
            status => return Ok(status),
        }
    }
    Err(CortexError::Unavailable("the site leads in circles".into()))
}

fn leads_to(url: &Url, local: bool, head: &Head) -> Result<(Url, bool)> {
    let to = head.value("location").and_then(|to| url.join(to).ok());
    let to = to.and_then(|to| clean(to.as_str()).ok()).ok_or_else(|| {
        CortexError::Unavailable("the site leads to an address that is not one".into())
    })?;
    let local = local && to.origin() == url.origin();
    Ok((to, local))
}

/// Read an address, unless it is still as `known`.
pub fn fetch(address: &str, known: &Known) -> Result<Fetched> {
    let mut url = clean(address)?;
    // Only the address that the user typed can be a local one.
    let mut local = is_local(&url);
    for _ in 0..=MAX_REDIRECTS {
        let asked = Asked {
            agent: READER,
            accept: "application/atom+xml, application/rss+xml, application/feed+json, \
                     text/calendar, */*;q=0.8",
            lines: &[
                ("If-None-Match", &known.etag),
                ("If-Modified-Since", &known.modified),
            ],
        };
        let (head, body) = one(&url, local, &asked)?;
        match head.status {
            200 => {
                let line = |name| head.value(name).unwrap_or_default().to_string();
                return Ok(Fetched::Page(Page {
                    address: url.to_string(),
                    body,
                    known: Known {
                        etag: line("etag"),
                        modified: line("last-modified"),
                    },
                }));
            }
            304 => return Ok(Fetched::Same),
            301 | 302 | 303 | 307 | 308 => (url, local) = leads_to(&url, local, &head)?,
            status => {
                let wait = head.value("retry-after").and_then(|v| v.parse().ok());
                return Ok(Fetched::Refused {
                    status,
                    wait: wait.map(|s| Duration::from_secs(s).min(MAX_WAIT)),
                });
            }
        }
    }
    Err(CortexError::Unavailable("the site leads in circles".into()))
}

/// Send a short text to an address that the user chose, as `ntfy` takes it.
pub fn notify(address: &str, text: &str) -> Result<()> {
    let url = clean(address)?;
    let host = url.host_str().unwrap_or_default().to_string();
    let local = is_local(&url);
    let stream = sockets(&url, local)?
        .iter()
        .find_map(|a| TcpStream::connect_timeout(a, CONNECT_TIME).ok())
        .ok_or_else(|| CortexError::Unavailable(format!("nothing answers at {host}")))?;
    stream.set_write_timeout(Some(WHOLE_TIME))?;
    stream.set_read_timeout(Some(WHOLE_TIME))?;
    let mut stream = match (url.scheme(), url.host()) {
        ("https", Some(host)) => Wire::encrypted(stream, &host.to_owned())?,
        _ if local => Wire::Plain(stream),
        _ => {
            return Err(CortexError::security(
                "notices only go to another network over https://",
            ));
        }
    };
    let name = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    };
    let request = format!(
        "POST {} HTTP/1.1\r\nHost: {name}\r\nUser-Agent: cortex\r\nContent-Type: text/plain; \
         charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        url.path(),
        text.len()
    );
    use std::io::Write;
    stream
        .write_all(request.as_bytes())
        .and_then(|()| stream.flush())
        .map_err(crate::broken)
        .map_err(site_error)?;
    let reply = Reply::new(stream);
    let (status, _) = reply.all(Instant::now() + WHOLE_TIME).map_err(site_error)?;
    match status {
        200..=299 => Ok(()),
        _ => Err(CortexError::Unavailable(format!(
            "the address answered {status}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_cannot_lead_into_the_local_network() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "192.168.1.1",
            "169.254.169.254",
            "100.100.1.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:192.168.1.1",
            "64:ff9b::a00:1",
            "2002:c0a8:101::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["93.184.216.34", "2606:4700::1111"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
        let public_name = clean("https://example.com/feed").unwrap();
        assert!(!is_local(&public_name));
        for typed in [
            "http://192.168.1.5/feed",
            "nas.local/feed",
            "http://localhost:1",
        ] {
            assert!(is_local(&clean(typed).unwrap()), "{typed}");
        }
        // A public name whose address is a local one.
        let named = clean("http://localtest.invalid/").unwrap();
        assert!(!is_local(&named));
    }

    #[test]
    fn addresses_are_completed_and_others_refused() {
        assert_eq!(
            clean(" example.com/a ").unwrap().as_str(),
            "https://example.com/a"
        );
        assert_eq!(
            clean("webcal://example.com/a.ics").unwrap().as_str(),
            "https://example.com/a.ics"
        );
        for wrong in [
            "file:///etc/passwd",
            "https://me:pw@example.com",
            "",
            "ftp://x.org",
        ] {
            assert!(clean(wrong).is_err(), "{wrong}");
        }
    }
}

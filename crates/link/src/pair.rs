//! The connection from a computer to its Cortex server.
//!
//! The server makes its own certificate, which no authority vouches for. The
//! code that the owner carries from the server to the computer names the key
//! of that certificate, so nobody in between can take the server's place, not
//! even at the first connection. The code also signs the computer in, once and
//! for some minutes. From then on the computer has a secret of its own, which
//! the server can take back.
//!
//! The key names the server, not its address: that may change.

use std::fmt;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cortex_core::server_task::SERVERS_FILE;
use cortex_core::{CortexError, Result};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme,
    StreamOwned,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::client::Client;

/// Port of the server for other computers.
pub const PORT: u16 = 47_616;
const START: &str = "cortex1";
const CONNECT_TIME: Duration = Duration::from_secs(3);
/// The longest that one answer takes: the server tries a model with a key.
const ANSWER_TIME: Duration = Duration::from_secs(60);
const MAX_HEAD: usize = 16 * 1024;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn is_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A name or number of a computer, without a port.
pub fn is_host(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 253
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'_'))
}

/// What names the key of a certificate.
pub fn pin_of(certificate: &CertificateDer<'_>) -> std::result::Result<String, rustls::Error> {
    let parsed = rustls::server::ParsedCertificate::try_from(certificate)?;
    Ok(hex(&Sha256::digest(parsed.subject_public_key_info())))
}

/// Where a server is and how it is recognised.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    /// Tried one after the other.
    pub hosts: Vec<String>,
    pub port: u16,
    pub pin: String,
}

/// What the owner carries to the computer.
#[derive(Debug, Clone, PartialEq)]
pub struct Code {
    pub place: Place,
    /// Signs in one computer, once.
    pub link: String,
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Place { hosts, port, pin } = &self.place;
        write!(f, "{START}/{}/{port}/{pin}/{}", hosts.join(","), self.link)
    }
}

impl std::str::FromStr for Code {
    type Err = CortexError;

    fn from_str(text: &str) -> Result<Self> {
        let parts: Vec<&str> = text.trim().split('/').collect();
        if let [start, ..] = parts.as_slice()
            && *start != START
            && start.starts_with("cortex")
        {
            return Err(CortexError::invalid(
                "this code comes from another version; update Cortex here and on the server",
            ));
        }
        let wrong = || CortexError::invalid("this is not a whole code of a Cortex server");
        let [_, hosts, port, pin, link] = parts.as_slice() else {
            return Err(wrong());
        };
        let hosts: Vec<String> = hosts.split(',').map(str::to_string).collect();
        if !hosts.iter().all(|h| is_host(h)) || !is_hex(pin) || !is_hex(link) {
            return Err(wrong());
        }
        Ok(Self {
            place: Place {
                hosts,
                port: port.parse().map_err(|_| wrong())?,
                pin: pin.to_string(),
            },
            link: link.to_string(),
        })
    }
}

/// Accepts one key and no other, whoever vouches for it.
#[derive(Debug)]
struct Pinned {
    pin: String,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        if pin_of(certificate)? == self.pin {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(CertificateError::ApplicationVerificationFailure.into())
        }
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("only TLS 1.3 is spoken".into()))
    }

    /// Without this, a copy of the certificate would be enough to pass.
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        let known = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, certificate, signed, known)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub(crate) type Encrypted = StreamOwned<ClientConnection, TcpStream>;

impl Place {
    /// A connection on which the server has shown its key.
    pub(crate) fn connect(&self) -> Result<Encrypted> {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let unusable = |e: rustls::Error| CortexError::Unavailable(format!("no encryption: {e}"));
        let config = ClientConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(unusable)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned {
                pin: self.pin.clone(),
                provider,
            }))
            .with_no_client_auth();
        let config = Arc::new(config);
        let mut other = None;
        for host in &self.hosts {
            // `.local` names are looked up here; a wrong answer fails the key.
            let Ok(found) = (host.as_str(), self.port).to_socket_addrs() else {
                continue;
            };
            for address in found {
                let Ok(mut stream) = TcpStream::connect_timeout(&address, CONNECT_TIME) else {
                    continue;
                };
                stream.set_read_timeout(Some(CONNECT_TIME))?;
                stream.set_write_timeout(Some(ANSWER_TIME))?;
                let name = ServerName::try_from("cortex-server").map_err(|_| {
                    CortexError::Unavailable("no name for an encrypted connection".into())
                })?;
                let mut connection =
                    ClientConnection::new(config.clone(), name).map_err(unusable)?;
                match connection.complete_io(&mut stream) {
                    Ok(_) => {
                        stream.set_read_timeout(Some(ANSWER_TIME))?;
                        return Ok(StreamOwned::new(connection, stream));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                        other = Some(address);
                    }
                    Err(_) => {}
                }
            }
        }
        let port = self.port;
        Err(match other {
            Some(address) => CortexError::security(format!(
                "what answers at {address} is not the server that you connected; nothing was sent"
            )),
            None => CortexError::Unavailable(format!(
                "the server does not answer at {} (port {port}); is it on, in the same network, \
                 and is the port open in its firewall?",
                self.hosts.join(", ")
            )),
        })
    }
}

/// How the server lists this computer.
pub fn this_computer() -> String {
    let out = std::process::Command::new("hostname")
        .stdin(std::process::Stdio::null())
        .output();
    let name = out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    match name {
        Ok(name) if !name.is_empty() => name,
        _ => std::env::var("HOSTNAME").unwrap_or_else(|_| "Cortex".into()),
    }
}

/// A server that this computer is signed in to.
#[derive(Clone, Serialize, Deserialize)]
pub struct Paired {
    pub name: String,
    pub place: Place,
    secret: String,
    /// Port on this computer where `serve_page` shows its page. Always the
    /// same: a browser ties its sign-in to it.
    pub page_port: u16,
}

impl Paired {
    pub fn client(&self) -> Client {
        Client::far(self.place.clone(), self.secret.clone())
    }

    /// Show the page of the server at a port of this computer, for a browser,
    /// which could not check the key of the server. The page still asks for a
    /// sign-in, so other users of this computer get nothing from it.
    pub fn serve_page(&self, listener: &TcpListener) -> Result<()> {
        const PLACES: usize = 32;
        // Without it only the remote desktop is missing.
        let port = crate::desk::port_beside(self.page_port);
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)) {
            crate::desk::show(listener, &self.place, &self.secret);
        }
        let place = Arc::new(self.place.clone());
        let open = Arc::new(());
        for browser in listener.incoming() {
            let Ok(browser) = browser else { continue };
            if Arc::strong_count(&open) > PLACES {
                continue;
            }
            let (place, open) = (place.clone(), open.clone());
            std::thread::spawn(move || {
                let _open = open;
                // Either side may leave; the browser then says so.
                let _ = pass_on(browser, &place);
            });
        }
        Ok(())
    }
}

/// One request and its answer: the server closes after each.
fn pass_on(mut browser: TcpStream, place: &Place) -> Result<()> {
    browser.set_read_timeout(Some(Duration::from_secs(15)))?;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    let mut input = std::io::BufReader::new(browser.try_clone()?);
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > MAX_HEAD || input.read(&mut byte)? == 0 {
            return Ok(());
        }
        head.push(byte[0]);
    }
    let text = String::from_utf8_lossy(&head);
    let length = text
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map_or(Some(0), |(_, value)| value.trim().parse::<u64>().ok());
    // What the server would refuse is not passed on.
    let Some(length) = length else { return Ok(()) };
    let mut server = match place.connect() {
        Ok(server) => server,
        Err(e) => {
            let body = json!({ "error": "no_server", "detail": e.to_string() }).to_string();
            let answer = format!(
                "HTTP/1.1 502 Bad Gateway\r\nContent-Type: application/json\r\nContent-Length: \
                 {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            browser.write_all(answer.as_bytes())?;
            return Ok(());
        }
    };
    server.write_all(&head)?;
    std::io::copy(&mut input.take(length), &mut server)?;
    server.flush()?;
    std::io::copy(&mut server, &mut browser)?;
    Ok(())
}

/// The servers of this computer, in a file that only its owner can read.
pub struct Servers {
    path: PathBuf,
}

impl Servers {
    pub fn in_folder(folder: &Path) -> Self {
        Self {
            path: folder.join(SERVERS_FILE),
        }
    }

    pub fn all(&self) -> Result<Vec<Paired>> {
        crate::keys::read_private(&self.path)
    }

    /// The server with this name, or the only one.
    pub fn find(&self, name: Option<&str>) -> Result<Paired> {
        let mut all = self.all()?;
        let names: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
        let known = names.join(", ");
        let at = match name {
            Some(name) => all.iter().position(|s| s.name == name),
            None if all.is_empty() => {
                return Err(CortexError::NotFound(
                    "no server is connected; `cortex server connect` does it".into(),
                ));
            }
            None => (all.len() == 1).then_some(0),
        };
        match at {
            Some(at) => Ok(all.swap_remove(at)),
            None => Err(CortexError::NotFound(format!("choose a server: {known}"))),
        }
    }

    fn save(&self, server: Paired) -> Result<()> {
        let mut all = self.all()?;
        all.retain(|s| s.name != server.name);
        all.push(server);
        crate::keys::write_private(&self.path, &all)
    }

    /// Sign this computer in with a code. `device` is how the server lists it.
    pub fn connect(&self, code: &Code, name: &str, device: &str) -> Result<Paired> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 60 || name.chars().any(char::is_control) {
            return Err(CortexError::invalid("give the server a short name"));
        }
        let all = self.all()?;
        if all.iter().any(|s| s.name == name) {
            return Err(CortexError::invalid(format!(
                "there is a server named {name}; choose another name, or forget that one first"
            )));
        }
        let made = Client::far(code.place.clone(), String::new()).ask(
            "POST",
            "/api/sign-in",
            &json!({ "link": code.link, "name": device }),
        )?;
        let page_port = (PORT + 1..u16::MAX)
            .find(|port| all.iter().all(|s| s.page_port != *port))
            .unwrap_or(PORT + 1);
        let server = Paired {
            name: name.to_string(),
            place: code.place.clone(),
            secret: made["secret"].as_str().unwrap_or_default().to_string(),
            page_port,
        };
        // Said to be connected only when the new secret was seen to work.
        server.client().state()?;
        self.save(server.clone())?;
        Ok(server)
    }

    /// The server has another address now. Kept only if it is the same server.
    pub fn move_to(&self, name: Option<&str>, host: &str, port: Option<u16>) -> Result<()> {
        if !is_host(host) {
            return Err(CortexError::invalid("this is not an address"));
        }
        let mut server = self.find(name)?;
        server.place.hosts.retain(|h| h != host);
        server.place.hosts.insert(0, host.to_string());
        server.place.port = port.unwrap_or(server.place.port);
        let only = Place {
            hosts: vec![host.to_string()],
            ..server.place.clone()
        };
        Client::far(only, server.secret.clone()).state()?;
        self.save(server)
    }

    /// Sign out and forget. False if the server could not be told: then it
    /// still lists this computer.
    pub fn forget(&self, name: Option<&str>) -> Result<bool> {
        let server = self.find(name)?;
        let client = server.client();
        let told = client.state().and_then(|state| {
            let path = format!("/api/devices/{}", state["thisDevice"]);
            client.ask("DELETE", &path, &serde_json::Value::Null)
        });
        let mut all = self.all()?;
        all.retain(|s| s.name != server.name);
        crate::keys::write_private(&self.path, &all)?;
        Ok(told.is_ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_read_as_it_was_written_and_nothing_else_is() {
        let code = Code {
            place: Place {
                hosts: vec!["192.0.2.7".into(), "2001:db8::7".into(), "box.local".into()],
                port: PORT,
                pin: "a".repeat(64),
            },
            link: "b".repeat(64),
        };
        let text = code.to_string();
        assert_eq!(format!(" {text}\n").parse::<Code>().unwrap(), code);
        for wrong in [
            text[..text.len() - 1].to_string(),
            text.replace("47616", "476160"),
            text.replace("box.local", "box.local\r\nX: y"),
            text.replace("box.local", ""),
            String::new(),
        ] {
            assert!(wrong.parse::<Code>().is_err(), "{wrong:?}");
        }
        let newer = text.replace("cortex1", "cortex2").parse::<Code>();
        assert!(newer.unwrap_err().to_string().contains("another version"));
    }
}

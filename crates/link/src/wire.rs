//! The connection itself: plain on this computer, encrypted to any other.

use std::io::{Read, Result as IoResult, Write};
use std::net::TcpStream;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use cortex_core::{CortexError, Result};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use rustls_platform_verifier::BuilderVerifierExt;
use url::Host;

pub(crate) enum Wire {
    Plain(TcpStream),
    Encrypted(Box<StreamOwned<ClientConnection, TcpStream>>),
}

/// Trusts what this computer trusts, so that a certificate which its owner
/// added works here, too. Reading them takes time; once is enough.
fn config() -> Result<Arc<ClientConfig>> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if let Some(config) = CONFIG.get() {
        return Ok(config.clone());
    }
    let unusable = |e: rustls::Error| {
        CortexError::Unavailable(format!("encrypted connections do not work here: {e}"))
    };
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .and_then(|b| b.with_platform_verifier())
        .map_err(unusable)?
        .with_no_client_auth();
    Ok(CONFIG.get_or_init(|| Arc::new(config)).clone())
}

impl Wire {
    pub(crate) fn encrypted(stream: TcpStream, host: &Host<String>) -> Result<Self> {
        let name = match host {
            Host::Domain(name) => ServerName::try_from(name.clone())
                .map_err(|_| CortexError::invalid("model address is not valid"))?,
            Host::Ipv4(ip) => ServerName::from(std::net::IpAddr::from(*ip)),
            Host::Ipv6(ip) => ServerName::from(std::net::IpAddr::from(*ip)),
        };
        let connection = ClientConnection::new(config()?, name)
            .map_err(|e| CortexError::Unavailable(format!("no encrypted connection: {e}")))?;
        Ok(Self::Encrypted(Box::new(StreamOwned::new(
            connection, stream,
        ))))
    }

    pub(crate) fn set_read_timeout(&self, time: Option<Duration>) -> IoResult<()> {
        match self {
            Self::Plain(s) => s.set_read_timeout(time),
            Self::Encrypted(s) => s.sock.set_read_timeout(time),
        }
    }
}

impl Read for Wire {
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::Encrypted(s) => s.read(buf),
        }
    }
}

impl Write for Wire {
    fn write(&mut self, buf: &[u8]) -> IoResult<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::Encrypted(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> IoResult<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Encrypted(s) => s.flush(),
        }
    }
}

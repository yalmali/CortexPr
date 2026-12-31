//! Lets other computers of the owner in, over an encrypted port. Off until the
//! owner connects the first one.
//!
//! The server has a key of its own, made here and kept in its folder. The code
//! for a computer names it (see `cortex_link::pair`), so no authority is
//! needed. Everything else is as on this computer: the same requests, the same
//! sign-in, one request for a connection.

use std::io::Write;
use std::net::{IpAddr, Ipv6Addr, SocketAddr, UdpSocket};
use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use cortex_link::pair::{Code, Place, pin_of};
use rcgen::{CertificateParams, KeyPair};
use rustls::ServerConfig;
use rustls::pki_types::PrivatePkcs8KeyDer;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio_rustls::TlsAcceptor;

use crate::store::ServerStore;

const KEY_FILE: &str = "network-key";
const SETTING: &str = "network";
const ADDRESS_SETTING: &str = "network.address";

pub struct Network {
    store: Arc<ServerStore>,
    pub port: u16,
    pin: String,
    config: Arc<ServerConfig>,
    on: watch::Sender<bool>,
    /// Why the port could not be opened.
    problem: Mutex<String>,
}

/// The key of this server; made at the first start.
fn key(dir: &Path) -> Result<KeyPair> {
    let path = dir.join(KEY_FILE);
    match std::fs::read(&path) {
        Ok(der) => KeyPair::try_from(der).with_context(|| format!("{} is damaged", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let key = KeyPair::generate()?;
            // Created for the owner only (0600), like every file of `tempfile`.
            let mut file = tempfile::NamedTempFile::new_in(dir)?;
            file.write_all(&key.serialize_der())?;
            file.as_file().sync_all()?;
            file.persist(&path)?;
            Ok(key)
        }
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

/// Addresses under which other computers of the same network find this one.
fn own_hosts() -> Vec<String> {
    // Nothing is sent: this only asks which address would be used.
    let towards = |from: &str, to: &str| -> Option<IpAddr> {
        let socket = UdpSocket::bind(from).ok()?;
        socket.connect(to).ok()?;
        Some(socket.local_addr().ok()?.ip())
    };
    let mut hosts: Vec<String> = [
        towards("0.0.0.0:0", "192.0.2.1:9"),
        towards("[::]:0", "[2001:db8::1]:9"),
    ]
    .into_iter()
    .flatten()
    .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
    .map(|ip| ip.to_string())
    .collect();
    // The name stays when the router gives out another address.
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    let name = name.trim().split('.').next().unwrap_or_default();
    let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
    if !name.is_empty() && name != "localhost" && name.bytes().all(plain) {
        hosts.push(format!("{name}.local"));
    }
    hosts
}

impl Network {
    pub fn new(dir: &Path, store: Arc<ServerStore>, port: u16) -> Result<Self> {
        let key = key(dir)?;
        let names = vec!["cortex-server".to_string()];
        let certificate = CertificateParams::new(names)?.self_signed(&key)?;
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(
                vec![certificate.der().clone()],
                PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
            )?;
        let on = store.setting(SETTING)? == "on";
        Ok(Self {
            store,
            port,
            pin: pin_of(certificate.der())?,
            config: Arc::new(config),
            on: watch::Sender::new(on),
            problem: Mutex::default(),
        })
    }

    pub fn is_on(&self) -> bool {
        *self.on.borrow()
    }

    pub fn problem(&self) -> String {
        self.problem
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn set_problem(&self, text: String) {
        *self.problem.lock().unwrap_or_else(|e| e.into_inner()) = text;
    }

    pub fn switch(&self, on: bool) -> Result<()> {
        self.store
            .set_setting(SETTING, if on { "on" } else { "off" })?;
        self.on.send_if_modified(|now| {
            let changed = *now != on;
            *now = on;
            changed
        });
        Ok(())
    }

    /// A code that lets one computer in, once and within ten minutes.
    /// `address` is for a way that this computer cannot know, like a tunnel;
    /// it is remembered.
    pub fn new_code(&self, address: Option<&str>) -> Result<Code> {
        self.code_with(address, self.store.new_link()?)
    }

    /// A code with a link that was made for somebody.
    pub fn code_with(&self, address: Option<&str>, link: String) -> Result<Code> {
        if let Some(address) = address {
            self.store.set_setting(ADDRESS_SETTING, address)?;
        }
        let mut hosts = own_hosts();
        let given = self.store.setting(ADDRESS_SETTING)?;
        if !given.is_empty() {
            hosts.retain(|h| *h != given);
            hosts.insert(0, given);
        }
        if hosts.is_empty() {
            hosts.push("127.0.0.1".into());
        }
        self.switch(true)?;
        Ok(Code {
            place: Place {
                hosts,
                port: self.port,
                pin: self.pin.clone(),
            },
            link,
        })
    }

    pub(crate) fn acceptor(&self) -> TlsAcceptor {
        TlsAcceptor::from(self.config.clone())
    }

    /// The open port while the owner wants it; waits until then.
    pub(crate) async fn listener(&self) -> TcpListener {
        let mut on = self.on.subscribe();
        loop {
            // The sender lives in `self`, so this cannot fail.
            let _ = on.wait_for(|on| *on).await;
            match self.bind().await {
                Ok(listener) => {
                    self.set_problem(String::new());
                    return listener;
                }
                Err(e) => {
                    self.set_problem(format!("port {}: {e}", self.port));
                    // At the start of the computer the network may come later.
                    let pause = std::time::Duration::from_secs(5);
                    let _ = tokio::time::timeout(pause, on.wait_for(|on| !*on)).await;
                }
            }
        }
    }

    async fn bind(&self) -> std::io::Result<TcpListener> {
        // Takes IPv4 as well; without IPv6 on this computer only that.
        let all = SocketAddr::from((Ipv6Addr::UNSPECIFIED, self.port));
        match TcpListener::bind(all).await {
            Err(e) if e.kind() != std::io::ErrorKind::AddrInUse => {
                TcpListener::bind(("0.0.0.0", self.port)).await
            }
            bound => bound,
        }
    }

    pub(crate) async fn switched_off(&self) {
        let _ = self.on.subscribe().wait_for(|on| !*on).await;
    }
}

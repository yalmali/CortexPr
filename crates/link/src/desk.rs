//! The remote desktop of a server, seen in a browser of this computer.
//!
//! The browser speaks to a port of this computer. Each of its connections goes
//! through the encrypted one to the server, which passes it on as it is; the
//! desktop itself then asks for the token.

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use cortex_core::{CortexError, Result};
use rustls::ClientConnection;
use serde_json::{Value, json};

use crate::client::Client;
use crate::pair::Place;

const CHUNK: usize = 32 * 1024;
const MAX_LINES: usize = 32;

/// The desktop lies beside the page, so that the page knows where.
pub fn port_beside(page: u16) -> u16 {
    page.checked_add(1000).unwrap_or(page - 1000)
}

/// What the browser opens. After `#`, so that it is in no log.
pub fn address(port: u16, token: &str) -> String {
    format!("http://127.0.0.1:{port}/#token={token}")
}

impl Client {
    pub fn desk(&self) -> Result<Value> {
        self.ask("GET", "/api/desk", &Value::Null)
    }

    /// The address that shows the desktop in a browser of this computer, as
    /// long as this program runs. `port` is where an earlier call listens; the
    /// next one gets the port in the answer.
    pub fn show_desk(&self, control: bool, port: Option<u16>) -> Result<(String, u16)> {
        let given = self.ask("POST", "/api/desk/open", &json!({ "control": control }))?;
        let token = given["token"].as_str().filter(|t| !t.is_empty());
        let there = given["port"].as_u64().and_then(|p| p.try_into().ok());
        let (Some(token), Some(there)) = (token, there) else {
            return Err(CortexError::Unavailable("the desktop is not open".into()));
        };
        let port = match (self.far_place(), port) {
            (None, _) => there,
            (_, Some(port)) => port,
            (Some((place, secret)), None) => {
                let listener = TcpListener::bind(("127.0.0.1", 0))?;
                let port = listener.local_addr()?.port();
                show(listener, place, secret);
                port
            }
        };
        Ok((address(port, token), port))
    }
}

/// In the background, until the program ends.
pub(crate) fn show(listener: TcpListener, place: &Place, secret: &str) {
    let (place, secret) = (place.clone(), secret.to_string());
    std::thread::spawn(move || {
        let open = Arc::new(());
        for browser in listener.incoming() {
            let Ok(browser) = browser else { continue };
            if Arc::strong_count(&open) > MAX_LINES {
                continue;
            }
            let (place, secret, open) = (place.clone(), secret.clone(), open.clone());
            std::thread::spawn(move || {
                let _open = open;
                // Either side may leave; the browser then says so.
                let _ = pass_on(browser, &place, &secret);
            });
        }
    });
}

fn pass_on(mut browser: TcpStream, place: &Place, secret: &str) -> Result<()> {
    let mut server = place.connect()?;
    let ask = format!(
        "GET /api/desk/line HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {secret}\r\n\r\n"
    );
    server.write_all(ask.as_bytes())?;
    server.flush()?;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 4096 || server.read(&mut byte)? == 0 {
            return Ok(());
        }
        head.push(byte[0]);
    }
    if !head.starts_with(b"HTTP/1.1 101 ") {
        let answer = "HTTP/1.1 502 Bad Gateway\r\nContent-Type: text/plain\r\nConnection: close\
                      \r\n\r\nThe remote desktop is off, or this computer is signed out.\n";
        browser.write_all(answer.as_bytes())?;
        return Ok(());
    }
    both_ways(server.conn, server.sock, browser)
}

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the encryption wants to send. The lock on `out` keeps the pieces in
/// order; that on `tls` is free while the network is slow, so that the other
/// direction goes on.
fn send(
    tls: &Mutex<ClientConnection>,
    out: &Mutex<TcpStream>,
    fill: impl FnOnce(&mut ClientConnection) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut out = held(out);
    let mut bytes = Vec::new();
    {
        let mut tls = held(tls);
        fill(&mut tls)?;
        while tls.wants_write() {
            tls.write_tls(&mut bytes)?;
        }
    }
    out.write_all(&bytes)
}

fn both_ways(tls: ClientConnection, server: TcpStream, browser: TcpStream) -> Result<()> {
    // A desktop on which nothing moves is silent for long.
    server.set_read_timeout(None)?;
    for stream in [&server, &browser] {
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(Duration::from_secs(60)))?;
    }
    let tls = Arc::new(Mutex::new(tls));
    let out = Arc::new(Mutex::new(server.try_clone()?));
    let up = {
        let (tls, out) = (tls.clone(), out.clone());
        let (mut from, server) = (browser.try_clone()?, server.try_clone()?);
        std::thread::spawn(move || {
            let mut data = vec![0u8; CHUNK];
            while let Ok(n) = from.read(&mut data) {
                if n == 0 || send(&tls, &out, |t| t.writer().write_all(&data[..n])).is_err() {
                    break;
                }
            }
            let _ = send(&tls, &out, |t| {
                t.send_close_notify();
                Ok(())
            });
            let _ = server.shutdown(Shutdown::Both);
        })
    };
    let done = down(&tls, &out, &server, &browser);
    let _ = server.shutdown(Shutdown::Both);
    let _ = browser.shutdown(Shutdown::Both);
    let _ = up.join();
    done
}

fn down(
    tls: &Mutex<ClientConnection>,
    out: &Mutex<TcpStream>,
    mut server: &TcpStream,
    mut browser: &TcpStream,
) -> Result<()> {
    let mut sealed = vec![0u8; CHUNK];
    let mut plain = Vec::new();
    // Something can have come together with the first answer.
    let mut n = 0;
    loop {
        let mut rest = &sealed[..n];
        loop {
            plain.clear();
            let answers = {
                let mut tls = held(tls);
                if !rest.is_empty() {
                    tls.read_tls(&mut rest)?;
                    let broken = |e| CortexError::security(format!("the encryption broke: {e}"));
                    tls.process_new_packets().map_err(broken)?;
                }
                match tls.reader().read_to_end(&mut plain) {
                    Err(e) if e.kind() != ErrorKind::WouldBlock => return Err(e.into()),
                    _ => {}
                }
                tls.wants_write()
            };
            browser.write_all(&plain)?;
            if answers {
                send(tls, out, |_| Ok(()))?;
            }
            if rest.is_empty() {
                break;
            }
        }
        n = server.read(&mut sealed)?;
        if n == 0 {
            return Ok(());
        }
    }
}

#[cfg(feature = "terminal")]
pub mod words {
    use super::*;
    use clap::Args;

    #[derive(Args, Debug)]
    #[group(skip)]
    pub struct Desktop {
        /// `status`; `get` the program that shows it, once; `on`, `off`; `open` it in the browser
        /// of this computer
        #[arg(value_parser = ["status", "get", "on", "off", "open"], default_value = "status")]
        pub what: String,
        /// With `open`: only look, without mouse and keyboard. The desktop has the size of the
        /// window that controls it, so open it once without this
        #[arg(long)]
        pub look: bool,
        /// With `on`: text that you copy goes from one computer to the other
        #[arg(long)]
        pub clipboard: bool,
        /// With `on`: with sound
        #[arg(long)]
        pub sound: bool,
    }

    /// `show` opens an address in the browser and says whether it could.
    pub fn run(ask: &Desktop, client: &Client, show: impl Fn(&str) -> bool) -> Result<()> {
        let what = ask.what.as_str();
        if what == "open" {
            return open(client, !ask.look, show);
        }
        let mut state = match what {
            "status" => client.desk()?,
            _ => {
                if what == "get" {
                    println!("The server fetches Selkies (MPL-2.0, about 48 MB) from GitHub.");
                    if !crate::shared_words::person_says_yes("Let it?")? {
                        return Ok(());
                    }
                }
                let choices = json!({ "do": what, "clipboard": ask.clipboard, "sound": ask.sound });
                client.ask("POST", "/api/desk", &choices)?
            }
        };
        if what == "get" {
            while state["fetching"] == true {
                std::thread::sleep(Duration::from_secs(1));
                state = client.desk()?;
            }
            if let Some(why) = state["problem"].as_str() {
                return Err(CortexError::Unavailable(crate::client::plain(why)));
            }
        }
        let known = |name: &str| state[name].as_bool() == Some(true);
        println!(
            "{}",
            match (known("program"), state["ready"].as_str(), known("on")) {
                (false, ..) => "the package `cortex-desk` is not installed on the server",
                (_, None, _) => "off; `get` fetches the program that shows it",
                (_, _, false) => "off; `on` starts it",
                _ => "on; `open` shows it",
            }
        );
        for guest in state["guests"].as_array().into_iter().flatten() {
            let may = if guest["control"] == true {
                "uses"
            } else {
                "sees"
            };
            let name = guest["name"].as_str().unwrap_or_default();
            println!("  {} {may} it", crate::client::plain(name));
        }
        Ok(())
    }

    fn open(client: &Client, control: bool, show: impl Fn(&str) -> bool) -> Result<()> {
        // Who uses the desktop can also allow what the agent asks for.
        crate::shared_words::person_is_there()?;
        let (page, _) = client.show_desk(control, None)?;
        if !show(&page) {
            println!("open this in a browser of this computer: {page}");
        }
        if client.far_place().is_some() {
            println!("the desktop is shown until you press Ctrl+C");
            loop {
                std::thread::park();
            }
        }
        Ok(())
    }
}

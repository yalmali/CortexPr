//! A provider on the internet, played by a program on this computer that
//! speaks TLS.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use cortex_core::CortexError;
use cortex_link::ModelLink;
use cortex_link::chat::{Answer, End, Message, Usage};
use cortex_link::keys::{Keys, keep_in};
use rustls::pki_types::PrivatePkcs8KeyDer;
use rustls::{ServerConfig, ServerConnection, StreamOwned};

struct Provider {
    address: String,
    certificate: String,
    /// What it was asked, as text; empty when the caller left.
    asked: JoinHandle<Vec<String>>,
}

/// Answers as many requests as it has answers.
fn provider(answers: Vec<String>) -> Provider {
    let made = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    let key = PrivatePkcs8KeyDer::from(made.signing_key.serialize_der());
    let config = ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![made.cert.der().clone()], key.into())
    .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!(
        "https://localhost:{}",
        listener.local_addr().unwrap().port()
    );
    let asked = std::thread::spawn(move || {
        let mut asked = Vec::new();
        for answer in answers {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_millis(500)))
                .unwrap();
            let connection = ServerConnection::new(config.clone()).unwrap();
            let mut stream = StreamOwned::new(connection, stream);
            let mut got = Vec::new();
            let mut part = [0; 4096];
            while !String::from_utf8_lossy(&got).contains("\"model\":\"m\"")
                && let Ok(n @ 1..) = stream.read(&mut part)
            {
                got.extend_from_slice(&part[..n]);
            }
            if !got.is_empty() {
                stream.write_all(answer.as_bytes()).unwrap();
                stream.conn.send_close_notify();
                let _ = stream.flush();
            }
            asked.push(String::from_utf8(got).unwrap());
        }
        asked
    });
    Provider {
        address,
        certificate: made.cert.pem(),
        asked,
    }
}

fn talk(address: &str) -> (cortex_core::Result<Answer>, String) {
    let mut text = String::new();
    let message = Message {
        role: "user",
        content: "hi".into(),
    };
    let end = ModelLink::new(address, "m")
        .unwrap()
        .chat(&[message], true, |part| {
            text.push_str(part);
            true
        });
    (end, text)
}

/// The trusted certificates and the folder of the keys are fixed once for a
/// program, so this runs as a program of its own.
fn alone(name: &str, folder: &Path, trusted: &str, address: &str) {
    std::fs::write(folder.join("trusted.pem"), trusted).unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact", "--ignored", "--nocapture"])
        .env("SSL_CERT_FILE", folder.join("trusted.pem"))
        .env_remove("SSL_CERT_DIR")
        .env_remove("CORTEX_MODEL_KEY")
        .env("TEST_FOLDER", folder)
        .env("TEST_ADDRESS", address)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
    assert!(out.status.success() && said.contains("1 passed"), "{said}");
}

#[test]
fn a_provider_gets_the_question_and_its_own_key_over_tls() {
    let folder = tempfile::tempdir().unwrap();
    let stream = "data: {\"choices\":[{\"delta\":{\"content\":\"Mer\"}}]}\n\n\
                  data: {\"choices\":[{\"delta\":{\"content\":\"haba\"},\"finish_reason\":\"stop\"}]}\n\n\
                  data: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":2,\"cost\":0.25}}\n\n\
                  data: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":2,\"cost\":0.25}}\n\n\
                  data: [DONE]\n\n";
    let provider = provider(vec![format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{stream}",
        stream.len()
    )]);
    alone(
        "asks_a_trusted_provider",
        folder.path(),
        &provider.certificate,
        &provider.address,
    );
    let asked = provider.asked.join().unwrap().remove(0);
    assert!(
        asked.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"),
        "{asked}"
    );
    assert!(
        asked.contains("Authorization: Bearer right-key\r\n"),
        "{asked}"
    );
    // Wishes for small models on this computer; some providers refuse them.
    assert!(
        !asked.contains("reasoning_effort") && !asked.contains("temperature"),
        "{asked}"
    );
}

#[test]
#[ignore = "started by the test above"]
fn asks_a_trusted_provider() {
    let folder = std::env::var("TEST_FOLDER").unwrap();
    let address = std::env::var("TEST_ADDRESS").unwrap();
    keep_in(Path::new(&folder));
    let keys = Keys::own().unwrap();
    keys.set("https://localhost:1", "other-key").unwrap();
    keys.set(&address, "right-key").unwrap();
    let (end, text) = talk(&address);
    let usage = Usage {
        read: 7,
        written: 2,
        dollars: Some(0.25),
    };
    let expected = Answer {
        end: End::Complete,
        usage: Some(usage),
        message: serde_json::json!({ "role": "assistant", "content": "Merhaba" }),
    };
    assert_eq!((end.unwrap(), text.as_str()), (expected, "Merhaba"));
}

#[test]
fn a_certificate_nobody_trusts_gets_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let real = provider(vec![String::new()]);
    let other = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    alone(
        "meets_a_stranger",
        folder.path(),
        &other.cert.pem(),
        &real.address,
    );
    assert_eq!(real.asked.join().unwrap(), [""]);
}

#[test]
#[ignore = "started by the test above"]
fn meets_a_stranger() {
    let (end, _) = talk(&std::env::var("TEST_ADDRESS").unwrap());
    let e = end.unwrap_err();
    assert!(matches!(e, CortexError::Security(_)), "{e}");
    assert!(e.to_string().contains("not safe"), "{e}");
}

#[test]
fn a_key_is_kept_for_its_owner_and_its_address_only() {
    let folder = tempfile::tempdir().unwrap();
    let keys = Keys::in_folder(folder.path());
    assert!(!keys.has("https://a.example").unwrap());
    keys.set("https://a.example/v1", " k1 \n").unwrap();
    assert!(keys.has("https://A.example:443/other").unwrap());
    for other in [
        "https://a.example:8443",
        "https://b.example",
        "http://localhost:443",
    ] {
        assert!(!keys.has(other).unwrap(), "{other}");
    }
    let file = folder.path().join("model-keys.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    for bad in ["two words", "a\r\nHost: b", "ş"] {
        let e = keys.set("https://a.example", bad).unwrap_err().to_string();
        assert!(!e.contains(bad), "{e}");
    }
    assert!(keys.has("https://a.example").unwrap());
    keys.set("https://a.example", "").unwrap();
    assert!(!keys.has("https://a.example").unwrap());
    // A damaged file is said, but not quoted.
    std::fs::write(&file, "{\"https://a.example:443\": \"k-secret\"").unwrap();
    let e = keys.has("https://a.example").unwrap_err().to_string();
    assert!(!e.contains("k-secret"), "{e}");
}

/// Answers one request in the clear with this status and body.
fn plain(status: &str, body: &str) -> (String, JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let answer = format!("HTTP/1.1 {status}\r\n\r\n{body}");
    let asked = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut got = Vec::new();
        let mut part = [0; 4096];
        while !got.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = stream.read(&mut part).unwrap();
            assert!(n > 0, "request ended early");
            got.extend_from_slice(&part[..n]);
        }
        stream.write_all(answer.as_bytes()).unwrap();
        String::from_utf8(got).unwrap()
    });
    (address, asked)
}

#[test]
fn a_refused_key_leaves_the_earlier_one() {
    let folder = tempfile::tempdir().unwrap();
    let keys = Keys::in_folder(folder.path());
    let kept = || std::fs::read_to_string(folder.path().join("model-keys.json")).unwrap();
    for (status, body, accepted) in [
        ("401 Unauthorized", r#"{"error":{"message":"no"}}"#, false),
        // As Google says it: another status, and the error in a list.
        (
            "400 Bad Request",
            r#"[{"error":{"message":"Please pass a valid API key"}}]"#,
            false,
        ),
        ("200 OK", r#"{"data":[]}"#, true),
        // Who offers no list of models cannot say yet whether the key is good.
        ("404 Not Found", "", true),
    ] {
        let (address, asked) = plain(status, body);
        keys.set(&address, "earlier").unwrap();
        let changed = keys.change(&address, "newer");
        let asked = asked.join().unwrap();
        assert!(asked.starts_with("GET /v1/models "), "{asked}");
        assert!(asked.contains("Authorization: Bearer newer\r\n"), "{asked}");
        let expected = if accepted { "newer" } else { "earlier" };
        let entry = format!("\"{address}\"");
        let line = kept();
        let value: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert!(line.contains(&entry), "{line}");
        assert_eq!(value[&address], expected, "{status}");
        if let Err(e) = changed {
            assert!(!accepted && cortex_link::keys::is_wanted(&e), "{e}");
            assert!(!e.to_string().contains("newer"), "{e}");
        } else {
            assert!(accepted, "{status}");
        }
    }
}

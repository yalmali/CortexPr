use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cortex_core::CortexError;
use cortex_core::meaning::TextModel;
use cortex_link::ModelLink;
use cortex_link::chat::{Answer, End, Message};

const SOON: Duration = Duration::from_secs(5);

/// Answers one request with `parts`, a pause between them; gives the request.
fn program(parts: Vec<Vec<u8>>) -> (String, JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let thread = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let n = stream.read(&mut chunk).unwrap();
            request.extend_from_slice(&chunk[..n]);
            let text = String::from_utf8_lossy(&request).to_string();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let length = head
                    .lines()
                    .find_map(|l| l.strip_prefix("Content-Length: "))
                    .unwrap()
                    .parse::<usize>()
                    .unwrap();
                if body.len() >= length {
                    break;
                }
            }
            assert!(n > 0, "request ended early");
        }
        for part in parts {
            if stream
                .write_all(&part)
                .and_then(|()| stream.flush())
                .is_err()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        String::from_utf8(request).unwrap()
    });
    (address, thread)
}

fn answer(status: &str, body: &str) -> Vec<Vec<u8>> {
    vec![
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes(),
    ]
}

fn ask(address: &str) -> cortex_core::Result<Vec<Vec<f32>>> {
    ModelLink::new(address, "m")
        .unwrap()
        .embed(&["one".into(), "two \"q\"\n".into()], SOON)
}

const TWO: &str =
    r#"{"data":[{"index":1,"embedding":[0,2]},{"index":0,"embedding":[1,0.5]}],"model":"m"}"#;

#[test]
fn sends_the_common_request_and_sorts_the_answer() {
    let (address, thread) = program(answer("200 OK", TWO));
    assert_eq!(ask(&address).unwrap(), [[1.0, 0.5], [0.0, 2.0]]);
    let request = thread.join().unwrap();
    assert!(request.starts_with("POST /v1/embeddings HTTP/1.1\r\n"));
    let body = request.split_once("\r\n\r\n").unwrap().1;
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["model"], "m");
    assert_eq!(body["input"][1], "two \"q\"\n");
    assert_eq!(body["encoding_format"], "float");
}

#[test]
fn reads_chunks_split_anywhere_and_answers_without_a_length() {
    let (a, b) = TWO.split_at(30);
    let chunked = format!(
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{a}\r\n{:X};x=1\r\n{b}\r\n0\r\n\r\n",
        a.len(),
        b.len()
    );
    let parts = chunked.as_bytes().chunks(17).map(<[u8]>::to_vec).collect();
    let (address, thread) = program(parts);
    assert_eq!(ask(&address).unwrap().len(), 2);
    thread.join().unwrap();

    let (address, thread) = program(vec![format!("HTTP/1.0 200 OK\r\n\r\n{TWO}").into_bytes()]);
    assert_eq!(ask(&address).unwrap().len(), 2);
    thread.join().unwrap();
}

#[test]
fn another_computer_is_not_asked_without_encryption() {
    for bad in [
        "http://192.168.1.5:11434",
        "http://example.com",
        "http://localhost.example.com:1",
        "http://0.0.0.0:11434",
        "http://[::ffff:10.0.0.1]:1",
        "http://169.254.169.254",
    ] {
        let e = ModelLink::new(bad, "m").err().expect(bad);
        assert!(matches!(e, CortexError::Security(_)), "{bad}: {e}");
    }
    for bad in [
        "https://user:pw@example.com",
        "file:///etc/passwd",
        "http://user:pw@localhost:1",
        "http://localhost:1/?a=b",
        "",
    ] {
        assert!(ModelLink::new(bad, "m").is_err(), "{bad}");
    }
    for good in [
        "localhost:11434",
        "http://127.0.0.1:1234/v1/",
        "http://[::1]:8080",
        "http://LOCALHOST:1/v1/embeddings",
    ] {
        assert!(!ModelLink::new(good, "m").unwrap().is_far(), "{good}");
    }
    for far in ["https://example.com", "https://192.168.1.5:8443/v1"] {
        assert!(ModelLink::new(far, "m").unwrap().is_far(), "{far}");
    }
}

#[test]
fn a_redirect_is_not_followed() {
    let (address, thread) = program(vec![
        b"HTTP/1.1 302 Found\r\nLocation: http://example.com/\r\nContent-Length: 0\r\n\r\n"
            .to_vec(),
    ]);
    let e = ask(&address).unwrap_err();
    assert!(matches!(e, CortexError::Unavailable(_)), "{e}");
    assert!(e.to_string().contains("302"), "{e}");
    thread.join().unwrap();
}

#[test]
fn a_refused_text_differs_from_a_missing_program_or_model() {
    let error = r#"{"error":{"message":"input is too\nlong"}}"#;
    let (address, _t) = program(answer("400 Bad Request", error));
    let e = ask(&address).unwrap_err();
    assert!(matches!(e, CortexError::Validation(_)), "{e}");
    assert!(e.to_string().contains("input is too long"), "{e}");

    for (status, word) in [
        ("404 Not Found", "no model 'm'"),
        ("401 Unauthorized", "asks for a key"),
        ("503 Service Unavailable", "503"),
    ] {
        let (address, _t) = program(answer(status, "{}"));
        let e = ask(&address).unwrap_err();
        assert!(matches!(e, CortexError::Unavailable(_)), "{status}: {e}");
        assert!(e.to_string().contains(word), "{status}: {e}");
    }

    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", free.local_addr().unwrap());
    drop(free);
    let e = ask(&address).unwrap_err();
    assert!(e.to_string().contains("nothing answers"), "{e}");
}

#[test]
fn nonsense_and_cut_answers_are_errors() {
    for parts in [
        vec![b"SSH-2.0-OpenSSH\r\n\r\n".to_vec()],
        vec![b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\n{\"data\"".to_vec()],
        vec![b"HTTP/1.1 200 OK\r\nContent-Length: 99999999999\r\n\r\n".to_vec()],
        vec![b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n".to_vec()],
        answer("200 OK", "<html></html>"),
    ] {
        let (address, _t) = program(parts);
        let e = ask(&address).unwrap_err();
        assert!(matches!(e, CortexError::Unavailable(_)), "{e}");
    }
}

#[test]
fn a_dripping_answer_ends_at_the_deadline() {
    // One byte at a time would reset a plain read timeout for ever.
    let mut parts = vec![b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n".to_vec()];
    parts.extend(std::iter::repeat_n(b" ".to_vec(), 200));
    let (address, _t) = program(parts);
    let started = Instant::now();
    let e = ModelLink::new(&address, "m")
        .unwrap()
        .embed(&["x".into()], Duration::from_millis(300))
        .unwrap_err();
    assert!(e.to_string().contains("too long"), "{e}");
    assert!(started.elapsed() < Duration::from_secs(2));
}

fn say(address: &str) -> (cortex_core::Result<Answer>, String) {
    let mut text = String::new();
    let message = Message {
        role: "user",
        content: "hi".into(),
    };
    let end = ModelLink::new(address, "m")
        .unwrap()
        .chat(&[message], false, |part| {
            text.push_str(part);
            true
        });
    (end, text)
}

fn part(text: &str, finish: &str) -> String {
    format!(
        "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{text}\"}},\"finish_reason\":{finish}}}]}}\n\n"
    )
}

const STREAM: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n";

#[test]
fn a_conversation_arrives_in_parts_cut_anywhere() {
    let events = format!(
        ": ping\r\n\r\n{}{}{}data: [DONE]\n\n",
        part("Mer", "null"),
        part("haba ığü", "null"),
        part("", "\"stop\"")
    );
    let mut parts = vec![format!("{STREAM}Transfer-Encoding: chunked\r\n\r\n").into_bytes()];
    // Seven bytes each: cuts words, letters and the chunk lines.
    let chunked: Vec<u8> = events
        .as_bytes()
        .chunks(50)
        .flat_map(|c| [format!("{:x}\r\n", c.len()).as_bytes(), c, b"\r\n"].concat())
        .chain(*b"0\r\n\r\n")
        .collect();
    parts.extend(chunked.chunks(7).map(<[u8]>::to_vec));
    let (address, thread) = program(parts);
    let (end, text) = say(&address);
    assert_eq!(
        (end.unwrap().end, text.as_str()),
        (End::Complete, "Merhaba ığü")
    );
    let request = thread.join().unwrap();
    assert!(request.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"));
    assert!(request.contains(r#""messages":[{"content":"hi","role":"user"}]"#));
}

#[test]
fn a_conversation_says_how_it_ended() {
    let stream = |events: String| vec![format!("{STREAM}\r\n{events}").into_bytes()];
    let (address, _t) = program(stream(part("a", "\"length\"")));
    assert_eq!(say(&address).0.unwrap().end, End::Cut);

    // The connection ended in the middle: what came is kept, and it is an error.
    let (address, _t) = program(stream(part("half", "null")));
    let (end, text) = say(&address);
    assert!(end.is_err());
    assert_eq!(text, "half");

    let (address, _t) = program(stream(
        "data: {\"error\":{\"message\":\"out of memory\"}}\n".into(),
    ));
    let error = say(&address).0.unwrap_err().to_string();
    assert!(error.contains("out of memory"), "{error}");

    let (address, _t) = program(answer(
        "404 Not Found",
        r#"{"error":{"message":"pull it"}}"#,
    ));
    let error = say(&address).0.unwrap_err().to_string();
    assert!(
        error.contains("no model 'm'") && error.contains("pull it"),
        "{error}"
    );
}

#[test]
fn a_conversation_can_be_stopped_while_the_model_is_silent() {
    let mut parts = vec![format!("{STREAM}\r\n{}", part("a", "null")).into_bytes()];
    parts.extend(vec![Vec::new(); 200]);
    let (address, _t) = program(parts);
    let started = Instant::now();
    let message = Message {
        role: "user",
        content: "hi".into(),
    };
    let end = ModelLink::new(&address, "m")
        .unwrap()
        .chat(&[message], false, |part| !part.is_empty());
    assert_eq!(end.unwrap().end, End::Stopped);
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn names_of_the_models_are_listed() {
    let body = r#"{"object":"list","data":[{"id":"gemma"},{"id":"qwen"}]}"#;
    let (address, _t) = program(answer("200 OK", body));
    let names = ModelLink::new(&address, "").unwrap().names(SOON).unwrap();
    assert_eq!(names, ["gemma", "qwen"]);
}

/// Answers one connection after the other; gives the requests.
fn programs(answers: Vec<Vec<u8>>) -> (String, JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let thread = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for answer in answers {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = stream.read(&mut chunk).unwrap();
                request.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&request).to_string();
                let whole = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                    head.lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .is_some_and(|n| body.len() >= n.parse::<usize>().unwrap())
                });
                if whole {
                    break;
                }
                assert!(n > 0, "request ended early");
            }
            stream.write_all(&answer).unwrap();
            requests.push(String::from_utf8(request).unwrap());
        }
        requests
    });
    (address, thread)
}

#[test]
fn a_program_that_cannot_switch_thinking_off_is_asked_without_it() {
    let refusal = answer(
        "400 Bad Request",
        r#"{"error":{"message":"unknown field reasoning_effort"}}"#,
    );
    let stream = format!(
        "HTTP/1.1 200 OK\r\n\r\n{}data: [DONE]\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"yes\"},\"finish_reason\":\"stop\"}]}\n\n"
    );
    let (address, thread) = programs(vec![refusal.concat(), stream.into_bytes()]);
    let (end, text) = say(&address);
    assert_eq!(end.unwrap().end, End::Complete);
    assert_eq!(text, "yes");
    let requests = thread.join().unwrap();
    assert!(requests[0].contains(r#""reasoning_effort":"none""#));
    assert!(!requests[1].contains("reasoning_effort"));
}

#[test]
fn what_the_model_reads_is_asked_from_ollama() {
    let reads = |status: &str, body: &str| {
        let (address, thread) = programs(vec![answer(status, body).concat()]);
        let tokens = ModelLink::new(&address, "m").unwrap().reads();
        assert!(thread.join().unwrap()[0].starts_with("GET /api/ps "));
        tokens
    };
    let loaded = r#"{"models":[{"name":"other","context_length":9},{"name":"m:latest","context_length":8192}]}"#;
    assert_eq!(reads("200 OK", loaded), Some(8192));
    assert_eq!(reads("200 OK", r#"{"models":[]}"#), Some(4096));
    // Not Ollama.
    assert_eq!(reads("404 Not Found", "{}"), None);
    assert_eq!(reads("200 OK", "<html>"), None);
}

#[test]
fn a_newer_server_is_not_used_as_if_it_were_understood() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for api in ["1", "2"] {
            let mut stream = listener.accept().unwrap().0;
            let _ = stream.read(&mut [0; 4096]);
            let body = format!("{{\"api\":{api}}}");
            write!(stream, "HTTP/1.1 200 OK\r\n\r\n{body}").unwrap();
        }
    });
    let client = cortex_link::client::Client::here(port, String::new());
    assert!(client.state().is_ok());
    let why = client.state().unwrap_err().to_string();
    assert!(why.contains("update Cortex here"), "{why}");
}

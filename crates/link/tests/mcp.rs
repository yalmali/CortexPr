//! Tools of other programs, against invented ones: the new way of speaking,
//! the old one, and those that answer badly.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cortex_link::mcp::{ENDED, SIGN_IN, Session, Tool};
use serde_json::{Value, json};

const TIME: Duration = Duration::from_secs(10);

fn program(script: &str) -> Command {
    let start = "import sys,json\n\
        def say(m): print(json.dumps(m),flush=True)\n\
        def ok(q,r): say({'jsonrpc':'2.0','id':q['id'],'result':r})\n\
        tool={'name':'echo','description':'d','inputSchema':{'type':'object'}}\n\
        for line in sys.stdin:\n  q=json.loads(line); m=q['method']\n";
    let mut command = Command::new("python3");
    command.args(["-c", &format!("{start}{script}")]);
    command
}

fn used(mut session: Session) -> String {
    let tools = session.tools(&|| true).unwrap();
    assert_eq!(tools.len(), 1);
    let input = json!({ "text": "çay" });
    let called = session.call(&tools[0], &input, TIME, &|| true).unwrap();
    assert!(!called.failed);
    called.text
}

#[test]
fn a_new_and_an_old_program_are_both_understood() {
    let new = program(
        "  assert q['params']['_meta']['io.modelcontextprotocol/protocolVersion']=='2026-07-28'
  if m=='server/discover': ok(q,{'supportedVersions':['2026-07-28'],'capabilities':{}})
  elif m=='tools/list': ok(q,{'tools':[tool]})
  elif m=='tools/call': ok(q,{'content':[{'type':'text','text':q['params']['arguments']['text']}]})\n",
    );
    assert_eq!(used(Session::with_program(new, &|| true).unwrap()), "çay");

    // It says nothing to what it does not know, writes other things between
    // its messages, asks something itself and gives its tools in two pages.
    let old = program(
        "  print('hello'); assert '_meta' not in q.get('params',{}) or m=='server/discover'
  if m=='initialize': ok(q,{'protocolVersion':'2025-06-18','capabilities':{}})
  elif m=='notifications/initialized': ready=True
  elif m=='tools/list':
    if 'cursor' in q['params']: ok(q,{'tools':[]})
    else: ok(q,{'tools':[tool],'nextCursor':'2'})
  elif m=='tools/call':
    assert ready
    say({'jsonrpc':'2.0','id':'x','method':'ping'}); back=json.loads(sys.stdin.readline())
    ok(q,{'content':[{'type':'text','text':str(back['result'])}]})\n",
    );
    assert_eq!(used(Session::with_program(old, &|| true).unwrap()), "{}");
}

#[test]
fn a_program_that_ends_says_why_and_one_that_hangs_is_left() {
    let ends = program("  sys.exit('no such account')\n");
    let why = Session::with_program(ends, &|| true).err().unwrap();
    assert!(why.to_string().contains("no such account"), "{why}");

    let hangs = program(
        "  if m=='server/discover': ok(q,{'supportedVersions':['2026-07-28']})
  elif m=='tools/list': ok(q,{'tools':[tool]})\n",
    );
    let mut session = Session::with_program(hangs, &|| true).unwrap();
    let tool = session.tools(&|| true).unwrap().remove(0);
    let short = Duration::from_millis(300);
    assert!(session.call(&tool, &json!({}), short, &|| true).is_err());
    assert!(session.call(&tool, &json!({}), TIME, &|| false).is_err());
}

type Heard = Arc<Mutex<Vec<(String, Value)>>>;

/// An address that answers each message with what `reply` makes of it: the
/// status, more headers, and the body.
fn address(
    reply: impl Fn(&str, &Value) -> (u16, String, String) + Send + 'static,
) -> (String, Heard) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let heard = Heard::default();
    let all = heard.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = BufReader::new(stream.unwrap());
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                if stream.read_line(&mut head).unwrap() == 0 {
                    break;
                }
            }
            let length = head
                .lines()
                .find_map(|l| l.strip_prefix("Content-Length: "));
            let mut body = vec![0; length.map_or(0, |n| n.parse().unwrap())];
            stream.read_exact(&mut body).unwrap();
            let message: Value = serde_json::from_slice(&body).unwrap();
            let (status, lines, body) = reply(&head, &message);
            all.lock().unwrap().push((head, message));
            let answer = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\n{lines}\r\n{body}",
                body.len()
            );
            stream.get_mut().write_all(answer.as_bytes()).unwrap();
        }
    });
    (url, heard)
}

fn result(message: &Value, result: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": message["id"], "result": result }).to_string()
}

fn listed() -> Value {
    json!({ "tools": [{ "name": "echo", "inputSchema": { "properties":
        { "text": { "type": "string", "x-mcp-header": "Text" } } } }] })
}

#[test]
fn a_new_address_gets_its_headers_and_the_token() {
    let (url, heard) = address(|_, m| {
        let kind = "Content-Type: application/json\r\n".to_string();
        let answer = match m["method"].as_str().unwrap() {
            "server/discover" => json!({ "supportedVersions": ["2026-07-28"] }),
            "tools/list" => listed(),
            _ => json!({ "content": [{ "type": "text", "text": "yes" }] }),
        };
        (200, kind, result(m, answer))
    });
    let token = vec![("Authorization".to_string(), "Bearer abc".to_string())];
    let session = Session::with_address(&url, token, &|| true).unwrap();
    assert_eq!(used(session), "yes");
    let heard = heard.lock().unwrap();
    assert!(
        heard
            .iter()
            .all(|(head, _)| head.contains("Authorization: Bearer abc\r\n")
                && head.contains("MCP-Protocol-Version: 2026-07-28\r\n"))
    );
    let call = &heard.last().unwrap().0;
    assert!(
        call.contains("Mcp-Method: tools/call\r\nMcp-Name: echo\r\n"),
        "{call}"
    );
    assert!(
        call.contains("Mcp-Param-Text: =?base64?w6dheQ==?=\r\n"),
        "{call}"
    );
}

#[test]
fn an_old_address_keeps_its_session_and_may_answer_in_events() {
    let (url, heard) = address(|head, m| {
        let kind = "Content-Type: text/event-stream\r\n";
        let known = head.contains("Mcp-Session-Id: s1\r\n");
        match m["method"].as_str().unwrap() {
            "server/discover" => (400, String::new(), "Bad Request".into()),
            "initialize" => {
                let answer = result(m, json!({ "protocolVersion": "2025-06-18" }));
                let body = format!("event: message\ndata: {answer}\n\n");
                (200, format!("{kind}Mcp-Session-Id: s1\r\n"), body)
            }
            _ if !known => (400, String::new(), String::new()),
            "notifications/initialized" => (202, String::new(), String::new()),
            "tools/list" => (
                200,
                kind.into(),
                format!("data: {}\n\n", result(m, listed())),
            ),
            _ if m["params"]["arguments"]["text"] == "again" => (404, String::new(), String::new()),
            _ => {
                let note = json!({ "jsonrpc": "2.0", "method": "notifications/progress" });
                let answer = json!({ "content": [{ "type": "text", "text": "old" }] });
                (
                    200,
                    kind.into(),
                    format!("data: {note}\n\ndata: {}\n\n", result(m, answer)),
                )
            }
        }
    });
    assert_eq!(
        used(Session::with_address(&url, vec![], &|| true).unwrap()),
        "old"
    );
    let last = heard.lock().unwrap().last().unwrap().0.clone();
    assert!(last.contains("MCP-Protocol-Version: 2025-06-18\r\n") && !last.contains("Mcp-Method"));

    let mut session = Session::with_address(&url, vec![], &|| true).unwrap();
    let tool: Tool = session.tools(&|| true).unwrap().remove(0);
    let why = session.call(&tool, &json!({ "text": "again" }), TIME, &|| true);
    assert!(why.unwrap_err().to_string().contains(ENDED));
}

#[test]
fn a_closed_address_and_an_open_line_are_refused() {
    let (url, _) = address(|_, _| (401, String::new(), "{\"error\":{\"code\":1}}".into()));
    let why = Session::with_address(&url, vec![], &|| true).err().unwrap();
    assert!(why.to_string().contains(SIGN_IN));
    let far = Session::with_address("http://example.org/mcp", vec![], &|| true);
    assert!(far.is_err(), "no token goes over an open line");
    let line = vec![("A".to_string(), "b\r\nC: d".to_string())];
    assert!(Session::with_address(&url, line, &|| true).is_err());
}

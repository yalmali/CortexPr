//! One HTTP/1.1 request per connection, read with `httparse` (the parser that
//! hyper uses).
//!
//! The pages need few and small requests from the same computer. So there is no
//! connection reuse, no chunked request body and no HTTP/2: a request with an
//! unclear length is refused, which leaves nothing to smuggle in. An answer of
//! the model is asked for again and again while it is written instead of
//! streamed, so a browser that was signed out gets nothing more from the next
//! request on. Only files are streamed.

use http::header::{self, HeaderName, HeaderValue};
use http::{Method, Request, Response, StatusCode, Uri};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

const MAX_HEAD: usize = 16 * 1024;
const MAX_HEADERS: usize = 64;
pub const MAX_BODY: usize = 128 * 1024;
/// One piece of a file that is sent here.
pub const MAX_PIECE: usize = 1024 * 1024;
/// A download may take hours, but not stand still.
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

pub enum Body {
    Whole(Vec<u8>),
    /// So many bytes of the file, from where it stands.
    File(std::fs::File, u64),
    /// Of unknown length; ends when the sender is gone, whole or not.
    Pieces(mpsc::Receiver<Piece>),
}

/// A last one that is empty says that nothing is missing.
pub type Piece = Vec<u8>;

impl<T: Into<Vec<u8>>> From<T> for Body {
    fn from(data: T) -> Self {
        Self::Whole(data.into())
    }
}

/// The request, or the status that says what is wrong with it. None when the
/// other side left without asking anything.
pub async fn read(
    stream: &mut (impl AsyncRead + Unpin),
) -> Option<Result<Request<Vec<u8>>, StatusCode>> {
    let mut data = Vec::new();
    let (mut request, body_start, length) = loop {
        let mut chunk = [0u8; 4096];
        match stream.read(&mut chunk).await {
            Ok(n) if n > 0 => data.extend_from_slice(&chunk[..n]),
            _ => return None,
        }
        match head(&data) {
            Ok(Some(found)) => break found,
            Ok(None) if data.len() <= MAX_HEAD => {}
            Ok(None) => return Some(Err(StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE)),
            Err(status) => return Some(Err(status)),
        }
    };
    let mut body = data.split_off(body_start);
    if body.len() > length {
        // A second request would follow; nobody here sends one.
        return Some(Err(StatusCode::BAD_REQUEST));
    }
    let have = body.len();
    body.resize(length, 0);
    if stream.read_exact(&mut body[have..]).await.is_err() {
        return None;
    }
    *request.body_mut() = body;
    Some(Ok(request))
}

type Head = (Request<Vec<u8>>, usize, usize);

/// Request without its body, where the body starts, and its length.
fn head(data: &[u8]) -> Result<Option<Head>, StatusCode> {
    const BAD: StatusCode = StatusCode::BAD_REQUEST;
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut parsed = httparse::Request::new(&mut headers);
    let end = match parsed.parse(data) {
        Ok(httparse::Status::Complete(end)) => end,
        Ok(httparse::Status::Partial) => return Ok(None),
        Err(httparse::Error::TooManyHeaders) => {
            return Err(StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE);
        }
        Err(_) => return Err(BAD),
    };
    let method = Method::from_bytes(parsed.method.unwrap_or_default().as_bytes());
    let uri: Result<Uri, _> = parsed.path.unwrap_or_default().parse();
    let mut request = Request::new(Vec::new());
    *request.method_mut() = method.map_err(|_| BAD)?;
    *request.uri_mut() = uri.map_err(|_| BAD)?;
    for h in parsed.headers.iter() {
        let name = HeaderName::from_bytes(h.name.as_bytes()).map_err(|_| BAD)?;
        let value = HeaderValue::from_bytes(h.value).map_err(|_| BAD)?;
        // Said twice, these could be read in two ways.
        let single = [
            header::HOST,
            header::ORIGIN,
            header::CONTENT_LENGTH,
            header::AUTHORIZATION,
        ];
        if single.contains(&name) && request.headers().contains_key(&name) {
            return Err(BAD);
        }
        request.headers_mut().append(name, value);
    }
    if request.headers().contains_key(header::TRANSFER_ENCODING) {
        return Err(StatusCode::LENGTH_REQUIRED);
    }
    let length = match request.headers().get(header::CONTENT_LENGTH) {
        None => 0,
        Some(value) => value
            .to_str()
            .ok()
            .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|v| v.parse().ok())
            .ok_or(BAD)?,
    };
    let piece =
        request.method() == Method::PUT && request.uri().path().starts_with("/api/files/upload/");
    if length > if piece { MAX_PIECE } else { MAX_BODY } {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    Ok(Some((request, end, length)))
}

pub async fn write(
    stream: &mut (impl AsyncWrite + Unpin),
    answer: Response<Body>,
) -> std::io::Result<()> {
    let (head, body) = answer.into_parts();
    let length = match &body {
        Body::Whole(data) => format!("content-length: {}", data.len()),
        Body::File(_, length) => format!("content-length: {length}"),
        Body::Pieces(_) => "transfer-encoding: chunked".to_string(),
    };
    let mut out = format!(
        "HTTP/1.1 {} {}\r\n{length}\r\nconnection: close\r\n",
        head.status.as_u16(),
        head.status.canonical_reason().unwrap_or(""),
    )
    .into_bytes();
    for (name, value) in &head.headers {
        out.extend_from_slice(name.as_str().as_bytes());
        out.extend_from_slice(b": ");
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"\r\n");
    match body {
        Body::Whole(data) => {
            out.extend_from_slice(&data);
            send(stream, &out).await?;
        }
        Body::File(file, length) => {
            send(stream, &out).await?;
            let mut file = tokio::fs::File::from_std(file).take(length);
            let mut piece = vec![0; 64 * 1024];
            loop {
                let n = file.read(&mut piece).await?;
                if n == 0 {
                    break;
                }
                send(stream, &piece[..n]).await?;
            }
        }
        Body::Pieces(mut pieces) => {
            send(stream, &out).await?;
            loop {
                match pieces.recv().await {
                    Some(piece) if piece.is_empty() => break,
                    Some(piece) => {
                        send(stream, format!("{:x}\r\n", piece.len()).as_bytes()).await?;
                        send(stream, &piece).await?;
                        send(stream, b"\r\n").await?;
                    }
                    // Without the end the other side knows that it is not whole.
                    None => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                }
            }
            send(stream, b"0\r\n\r\n").await?;
        }
    }
    tokio::time::timeout(LONGEST_PAUSE, stream.shutdown()).await?
}

async fn send(stream: &mut (impl AsyncWrite + Unpin), data: &[u8]) -> std::io::Result<()> {
    tokio::time::timeout(LONGEST_PAUSE, stream.write_all(data)).await?
}

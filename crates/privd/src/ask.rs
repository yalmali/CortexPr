//! Requests to the helper: one line of JSON there, lines of JSON back. A line
//! with `out` is output of the command, the last one has `end` or `error`.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde_json::Value;

/// Longest line in either direction.
pub const MAX_LINE: u64 = 8 * 1024 * 1024;

/// Ask and wait for the end. `on_out` gets what a command prints.
pub fn ask(socket: &Path, request: &Value, mut on_out: impl FnMut(&str)) -> Result<Value> {
    let mut stream = UnixStream::connect(socket).context("the helper does not answer")?;
    stream.write_all(format!("{request}\n").as_bytes())?;
    let mut lines = BufReader::new(stream);
    loop {
        let mut line = String::new();
        if (&mut lines).take(MAX_LINE).read_line(&mut line)? == 0 {
            bail!("the helper ended early");
        }
        let value: Value = serde_json::from_str(&line).context("an unclear answer")?;
        match value["out"].as_str() {
            Some(text) => on_out(text),
            None => return Ok(value),
        }
    }
}

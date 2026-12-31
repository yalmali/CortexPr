//! Conversation with the model that the user chose, `POST /v1/chat/completions`.

use std::time::{Duration, Instant};

use cortex_core::{CortexError, Result};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{MAX_ANSWER_BYTES, ModelLink, Piece, reason, too_slow, unreadable};

/// How soon a stop is noticed.
const TICK: Duration = Duration::from_millis(200);
/// A large model is first loaded from the disk, and says nothing meanwhile.
const LONGEST_SILENCE: Duration = Duration::from_secs(10 * 60);
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Message {
    /// `system`, `user` or `assistant`.
    pub role: &'static str,
    pub content: String,
}

#[derive(Debug, PartialEq)]
pub enum End {
    Complete,
    /// The model reached its length limit.
    Cut,
    /// `on_text` asked to stop.
    Stopped,
}

/// What an answer took, as the program counted it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Usage {
    /// Tokens.
    pub read: u64,
    pub written: u64,
    /// What the provider charges for it; few say so.
    pub dollars: Option<f64>,
}

#[derive(Debug, PartialEq)]
pub struct Answer {
    pub end: End,
    /// Comes last, so a stopped answer has none.
    pub usage: Option<Usage>,
    /// The message as it has to be sent back, with the tools that the model
    /// wants to use and what the provider added for itself.
    pub message: Value,
}

/// One use of a tool that the model asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub id: String,
    pub tool: String,
    /// None if what the model wrote is no JSON object.
    pub input: Option<Value>,
}

impl Answer {
    pub fn calls(&self) -> Vec<Call> {
        calls_of(&self.message)
    }
}

/// The tools that a message of a model asks for.
pub fn calls_of(message: &Value) -> Vec<Call> {
    let calls = message["tool_calls"].as_array();
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let one = |call: &Value| {
        let written = text(&call["function"]["arguments"]);
        // Some models leave the braces out when a tool needs nothing.
        let written = if written.trim().is_empty() {
            "{}"
        } else {
            &written
        };
        Call {
            id: text(&call["id"]),
            tool: text(&call["function"]["name"]),
            input: serde_json::from_str(written).ok().filter(Value::is_object),
        }
    };
    calls.into_iter().flatten().map(one).collect()
}

/// Puts the parts of a streamed message together. Fields that providers add
/// (`reasoning_content` of DeepSeek, `extra_content` of Google,
/// `reasoning_details` of OpenRouter) are kept: without them the next request
/// is refused.
fn add_part(whole: &mut Value, part: &Value) {
    match (whole, part) {
        (_, Value::Null) => {}
        (Value::Object(whole), Value::Object(part)) => {
            for (name, value) in part {
                match whole.get_mut(name) {
                    // Names and ids can come again with each part.
                    Some(old) if old == value && is_fixed(name) => {}
                    Some(old) => add_part(old, value),
                    None if value.is_null() => {}
                    None => {
                        let mut first = match value {
                            Value::Array(_) => Value::Array(Vec::new()),
                            other => other.clone(),
                        };
                        if value.is_array() {
                            add_part(&mut first, value);
                        }
                        whole.insert(name.clone(), first);
                    }
                }
            }
        }
        (Value::Array(whole), Value::Array(part)) => {
            for item in part {
                let index = item.get("index").filter(|i| i.is_u64());
                let old = index.and_then(|i| whole.iter_mut().find(|w| w.get("index") == Some(i)));
                match old {
                    Some(old) => add_part(old, item),
                    None => whole.push(item.clone()),
                }
            }
        }
        (Value::String(whole), Value::String(part)) => whole.push_str(part),
        (whole, part) => *whole = part.clone(),
    }
}

fn is_fixed(name: &str) -> bool {
    matches!(name, "role" | "id" | "type" | "name" | "format" | "index")
}

impl ModelLink {
    /// Put one short question, to see that address, model and key fit
    /// together. A model that only takes long passes.
    pub fn try_out(&self) -> Result<()> {
        const LONG_ENOUGH: Duration = Duration::from_secs(20);
        let question = Message {
            role: "user",
            content: "Answer with: ok".into(),
        };
        let started = Instant::now();
        self.chat(&[question], false, |part| {
            part.is_empty() && started.elapsed() < LONG_ENOUGH
        })
        .map(|_| ())
    }

    /// Let the model answer. `on_text` gets every new part, and an empty one
    /// while nothing comes; it returns false to stop.
    ///
    /// A model on this computer is asked not to think first: without a graphics card that is
    /// most of the time of an answer, and nothing can be shown meanwhile. A
    /// program that does not know this wish is asked again without it.
    ///
    /// `exact` is for answers that have to follow given notes: small models
    /// turn a note into its opposite more often with their usual randomness.
    pub fn chat(
        &self,
        messages: &[Message],
        exact: bool,
        on_text: impl FnMut(&str) -> bool,
    ) -> Result<Answer> {
        let messages = messages.iter().map(|m| json!(m)).collect();
        self.turn(messages, &[], exact, on_text)
    }

    /// Like `chat`, for a model that can use tools: `messages` and `tools` as
    /// the interface has them.
    pub fn turn(
        &self,
        messages: Vec<Value>,
        tools: &[Value],
        exact: bool,
        mut on_text: impl FnMut(&str) -> bool,
    ) -> Result<Answer> {
        let mut input = json!({
            "model": self.model,
            "messages": messages,
            "stream": true,
        });
        if !tools.is_empty() {
            input["tools"] = json!(tools);
        }
        if self.is_far() {
            // Providers choose fitting values, and some refuse others. Some
            // refuse even this wish, or count without being asked.
            input["stream_options"] = json!({ "include_usage": true });
            return match self.talk(&input, &mut on_text) {
                // DeepSeek wants its thoughts back even where there were none.
                Err(CortexError::Validation(why)) if why.contains("reasoning_content") => {
                    let messages = input["messages"].as_array_mut();
                    for message in messages.into_iter().flatten() {
                        if message["role"] == "assistant" && message["reasoning_content"].is_null()
                        {
                            message["reasoning_content"] = json!("");
                        }
                    }
                    self.talk(&input, &mut on_text)
                }
                Err(CortexError::Validation(_)) => {
                    if let Some(fields) = input.as_object_mut() {
                        fields.remove("stream_options");
                    }
                    self.talk(&input, &mut on_text)
                }
                end => end,
            };
        }
        input["reasoning_effort"] = json!("none");
        if exact {
            input["temperature"] = json!(0.2);
            input["presence_penalty"] = json!(0);
        }
        match self.talk(&input, &mut on_text) {
            Err(CortexError::Validation(why)) if why.contains("reason") => {
                if let Some(fields) = input.as_object_mut() {
                    fields.remove("reasoning_effort");
                }
                self.talk(&input, &mut on_text)
            }
            end => end,
        }
    }

    fn talk(&self, input: &Value, on_text: &mut impl FnMut(&str) -> bool) -> Result<Answer> {
        let body = serde_json::to_vec(input)?;
        let mut reply = self.send("/chat/completions", Some(&body), TICK * 50)?;
        let mut heard = Instant::now();
        let mut lines = Vec::new();
        let mut end = None;
        let mut usage = None;
        let mut message = json!({ "role": "assistant", "content": "" });
        let mut size = 0;
        loop {
            let bytes = match reply.next(TICK)? {
                Piece::Some(bytes) => bytes,
                Piece::Quiet if heard.elapsed() > LONGEST_SILENCE => return Err(too_slow()),
                Piece::Quiet => {
                    if !on_text("") {
                        return Ok(Answer {
                            end: End::Stopped,
                            usage,
                            message,
                        });
                    }
                    continue;
                }
                Piece::End if reply.status() != 200 => {
                    return Err(self.refusal(reply.status(), &lines));
                }
                // Some programs leave the last line, `[DONE]`, out.
                Piece::End => return done(end, usage, message),
            };
            heard = Instant::now();
            size += bytes.len();
            lines.extend_from_slice(&bytes);
            if lines.len() > MAX_LINE_BYTES {
                return Err(unreadable());
            }
            if reply.status() != 200 {
                continue;
            }
            // Whole lines only: a letter can be cut between two pieces.
            while let Some(at) = lines.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = lines.drain(..=at).collect();
                match event(&line)? {
                    Event::Nothing => {}
                    Event::Done => return done(end, usage, message),
                    Event::Part {
                        delta,
                        finish,
                        count,
                    } => {
                        usage = count.or(usage);
                        add_part(&mut message, &delta);
                        if size > MAX_ANSWER_BYTES {
                            return Err(unreadable());
                        }
                        if !on_text(delta["content"].as_str().unwrap_or_default()) {
                            return Ok(Answer {
                                end: End::Stopped,
                                usage,
                                message,
                            });
                        }
                        end = finish.or(end);
                    }
                }
            }
        }
    }
}

fn done(end: Option<End>, usage: Option<Usage>, mut message: Value) -> Result<Answer> {
    let early = "the model program ended before the answer was complete";
    let end = end.ok_or_else(|| CortexError::Unavailable(early.into()))?;
    // The place in the stream is not part of a message.
    let calls = message.get_mut("tool_calls").and_then(Value::as_array_mut);
    for (at, call) in calls.into_iter().flatten().enumerate() {
        if let Some(fields) = call.as_object_mut() {
            fields.remove("index");
            // Some programs give no id, but want one back with the result.
            if fields.get("id").and_then(Value::as_str).unwrap_or_default() == "" {
                fields.insert("id".into(), json!(format!("call_{at}")));
            }
        }
    }
    Ok(Answer {
        end,
        usage,
        message,
    })
}

enum Event {
    Nothing,
    Done,
    Part {
        delta: Value,
        finish: Option<End>,
        count: Option<Usage>,
    },
}

/// One line of a stream of server-sent events.
fn event(line: &[u8]) -> Result<Event> {
    let line = std::str::from_utf8(line).map_err(|_| unreadable())?.trim();
    let Some(data) = line.strip_prefix("data:").map(str::trim) else {
        return Ok(Event::Nothing);
    };
    if data == "[DONE]" {
        return Ok(Event::Done);
    }
    let value: Value = serde_json::from_str(data).map_err(|_| unreadable())?;
    if !value["error"].is_null() {
        return Err(CortexError::Unavailable(format!(
            "the model program stopped{}",
            reason(data.as_bytes())
        )));
    }
    let choice = &value["choices"][0];
    let usage = &value["usage"];
    let count = usage["prompt_tokens"].as_u64().map(|read| Usage {
        read,
        written: usage["completion_tokens"].as_u64().unwrap_or_default(),
        dollars: usage["cost"].as_f64().filter(|c| *c >= 0.0),
    });
    Ok(Event::Part {
        delta: choice["delta"].clone(),
        finish: match choice["finish_reason"].as_str() {
            None => None,
            Some("length") => Some(End::Cut),
            Some(_) => Some(End::Complete),
        },
        count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_streamed_use_of_tools_is_put_together_with_what_providers_add() {
        let mut message = json!({ "role": "assistant", "content": "" });
        for part in [
            json!({ "role": "assistant", "content": null, "reasoning_content": "Let " }),
            json!({ "reasoning_content": "me see", "tool_calls": [{ "index": 0, "id": "a",
                "type": "function", "function": { "name": "look", "arguments": "" },
                "extra_content": { "google": { "thought_signature": "s1" } } }] }),
            json!({ "tool_calls": [{ "index": 0, "function": { "arguments": "{\"command\":" } }] }),
            json!({ "tool_calls": [{ "index": 1, "id": "b", "type": "function",
                "function": { "name": "machine", "arguments": "" } }] }),
            json!({ "tool_calls": [{ "index": 0, "id": "a", "type": "function",
                "function": { "name": "look", "arguments": "\"ls\"}" } }] }),
            json!({ "content": "ok", "reasoning_details": [{ "type": "x", "data": "1" }] }),
            json!({ "reasoning_details": [{ "type": "x", "data": "2" }] }),
        ] {
            add_part(&mut message, &part);
        }
        let answer = done(Some(End::Complete), None, message).unwrap();
        assert_eq!(answer.message["reasoning_content"], "Let me see");
        assert_eq!(answer.message["content"], "ok");
        assert_eq!(
            answer.message["reasoning_details"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let first = &answer.message["tool_calls"][0];
        assert_eq!(first["extra_content"]["google"]["thought_signature"], "s1");
        assert!(first.get("index").is_none());
        let calls = answer.calls();
        assert_eq!(
            (calls[0].id.as_str(), calls[0].tool.as_str()),
            ("a", "look")
        );
        assert_eq!(calls[0].input, Some(json!({ "command": "ls" })));
        assert_eq!(calls[1].input, Some(json!({})));
    }
}

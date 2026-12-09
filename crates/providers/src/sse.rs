//! Incremental Server-Sent Events (SSE) frame parser for streaming HTTP responses.

use std::collections::VecDeque;

use futures::StreamExt;
use reqwest::Response;

use crate::types::{ChatEvent, ChatStream, ProviderError};

/// A single parsed SSE event frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    /// Optional `event:` field value.
    pub event: Option<String>,
    /// Joined `data:` payload lines.
    pub data: String,
}

/// Incremental SSE parser resilient to arbitrary chunk boundaries and `\r\n` endings.
#[derive(Debug, Default)]
pub struct SseParser {
    buffer: String,
    current_event: Option<String>,
    data_lines: Vec<String>,
}

impl SseParser {
    /// Creates a new empty SSE parser.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds raw UTF-8 text chunk into the parser and returns any completed events.
    pub fn push_chunk(&mut self, chunk: &str) -> Vec<SseEvent> {
        self.buffer.push_str(chunk);
        let mut events = Vec::new();

        while let Some(newline_pos) = self.buffer.find('\n') {
            let mut line = self.buffer[..newline_pos].to_string();
            self.buffer.drain(..=newline_pos);
            if line.ends_with('\r') {
                line.pop();
            }
            self.process_line(&line, &mut events);
        }

        events
    }

    /// Flushes any trailing buffered frame on EOF.
    pub fn finish(&mut self) -> Vec<SseEvent> {
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            let mut tail = std::mem::take(&mut self.buffer);
            if tail.ends_with('\r') {
                tail.pop();
            }
            self.process_line(&tail, &mut events);
        }
        self.flush_frame(&mut events);
        events
    }

    fn process_line(&mut self, line: &str, out: &mut Vec<SseEvent>) {
        if line.is_empty() {
            self.flush_frame(out);
            return;
        }
        if line.starts_with(':') {
            return;
        }
        if let Some(rest) = line.strip_prefix("event:") {
            self.current_event = Some(rest.trim_start().to_string());
        } else if let Some(rest) = line.strip_prefix("data:") {
            let value = rest.strip_prefix(' ').unwrap_or(rest);
            self.data_lines.push(value.to_string());
        }
    }

    fn flush_frame(&mut self, out: &mut Vec<SseEvent>) {
        if self.data_lines.is_empty() && self.current_event.is_none() {
            return;
        }
        let data = self.data_lines.join("\n");
        let event = self.current_event.take();
        self.data_lines.clear();
        if !data.is_empty() || event.is_some() {
            out.push(SseEvent { event, data });
        }
    }
}

/// Converts a streaming `reqwest::Response` of SSE frames into a normalized [`ChatStream`].
pub fn sse_chat_stream<F, E>(response: Response, on_event: F, on_eof: E) -> ChatStream
where
    F: FnMut(SseEvent) -> Result<Vec<ChatEvent>, ProviderError> + Send + 'static,
    E: FnMut() -> Vec<ChatEvent> + Send + 'static,
{
    let byte_stream = response.bytes_stream();
    let parser = SseParser::new();
    let pending: VecDeque<Result<ChatEvent, ProviderError>> = VecDeque::new();
    let done = false;

    let stream = futures::stream::unfold(
        (byte_stream, parser, pending, done, on_event, on_eof),
        move |(mut byte_stream, mut parser, mut pending, mut done, mut on_event, mut on_eof)| async move {
            loop {
                if let Some(item) = pending.pop_front() {
                    return Some((item, (byte_stream, parser, pending, done, on_event, on_eof)));
                }
                if done {
                    return None;
                }

                match byte_stream.next().await {
                    Some(Ok(bytes)) => {
                        let text = String::from_utf8_lossy(&bytes);
                        for ev in parser.push_chunk(&text) {
                            match on_event(ev) {
                                Ok(mapped) => {
                                    for item in mapped {
                                        pending.push_back(Ok(item));
                                    }
                                }
                                Err(err) => {
                                    pending.push_back(Err(err));
                                    done = true;
                                    break;
                                }
                            }
                        }
                    }
                    Some(Err(err)) => {
                        pending.push_back(Err(ProviderError::Transport(err.to_string())));
                        done = true;
                    }
                    None => {
                        for ev in parser.finish() {
                            match on_event(ev) {
                                Ok(mapped) => {
                                    for item in mapped {
                                        pending.push_back(Ok(item));
                                    }
                                }
                                Err(err) => {
                                    pending.push_back(Err(err));
                                    break;
                                }
                            }
                        }
                        for item in on_eof() {
                            pending.push_back(Ok(item));
                        }
                        done = true;
                    }
                }
            }
        },
    );

    Box::pin(stream)
}

#[cfg(test)]
mod tests {
    use super::{SseEvent, SseParser};

    #[test]
    fn parses_split_sse_chunks_with_named_events_and_crlf() {
        let mut parser = SseParser::new();
        let e1 = parser.push_chunk("event: content_block_delta\r\nda");
        assert!(e1.is_empty());

        let e2 = parser.push_chunk("ta: {\"text\":\"hel\"}\r\n\r\ndata: [DONE]\n\n");
        assert_eq!(
            e2,
            vec![
                SseEvent {
                    event: Some("content_block_delta".to_string()),
                    data: "{\"text\":\"hel\"}".to_string(),
                },
                SseEvent {
                    event: None,
                    data: "[DONE]".to_string(),
                },
            ]
        );
    }
}

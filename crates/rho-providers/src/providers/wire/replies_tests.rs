use super::Case;
use serde_json::{json, Value};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    Chat,
    Responses,
    Messages,
    Gemini,
    Decision,
}

pub(super) struct Reply {
    status: u16,
    pub events: Vec<String>,
    pub broken: bool,
    body: Option<String>,
}

impl Reply {
    pub fn new(format: Format, case: Case) -> Self {
        let error = match case {
            Case::Unauthorized => Some((401, "invalid_api_key", "Invalid key")),
            Case::Busy => Some((429, "rate_limit_error", "Too many requests")),
            Case::Quota => Some((429, "insufficient_quota",
                "You exceeded your current quota, please check your plan and billing details.")),
            Case::Overflow => Some((400, "context_length_exceeded", match format {
                Format::Messages => "prompt is too long: 101 tokens > 100 maximum",
                Format::Gemini => "The input token count (101) exceeds the maximum number of tokens allowed (100)",
                Format::Chat | Format::Responses | Format::Decision => "This model's maximum context length is 100 tokens",
            })),
            Case::Unavailable => Some((503, "server_error", "Unavailable")),
            Case::Short | Case::Long | Case::Tools | Case::Picture | Case::Parallel
            | Case::Cut | Case::BlockedPrompt | Case::StreamError | Case::Compact | Case::Thinking(_) | Case::Priority | Case::AnyOfTool => None,
        };
        let mut reply = Self {
            status: 200,
            events: vec![],
            broken: case == Case::Cut,
            body: None,
        };
        if let Some((status, kind, message)) = error {
            reply.status = status;
            reply.body =
                Some(json!({"error":{"code":kind,"type":kind,"message":message}}).to_string());
            return reply;
        }
        let calls = case == Case::Parallel;
        let mut events = match format {
            Format::Messages => anthropic(calls),
            Format::Gemini if case == Case::BlockedPrompt => vec![json!({
                "promptFeedback":{"blockReason":"SAFETY"},
                "usageMetadata":{"promptTokenCount":4,"totalTokenCount":4}
            })],
            Format::Chat if case == Case::StreamError => vec![
                json!({"choices":[], "usage":{"prompt_tokens":2,"completion_tokens":0,"total_tokens":2}}),
                json!({"error":{"type":"invalid_request_error", "code":"model_not_found", "message":"model not found"}}),
            ],
            Format::Gemini => gemini(calls),
            Format::Chat => chat(calls),
            Format::Responses => responses(calls, case == Case::Compact),
            Format::Decision => {
                reply.body = Some(
                    json!({
                        "model":"jev-latest", "answers":{"done":{"type":"noul","noul":0.8}},
                        "usage":{"input_tokens":10,"output_tokens":0}
                    })
                    .to_string(),
                );
                return reply;
            }
        };
        if reply.broken {
            // Stop after the first text delta, before any finish or stop event.
            events.truncate(match format {
                Format::Gemini => 1,
                Format::Chat | Format::Responses => 2,
                Format::Messages => 3,
                Format::Decision => unreachable!(),
            });
        }
        reply.events = events.into_iter().map(|v| v.to_string()).collect();
        reply
    }
    pub fn http(&self, url: &str) -> String {
        let (mime, body) = if let Some(body) = &self.body {
            ("application/json", body.clone())
        } else if url.ends_with("/responses/compact") {
            let body = json!({
                "id":"cmp_1", "object":"response.compaction", "output":[marker()],
                "usage":{"input_tokens":12,"output_tokens":3,"total_tokens":15}
            });
            ("application/json", body.to_string())
        } else {
            let mut sse = String::new();
            for event in &self.events {
                sse.push_str(&format!("data: {event}\n\n"));
            }
            if !self.broken && url.ends_with("/chat/completions") {
                sse.push_str("data: [DONE]\n\n");
            }
            ("text/event-stream", sse)
        };
        let retry = if self.status == 429 {
            "retry-after: 7\r\n"
        } else {
            ""
        };
        format!("HTTP/1.1 {} Fixture\r\n{retry}content-type: {mime}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",self.status,body.len())
    }
}

fn chat(calls: bool) -> Vec<Value> {
    let mut events =
        vec![json!({"choices":[{"index":0,"delta":{"role":"assistant","content":""}}]})];
    let mut delta = json!({"content":"hello"});
    if calls {
        delta["tool_calls"] = json!([0, 1].map(|i| json!({
            "index":i, "id":format!("call_{i}"), "type":"function",
            "function":{"name":"read", "arguments":json!({"n":i}).to_string()}
        })));
    }
    events.push(json!({"choices":[{"index":0,"delta":delta}]}));
    let finish = if calls { "tool_calls" } else { "stop" };
    events.push(json!({"choices":[{"index":0,"delta":{},"finish_reason":finish}]}));
    events.push(
        json!({"choices":[],"usage":{"prompt_tokens":2,"completion_tokens":3,"total_tokens":5}}),
    );
    events
}

fn gemini(calls: bool) -> Vec<Value> {
    let mut parts = vec![json!({"text":"lo"})];
    if calls {
        for i in 0..2 {
            parts.push(
                json!({"functionCall":{"id":format!("call_{i}"),"name":"read","args":{"n":i}}}),
            );
        }
    }
    vec![
        json!({"candidates":[{"content":{"role":"model","parts":[{"text":""},{"text":"hel"}]}}],"usageMetadata":{"promptTokenCount":1,"candidatesTokenCount":1,"totalTokenCount":2}}),
        json!({"candidates":[{"content":{"role":"model","parts":parts},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":2,"candidatesTokenCount":3,"totalTokenCount":5}}),
    ]
}

fn anthropic(calls: bool) -> Vec<Value> {
    let mut events = vec![
        json!({"type":"message_start","message":{"id":"msg_1","role":"assistant","content":[],"usage":{"input_tokens":2,"output_tokens":0}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hello"}}),
        json!({"type":"content_block_stop","index":0}),
    ];
    if calls {
        for i in 0..2 {
            events.extend([
                json!({"type":"content_block_start","index":i+1,"content_block":{"type":"tool_use","id":format!("call_{i}"),"name":"read","input":{}}}),
                json!({"type":"content_block_delta","index":i+1,"delta":{"type":"input_json_delta","partial_json":json!({"n":i}).to_string()}}),
                json!({"type":"content_block_stop","index":i+1}),
            ]);
        }
    }
    events.push(json!({"type":"message_delta","delta":{"stop_reason":if calls{"tool_use"}else{"end_turn"}},"usage":{"output_tokens":3}}));
    events.push(json!({"type":"message_stop"}));
    events
}

fn marker() -> Value {
    json!({"type":"compaction","id":"cmp_1","encrypted_content":"blob"})
}

fn responses(calls: bool, compact: bool) -> Vec<Value> {
    let mut events = vec![json!({"type":"response.created","response":{"id":"resp_1"}})];
    let mut output = vec![];
    if compact {
        output.push(marker());
    } else {
        events.push(json!({"type":"response.output_text.delta","output_index":0,"delta":"hello"}));
        output.push(json!({"type":"message","id":"msg_1","role":"assistant","content":[{"type":"output_text","text":"hello"}]}));
        if calls {
            for i in 0..2 {
                output.push(json!({"type":"function_call","id":format!("fc_{i}"),"call_id":format!("call_{i}"),"name":"read","arguments":json!({"n":i}).to_string()}));
            }
        }
    }
    for (i, item) in output.iter().enumerate() {
        events.push(json!({"type":"response.output_item.done","output_index":i,"item":item}));
    }
    events.push(json!({"type":"response.completed","response":{"id":"resp_1","status":"completed","output":output,"usage":{"input_tokens":2,"output_tokens":3,"total_tokens":5}}}));
    events
}

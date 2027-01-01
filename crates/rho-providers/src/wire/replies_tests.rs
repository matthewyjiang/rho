use super::Case;
use serde_json::{json, Value};

pub(super) struct Reply {
    status: u16,
    pub events: Vec<String>,
    pub broken: bool,
    body: Option<String>,
}
impl Reply {
    pub fn new(format: &str, case: Case) -> Self {
        let error=match case {
 Case::Unauthorized=>Some((401,"invalid_api_key","Invalid key")),
 Case::Busy=>Some((429,"rate_limit_error","Too many requests")),
 Case::Quota=>Some((429,"insufficient_quota","You exceeded your current quota, please check your plan and billing details.")),
 Case::Overflow=>Some((400,"context_length_exceeded",match format {"messages"=>"prompt is too long: 101 tokens > 100 maximum", "gemini"=>"The input token count (101) exceeds the maximum number of tokens allowed (100)",_=>"This model's maximum context length is 100 tokens"})),
 Case::Unavailable=>Some((503,"server_error","Unavailable")),
 _=>None,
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
        if format == "decision" {
            reply.body=Some(json!({"model":"jev","answers":{"done":{"type":"noul","noul":0.8}},"usage":{"input_tokens":10,"output_tokens":0}}).to_string());
            return reply;
        }
        let calls = case == Case::Parallel;
        let mut events = match format {
            "messages" => anthropic(calls),
            "gemini" => gemini(calls),
            "chat" => chat(calls),
            "responses" => responses(calls, case == Case::Compact),
            _ => panic!("{format}"),
        };
        if reply.broken {
            events.truncate(
                events
                    .iter()
                    .position(|v| v.to_string().contains("hello"))
                    .unwrap()
                    + 1,
            );
        }
        reply.events = events.into_iter().map(|v| v.to_string()).collect();
        reply
    }
    pub fn http(&self, url: &str) -> String {
        let (mime, body) = if let Some(body) = &self.body {
            ("application/json", body.clone())
        } else if url.ends_with("/responses/compact") {
            ("application/json",json!({"id":"cmp_1","object":"response.compaction","output":[marker()],"usage":{"input_tokens":12,"output_tokens":3,"total_tokens":15}}).to_string())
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
        delta["tool_calls"]=json!([0,1].map(|i|json!({"index":i,"id":format!("call_{i}"),"type":"function","function":{"name":"read","arguments":format!(r#"{{"n":{i}}}"#)}})));
    }
    events.push(json!({"choices":[{"index":0,"delta":delta,"finish_reason":if calls{"tool_calls"}else{"stop"}}]}));
    events.push(
        json!({"choices":[],"usage":{"prompt_tokens":2,"completion_tokens":3,"total_tokens":5}}),
    );
    events
}
fn gemini(calls: bool) -> Vec<Value> {
    let mut parts = vec![json!({"text":"hello"})];
    if calls {
        for i in 0..2 {
            parts.push(
                json!({"functionCall":{"id":format!("call_{i}"),"name":"read","args":{"n":i}}}),
            );
        }
    }
    vec![
        json!({"candidates":[{"content":{"role":"model","parts":[{"text":""}]}}],"usageMetadata":{"promptTokenCount":2,"totalTokenCount":2}}),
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
 json!({"type":"content_block_delta","index":i+1,"delta":{"type":"input_json_delta","partial_json":format!(r#"{{"n":{i}}}"#)}}),
 json!({"type":"content_block_stop","index":i+1})]);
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
                output.push(json!({"type":"function_call","id":format!("fc_{i}"),"call_id":format!("call_{i}"),"name":"read","arguments":format!(r#"{{"n":{i}}}"#)}));
            }
        }
    }
    for (i, item) in output.iter().enumerate() {
        events.push(json!({"type":"response.output_item.done","output_index":i,"item":item}));
    }
    events.push(json!({"type":"response.completed","response":{"id":"resp_1","status":"completed","output":output,"usage":{"input_tokens":2,"output_tokens":3,"total_tokens":5}}}));
    events
}

//! Protect copies at the provider and recording boundaries. Never edit the
//! response passed to dispatch, nor scan serialized JSON as a single string.
use crate::events::TimestampedEvent;
use mh_model::{ChatMessage, ContentPart, MessageContent};
use mh_policy::{redact_pii_text, redact_record_text};
use serde_json::Value;

type Filter = fn(&str) -> String;

fn filter_json(value: &mut Value, filter: Filter, event: bool) {
    match value {
        Value::Object(fields) => {
            for (key, child) in fields {
                if event && key == "arguments" {
                    if let Value::String(args) = child {
                        filter_arguments(args, filter);
                        continue;
                    }
                }
                if matches!(
                    key.to_ascii_lowercase().as_str(),
                    "password"
                        | "passwd"
                        | "api_key"
                        | "apikey"
                        | "api-key"
                        | "access_token"
                        | "refresh_token"
                        | "otp"
                        | "passcode"
                        | "验证码"
                        | "密码"
                ) {
                    *child = Value::String("[REDACTED]".into());
                } else {
                    filter_json(child, filter, event);
                }
            }
        }
        Value::Array(values) => {
            for child in values {
                filter_json(child, filter, event);
            }
        }
        Value::String(s) => *s = filter(s),
        _ => {}
    }
}

fn filter_arguments(args: &mut String, filter: Filter) {
    if let Ok(mut value) = serde_json::from_str::<Value>(args) {
        filter_json(&mut value, filter, false);
        *args = value.to_string();
    } else {
        *args = filter(args);
    }
}

pub(crate) fn filter_messages(messages: &mut [ChatMessage], record: bool) {
    let filter: Filter = if record {
        redact_record_text
    } else {
        redact_pii_text
    };
    for (index, msg) in messages.iter_mut().enumerate() {
        if index == 0 && msg.role == "system" {
            continue;
        }
        match &mut msg.content {
            Some(MessageContent::Text(text)) => *text = filter(text),
            Some(MessageContent::Parts(parts)) => {
                for part in parts {
                    if let ContentPart::Text { text } = part {
                        *text = filter(text);
                    }
                }
            }
            None => {}
        }
        if let Some(reasoning) = &mut msg.reasoning_content {
            *reasoning = filter(reasoning);
        }
        for call in msg.tool_calls.iter_mut().flatten() {
            filter_arguments(&mut call.function.arguments, filter);
        }
    }
}

// Use the wire representation to cover nested actions, approvals, cards,
// todo lists and future event fields without modifying an executable action.
pub(crate) fn event_bytes(ev: &TimestampedEvent) -> serde_json::Result<Vec<u8>> {
    let mut json: Value = serde_json::from_slice(&serde_json::to_vec(ev)?)?;
    filter_json(&mut json, redact_record_text, true);
    serde_json::to_vec(&json)
}

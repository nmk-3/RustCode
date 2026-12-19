//! HTTP の通信(`network` 権限)。別スレッドで行う。
//!
//! 中止してもその場では通信を打ち切れないので、時間の上限まで残るが、結果は捨てる。
use std::collections::BTreeMap;
use std::io::Read;
use std::time::Duration;

use serde_json::{Value, json};
use ureq::http::{Method, Request, Uri};

use super::{CallCx, HostCall, HostError, Outcome};
use crate::plugin::tasks::TaskSink;

const MAX_URL_BYTES: usize = 8 * 1024;
const MAX_HEADERS: usize = 64;
const MAX_REQUEST_BYTES: usize = 16 * 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MAX_TIMEOUT_MS: u64 = 5 * 60 * 1000;

struct Plan {
    request: Request<()>,
    body: Option<String>,
    timeout: Duration,
    /// この PC 自身への通信はプロキシを通さない。
    local: bool,
}

fn plan(
    method: Option<String>,
    url: &str,
    headers: BTreeMap<String, String>,
    body: Option<String>,
    timeout_ms: Option<u64>,
) -> Result<Plan, HostError> {
    let invalid = |what: &str| HostError::invalid(crate::tr!("Invalid {what}", what = what));
    if url.len() > MAX_URL_BYTES {
        return Err(invalid("URL "));
    }
    let uri: Uri = url.parse().map_err(|_| invalid("URL "))?;
    if !matches!(uri.scheme_str(), Some("http" | "https")) || uri.host().is_none() {
        return Err(HostError::invalid(crate::tr!("The URL must start with http:// or https://")));
    }
    let local = matches!(uri.host(), Some("localhost" | "127.0.0.1" | "[::1]"));
    let method = match method {
        Some(method) => Method::from_bytes(method.to_ascii_uppercase().as_bytes()).map_err(|_| invalid("method "))?,
        None if body.is_some() => Method::POST,
        None => Method::GET,
    };
    if headers.len() > MAX_HEADERS {
        return Err(HostError::limit(crate::tr!("Too many headers")));
    }
    if body.as_ref().is_some_and(|b| b.len() > MAX_REQUEST_BYTES) {
        return Err(HostError::limit(crate::tr!("The content to send is too large")));
    }
    // 長さのない POST を受け付けないサーバーがあるので、空の本文を付ける。
    let body = match body {
        None if matches!(method, Method::POST | Method::PUT | Method::PATCH) => Some(String::new()),
        body => body,
    };
    let mut builder = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        builder = builder.header(name, value);
    }
    let request = builder.body(()).map_err(|_| invalid(&crate::tr!("headers")))?;
    let timeout = Duration::from_millis(timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS).clamp(1, MAX_TIMEOUT_MS));
    Ok(Plan { request, body, timeout, local })
}

/// `Content-Type` の charset に従って文字列にする(指定がなければ UTF-8)。
fn decode_body(bytes: &[u8], content_type: &str) -> String {
    let charset = content_type
        .split(';')
        .filter_map(|part| part.trim().split_once('='))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("charset"))
        .and_then(|(_, label)| encoding_rs::Encoding::for_label(label.trim().trim_matches('"').as_bytes()));
    match charset {
        Some(encoding) => encoding.decode(bytes).0.into_owned(),
        None => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn send(plan: Plan, sink: &TaskSink) -> Result<Value, HostError> {
    let failed = |e: &dyn std::fmt::Display| HostError::io(crate::tr!("Could not connect: {error}", error = e));
    let mut config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(plan.timeout))
        .user_agent("RustCode-Plugin")
        .allow_non_standard_methods(true);
    if plan.local {
        config = config.proxy(None);
    }
    let agent = ureq::Agent::new_with_config(config.build());
    let (parts, ()) = plan.request.into_parts();
    let response = match plan.body {
        Some(body) => agent.run(Request::from_parts(parts, body)),
        None => agent.run(Request::from_parts(parts, ())),
    };
    let mut response = response.map_err(|e| failed(&e))?;
    let status = response.status().as_u16();
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in response.headers() {
        let value = String::from_utf8_lossy(value.as_bytes());
        headers
            .entry(name.as_str().to_owned())
            .and_modify(|all| {
                all.push_str(", ");
                all.push_str(&value);
            })
            .or_insert_with(|| value.clone().into_owned());
    }
    let mut body = Vec::new();
    let mut reader = response.body_mut().as_reader();
    let mut buffer = vec![0; 64 * 1024];
    let mut truncated = false;
    loop {
        if sink.cancelled() {
            return Err(HostError::failed(crate::tr!("Cancelled")));
        }
        let n = reader.read(&mut buffer).map_err(|e| failed(&e))?;
        if n == 0 {
            break;
        }
        let room = MAX_RESPONSE_BYTES - body.len();
        body.extend_from_slice(&buffer[..n.min(room)]);
        if n > room {
            truncated = true;
            break;
        }
    }
    let text = decode_body(&body, headers.get("content-type").map_or("", String::as_str));
    Ok(json!({ "status": status, "headers": headers, "body": text, "truncated": truncated }))
}

pub(super) fn handle(cx: &mut CallCx, request: HostCall) -> Result<Outcome, HostError> {
    let HostCall::HttpRequest { method, url, headers, body, timeout_ms } = request else {
        return Err(HostError::unavailable("http"));
    };
    let plan = plan(method, &url, headers, body, timeout_ms)?;
    let permit = cx.services.tasks.permit(cx.info.instance)?;
    let task = cx.services.tasks.spawn(cx.info.instance, move |sink| {
        // スレッドが終わるまで持ち続ける。
        let _permit = permit;
        if sink.cancelled() {
            return;
        }
        let result = send(plan, &sink);
        sink.finish(result);
    })?;
    Ok(Outcome::Pending(task))
}

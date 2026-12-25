use crate::parse_http_url;
use wasi::http::outgoing_handler;
use wasi::http::types::{Fields, Method, OutgoingBody, OutgoingRequest};

pub(crate) fn wasi_put_file_range(
    file_path: &std::path::Path,
    offset: u64,
    len: u64,
    url: &str,
    upload_token: &str,
) -> Result<(), String> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = std::fs::File::open(file_path).map_err(|e| e.to_string())?;
    if offset > 0 {
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| e.to_string())?;
    }

    let (scheme, authority, path_with_query) = parse_http_url(url)?;
    let headers = Fields::new();
    headers
        .append("content-type", b"application/octet-stream")
        .map_err(|e| format!("{e:?}"))?;
    if !upload_token.is_empty() {
        headers
            .append("x-upload-token", upload_token.as_bytes())
            .map_err(|e| format!("{e:?}"))?;
    }

    let req = OutgoingRequest::new(headers);
    req.set_method(&Method::Put)
        .map_err(|_| "set_method failed".to_string())?;
    req.set_scheme(Some(&scheme))
        .map_err(|_| "set_scheme failed".to_string())?;
    req.set_authority(Some(&authority))
        .map_err(|_| "set_authority failed".to_string())?;
    req.set_path_with_query(Some(&path_with_query))
        .map_err(|_| "set_path failed".to_string())?;

    let outgoing_body = req.body().map_err(|_| "req.body failed".to_string())?;
    let future_resp = outgoing_handler::handle(req, None)
        .map_err(|e| format!("outgoing_handler::handle error: {e:?}"))?;

    {
        let out_stream = outgoing_body
            .write()
            .map_err(|_| "outgoing_body.write failed".to_string())?;
        let mut remaining = len;
        let mut buf = [0u8; 4096];
        while remaining > 0 {
            let to_read = (remaining as usize).min(buf.len());
            let n = file.read(&mut buf[..to_read]).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            out_stream
                .blocking_write_and_flush(&buf[..n])
                .map_err(|e| format!("blocking_write_and_flush error: {e:?}"))?;
            remaining -= n as u64;
        }
    }
    OutgoingBody::finish(outgoing_body, None).map_err(|e| format!("finish body error: {e:?}"))?;

    let incoming_resp = loop {
        if let Some(res) = future_resp.get() {
            let inner = res.map_err(|_| "future_resp consumed".to_string())?;
            break inner.map_err(|e| format!("HTTP PUT failed: {e:?}"))?;
        }
        let pollable = future_resp.subscribe();
        pollable.block();
    };

    let status = incoming_resp.status();
    if !(200..300).contains(&status) {
        return Err(format!("HTTP PUT returned status {status}"));
    }
    Ok(())
}

pub(crate) fn wasi_post_empty(
    url: &str,
    token_header: &str,
    token_val: &str,
    body_bytes: &[u8],
) -> Result<(), String> {
    let (scheme, authority, path_with_query) = parse_http_url(url)?;
    let headers = Fields::new();
    if !token_val.is_empty() {
        headers
            .append(token_header, token_val.as_bytes())
            .map_err(|e| format!("{e:?}"))?;
    }

    let req = OutgoingRequest::new(headers);
    req.set_method(&Method::Post)
        .map_err(|_| "set_method failed".to_string())?;
    req.set_scheme(Some(&scheme))
        .map_err(|_| "set_scheme failed".to_string())?;
    req.set_authority(Some(&authority))
        .map_err(|_| "set_authority failed".to_string())?;
    req.set_path_with_query(Some(&path_with_query))
        .map_err(|_| "set_path failed".to_string())?;

    let outgoing_body = req.body().map_err(|_| "req.body failed".to_string())?;
    let future_resp = outgoing_handler::handle(req, None)
        .map_err(|e| format!("outgoing_handler::handle error: {e:?}"))?;

    {
        let out_stream = outgoing_body
            .write()
            .map_err(|_| "outgoing_body.write failed".to_string())?;
        for chunk in body_bytes.chunks(4096) {
            out_stream
                .blocking_write_and_flush(chunk)
                .map_err(|e| format!("write error: {e:?}"))?;
        }
    }
    OutgoingBody::finish(outgoing_body, None).map_err(|e| format!("finish error: {e:?}"))?;

    let incoming_resp = loop {
        if let Some(res) = future_resp.get() {
            let inner = res.map_err(|_| "future_resp consumed".to_string())?;
            break inner.map_err(|e| format!("HTTP POST failed: {e:?}"))?;
        }
        let pollable = future_resp.subscribe();
        pollable.block();
    };
    let status = incoming_resp.status();
    if !(200..300).contains(&status) {
        return Err(format!("HTTP POST returned status {status}"));
    }
    Ok(())
}

pub(crate) fn wasi_download_to_file(
    url: &str,
    distribute_token: &str,
    part_path: &std::path::Path,
    expected_size: Option<u64>,
) -> Result<(), String> {
    use std::io::Write;

    let (scheme, authority, path_with_query) = parse_http_url(url)?;
    let headers = Fields::new();
    if !distribute_token.is_empty() {
        headers
            .append("x-distribute-token", distribute_token.as_bytes())
            .map_err(|e| format!("{e:?}"))?;
    }

    let req = OutgoingRequest::new(headers);
    req.set_method(&Method::Get)
        .map_err(|_| "set_method failed".to_string())?;
    req.set_scheme(Some(&scheme))
        .map_err(|_| "set_scheme failed".to_string())?;
    req.set_authority(Some(&authority))
        .map_err(|_| "set_authority failed".to_string())?;
    req.set_path_with_query(Some(&path_with_query))
        .map_err(|_| "set_path failed".to_string())?;

    let future_resp = outgoing_handler::handle(req, None)
        .map_err(|e| format!("outgoing_handler::handle error: {e:?}"))?;

    let incoming_resp = loop {
        if let Some(res) = future_resp.get() {
            let inner = res.map_err(|_| "future_resp consumed".to_string())?;
            break inner.map_err(|e| format!("HTTP GET failed: {e:?}"))?;
        }
        let pollable = future_resp.subscribe();
        pollable.block();
    };

    let status = incoming_resp.status();
    if !(200..300).contains(&status) {
        return Err(format!("HTTP GET returned status {status}"));
    }

    let incoming_body = incoming_resp
        .consume()
        .map_err(|_| "failed to consume incoming body".to_string())?;
    let body_stream = incoming_body
        .stream()
        .map_err(|_| "failed to acquire incoming body stream".to_string())?;

    let mut file = std::fs::File::create(part_path).map_err(|e| e.to_string())?;
    let mut received = 0u64;
    loop {
        match body_stream.blocking_read(65536) {
            Ok(chunk) if chunk.is_empty() => break,
            Ok(chunk) => {
                file.write_all(&chunk).map_err(|e| e.to_string())?;
                received += chunk.len() as u64;
            }
            Err(wasi::io::streams::StreamError::Closed) => break,
            Err(e) => return Err(format!("stream read error: {e:?}")),
        }
    }
    file.flush().map_err(|e| e.to_string())?;
    drop(file);
    drop(body_stream);
    let _ = wasi::http::types::IncomingBody::finish(incoming_body);

    if let Some(exp) = expected_size {
        if received != exp {
            return Err(format!(
                "size mismatch: received {received}, expected {exp}"
            ));
        }
    }
    Ok(())
}

pub(crate) fn is_likely_utf8_text(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    let sample = &bytes[..bytes.len().min(8192)];
    if sample.contains(&0) {
        return false;
    }
    std::str::from_utf8(sample).is_ok()
}

pub(crate) fn detect_mime_type(path: &std::path::Path, bytes: &[u8]) -> String {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return "image/png".to_string();
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return "image/jpeg".to_string();
    }
    if bytes.starts_with(b"RIFF") && bytes.len() >= 12 && &bytes[8..12] == b"WEBP" {
        return "image/webp".to_string();
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return "image/gif".to_string();
    }
    if bytes.starts_with(b"%PDF-") {
        return "application/pdf".to_string();
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "md" | "markdown" => "text/markdown; charset=utf-8",
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" | "ts" | "tsx" | "jsx" => "text/javascript; charset=utf-8",
        "rs" | "py" | "go" | "toml" | "yaml" | "yml" | "sh" | "txt" | "log" | "csv" | "sql" => {
            "text/plain; charset=utf-8"
        }
        _ => {
            if is_likely_utf8_text(bytes) {
                "text/plain; charset=utf-8"
            } else {
                "application/octet-stream"
            }
        }
    }
    .to_string()
}

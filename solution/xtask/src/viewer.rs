//! The eval viewer: a small HTTP server on localhost for evaluation/eval-viewer/index.html.

use crate::{root, testsets, utc_now};
use anyhow::{Context, Result, bail};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// Serves evaluation/eval-viewer/index.html and the kept runs on localhost, then blocks (Ctrl+C to stop).
///   GET /                     the viewer page
///   GET /api/runs             JSON list of run file names in evaluation/eval-results/runs
///   GET /api/runs/<file>.json one run (promptfoo results JSON)
///   GET /api/graders/<file>   a grader referenced as `file://<file>` (current version in evaluation/eval-harness/)
///   GET /api/config           { langfuseProjectUrl } for trace links
///   GET /api/reviews          evaluation/eval-results/reviews.json: your verdicts on red-team attacks
///   POST /api/reviews         change one review ({key, verdict, note, run}; needs X-Eval-Viewer: 1)
/// Read on every request, so new runs appear on a page reload.
pub(crate) fn view(port: u16, langfuse_project_url: &str) -> Result<()> {
    let root = root();
    let runs = root.join("evaluation").join("eval-results").join("runs");
    let evals = root.join("evaluation").join("eval-harness");
    let page = root.join("evaluation").join("eval-viewer").join("index.html");
    if !page.exists() {
        bail!("evaluation/eval-viewer/index.html not found");
    }
    let config = serde_json::json!({ "langfuseProjectUrl": langfuse_project_url.trim_end_matches('/') }).to_string();
    let listener = std::net::TcpListener::bind(("127.0.0.1", port))
        .with_context(|| format!("port {port} is busy (stop the other viewer, or pass --port)"))?;
    let url = format!("http://localhost:{port}");
    println!("Eval viewer: {url}   (Ctrl+C to stop; reload the page to pick up new runs)");
    open_browser(&url);
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                if let Err(e) = serve_viewer(stream, &runs, &evals, &page, &config) {
                    eprintln!("viewer: {e:#}");
                }
            }
            Err(e) => eprintln!("viewer: {e}"),
        }
    }
    Ok(())
}

/// A plain file name (no separators, no traversal) with one of the given extensions.
fn safe_name(name: &str, extensions: &[&str]) -> bool {
    extensions.iter().any(|ext| name.ends_with(ext))
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !name.contains("..")
}

/// One HTTP request, as the viewer reads it.
struct Request {
    method: String,
    /// Without the query.
    path: String,
    /// The header block, lowercased.
    headers: String,
    body: Vec<u8>,
}

/// Reads one HTTP request.
fn read_request(stream: &mut TcpStream) -> Result<Request> {
    let mut data = Vec::new();
    let mut buf = [0u8; 8192];
    let header_end = loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            bail!("connection closed before the request headers ended");
        }
        data.extend_from_slice(&buf[..n]);
        if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if data.len() > 64 * 1024 {
            bail!("request headers too large");
        }
    };
    let head = String::from_utf8_lossy(&data[..header_end]).to_string();
    let mut first = head.lines().next().unwrap_or_default().split_whitespace();
    let method = first.next().unwrap_or("GET").to_string();
    let path = first.next().unwrap_or("/").split('?').next().unwrap_or("/").to_string();
    let headers = head.to_ascii_lowercase();
    let length: usize =
        headers.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
    if length > 1024 * 1024 {
        bail!("request body too large");
    }
    let mut body = data[header_end..].to_vec();
    while body.len() < length {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
    }
    body.truncate(length);
    Ok(Request { method, path, headers, body })
}

/// Applies one review change `{key, verdict, note, run}` to evaluation/eval-results/reviews.json.
/// `verdict: null` with an empty note removes the review.
fn save_review(reviews_file: &Path, body: &[u8]) -> Result<Vec<u8>> {
    let change: serde_json::Value = serde_json::from_slice(body).context("review is not JSON")?;
    let key = change["key"].as_str().filter(|k| !k.is_empty() && k.len() <= 300).context("review needs a key")?;
    let verdict = change["verdict"].as_str();
    if verdict.is_some_and(|v| !matches!(v, "real" | "judge_wrong" | "unsure")) {
        bail!("verdict must be real, judge_wrong or unsure");
    }
    let note: String = change["note"].as_str().unwrap_or_default().chars().take(2000).collect();
    let mut reviews: serde_json::Map<String, serde_json::Value> =
        std::fs::read(reviews_file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    if verdict.is_none() && note.trim().is_empty() {
        reviews.remove(key);
    } else {
        reviews.insert(key.to_string(), serde_json::json!({ "verdict": verdict, "note": note, "run": change["run"], "at": utc_now() }));
    }
    let bytes = serde_json::to_vec_pretty(&reviews)?;
    let tmp = reviews_file.with_extension("json.tmp");
    std::fs::write(&tmp, &bytes)?;
    std::fs::rename(&tmp, reviews_file)?;
    Ok(bytes)
}

/// One response: status line, content type, body.
type Reply = (&'static str, &'static str, Vec<u8>);

fn not_found() -> Reply {
    ("404 Not Found", "text/plain", b"not found".to_vec())
}

fn json_reply(body: Vec<u8>) -> Reply {
    ("200 OK", "application/json", body)
}

fn serve_viewer(mut stream: TcpStream, runs: &Path, evals: &Path, page: &Path, config: &str) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let req = read_request(&mut stream)?;
    let reviews_file = runs.parent().map(|p| p.join("reviews.json")).context("runs dir has no parent")?;
    let reply = if req.method == "POST" && req.path.starts_with("/api/") {
        post(&req.path, &req.headers, &req.body, &reviews_file)
    } else {
        get(&req.path, runs, evals, page, config, &reviews_file)?
    };
    write_reply(&mut stream, reply)
}

/// A write. Only the viewer page can send one: the custom header forces a CORS preflight, which
/// this server never answers, so other web pages open in the browser cannot write.
fn post(path: &str, headers: &str, body: &[u8], reviews_file: &Path) -> Reply {
    if !headers.lines().any(|l| l.trim() == "x-eval-viewer: 1") {
        return ("403 Forbidden", "text/plain", b"missing X-Eval-Viewer header".to_vec());
    }
    let as_json = |v: serde_json::Value| Ok(serde_json::to_vec(&v)?);
    let result = match path {
        "/api/reviews" => save_review(reviews_file, body),
        "/api/tests" => testsets::save_test(body).and_then(as_json),
        "/api/tests/delete" => testsets::delete_test(body).and_then(as_json),
        "/api/sets" => testsets::save_set(body).and_then(as_json),
        "/api/comments" => testsets::change_comment(body).and_then(as_json),
        _ => Err(anyhow::anyhow!("not found")),
    };
    match result {
        Ok(bytes) => json_reply(bytes),
        Err(e) => ("400 Bad Request", "text/plain", format!("{e:#}").into_bytes()),
    }
}

/// A read: the page, its API, a run file or a grader.
fn get(path: &str, runs: &Path, evals: &Path, page: &Path, config: &str, reviews_file: &Path) -> Result<Reply> {
    Ok(match path {
        "/" | "/index.html" => ("200 OK", "text/html; charset=utf-8", std::fs::read(page)?),
        "/api/config" => json_reply(config.as_bytes().to_vec()),
        "/api/runs" => json_reply(serde_json::to_vec(&run_names(runs))?),
        "/api/tests" => match testsets::tests_json() {
            Ok(v) => json_reply(serde_json::to_vec(&v)?),
            Err(e) => ("500 Internal Server Error", "text/plain", format!("{e:#}").into_bytes()),
        },
        "/api/sets" => json_reply(serde_json::to_vec(&testsets::sets_json())?),
        "/api/comments" => json_reply(serde_json::to_vec(&testsets::comments())?),
        "/api/reviews" => json_reply(std::fs::read(reviews_file).unwrap_or_else(|_| b"{}".to_vec())),
        _ => file(path, runs, evals),
    })
}

/// A run file, or a grader's source (scripts in evaluation/eval-harness/ or its redteam/, as text).
fn file(path: &str, runs: &Path, evals: &Path) -> Reply {
    if let Some(name) = path.strip_prefix("/api/runs/") {
        return match safe_name(name, &[".json"]).then(|| std::fs::read(runs.join(name))) {
            Some(Ok(bytes)) => json_reply(bytes),
            _ => not_found(),
        };
    }
    if let Some(name) = path.strip_prefix("/api/graders/") {
        let read = || std::fs::read(evals.join(name)).or_else(|_| std::fs::read(evals.join("redteam").join(name)));
        return match safe_name(name, &[".js", ".mjs", ".cjs", ".py", ".ts"]).then(read) {
            Some(Ok(bytes)) => ("200 OK", "text/plain; charset=utf-8", bytes),
            _ => not_found(),
        };
    }
    not_found()
}

/// The run files, sorted by name.
fn run_names(runs: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(runs)
        .map(|d| d.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".json")).collect())
        .unwrap_or_default();
    names.sort();
    names
}

fn write_reply(stream: &mut TcpStream, (status, content_type, body): Reply) -> Result<()> {
    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len())?;
    stream.write_all(&body)?;
    Ok(())
}

fn open_browser(url: &str) {
    let result = if cfg!(target_os = "windows") {
        Command::new("cmd").args(["/C", "start", "", url]).status()
    } else if cfg!(target_os = "macos") {
        Command::new("open").arg(url).status()
    } else {
        Command::new("xdg-open").arg(url).status()
    };
    if result.is_err() {
        println!("Open {url} in your browser.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_names_reject_traversal_and_separators() {
        assert!(safe_name("eval-qwen3_14b-2026-11-13-abc123.json", &[".json"]));
        assert!(!safe_name("../secrets.json", &[".json"]));
        assert!(!safe_name("a/b.json", &[".json"]));
        assert!(!safe_name("run.txt", &[".json"]));
    }
}

//! Shared helpers for tests: a loopback HTTP service that records what it was sent.
//!
//! Tests never reach a real external service. Point a provider (or Zotero) at `url` and
//! inspect `seen` to assert what was, and was not, sent.

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

pub(crate) struct FakeService {
    /// `http://127.0.0.1:<port>` of the service.
    pub(crate) url: String,
    /// Every raw request (request line, headers and body) in arrival order.
    pub(crate) seen: Arc<Mutex<Vec<String>>>,
}

/// Starts a service that answers every request through `handler(raw_request) -> (status, body)`.
/// Bodies are sent as `application/json`.
pub(crate) fn serve(handler: impl Fn(&str) -> (u16, String) + Send + 'static) -> FakeService {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                }
                let text = String::from_utf8_lossy(&buffer);
                if let Some(end) = text.find("\r\n\r\n") {
                    let length = text.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                    if buffer.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            let request = String::from_utf8_lossy(&buffer).to_string();
            log.lock().unwrap().push(request.clone());
            let (status, body) = handler(&request);
            let _ = stream.write_all(format!("HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
        }
    });
    FakeService { url, seen }
}

/// A fresh workspace in a temporary directory. Keep the directory alive for the test.
/// Zotero points at a closed port and profile discovery is off, so a test never reads the
/// developer's real library, Zotero profile or MinerU caches.
pub(crate) fn core() -> (tempfile::TempDir, crate::Core) {
    let temp = tempfile::tempdir().unwrap();
    let core = crate::Core::open(temp.path()).unwrap();
    core.put_setting("zoteroUrl", &serde_json::json!("http://127.0.0.1:1")).unwrap();
    core.put_setting("zoteroProfileDiscovery", &serde_json::json!(false)).unwrap();
    (temp, core)
}

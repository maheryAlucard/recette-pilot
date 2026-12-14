use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use recette_browser::{BrowserDriver, PlaywrightSidecarDriver, SidecarConfig};

const INDEX_HTML: &str = r#"<!doctype html>
<html>
<head><title>RecettePilot Fixture</title></head>
<body>
  <div role="alert">Ready</div>
  <label for="inv">Invoice Ref</label>
  <input id="inv" name="invoice_ref" type="text" />
  <button id="submit-btn" type="button">Submit</button>
  <p id="status"></p>
  <script>
    document.getElementById('submit-btn').addEventListener('click', async () => {
      console.error('simulated_console_boom');
      const res = await fetch('/api/fail');
      document.getElementById('status').textContent = 'Done:' + res.status;
    });
  </script>
</body>
</html>"#;

fn spawn_test_server() -> (u16, Arc<AtomicBool>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener
        .set_nonblocking(true)
        .expect("set nonblocking listener");
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);

    let handle = thread::spawn(move || {
        while !stop_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let mut buf = [0u8; 4096];
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");

                    let (status_line, content_type, body) = if first_line.contains("GET /api/fail")
                    {
                        (
                            "HTTP/1.1 500 Internal Server Error",
                            "application/json",
                            r#"{"error":"boom"}"#,
                        )
                    } else {
                        ("HTTP/1.1 200 OK", "text/html; charset=utf-8", INDEX_HTML)
                    };

                    let response = format!(
                        "{status_line}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    (port, stop, handle)
}

#[test]
fn sidecar_captures_snapshot_http_500_console_error_and_verified_screenshot() {
    let (port, stop, server_handle) = spawn_test_server();

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let script_path = manifest_dir
        .join("..")
        .join("..")
        .join("sidecar")
        .join("driver.mjs");

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let evidence_dir = std::env::temp_dir().join(format!("recettepilot_evidence_{nanos}"));

    let config = SidecarConfig::new(script_path, &evidence_dir);
    let mut driver = PlaywrightSidecarDriver::start(config).expect("start Playwright sidecar");

    let base_url = format!("http://127.0.0.1:{port}");
    let snap = driver.navigate(&base_url).expect("navigate to fixture");
    assert_eq!(snap.title, "RecettePilot Fixture");
    assert_eq!(snap.alerts, vec!["Ready"]);
    assert!(
        snap.elements.iter().any(|e| e.label.contains("Invoice Ref")),
        "expected Invoice Ref input in snapshot: {:?}",
        snap.elements
    );
    assert!(
        snap.elements.iter().any(|e| e.label == "Submit"),
        "expected Submit button in snapshot: {:?}",
        snap.elements
    );

    let after_fill = driver
        .fill("label:Invoice Ref", "RECETTE-001")
        .expect("fill Invoice Ref");
    let filled_input = after_fill
        .elements
        .iter()
        .find(|e| e.label.contains("Invoice Ref"))
        .expect("input present after fill");
    assert_eq!(filled_input.value.as_deref(), Some("RECETTE-001"));

    // Verify mid-batch skip_snapshot works without error
    driver
        .fill_no_snapshot(&filled_input.index.to_string(), "RECETTE-003")
        .expect("fill_no_snapshot by bare numeric index");

    // Verify bare numeric index targeting works (element 0 is Invoice Ref input)
    let after_idx_fill = driver
        .fill(&filled_input.index.to_string(), "RECETTE-002")
        .expect("fill by bare numeric index");
    let re_filled = after_idx_fill
        .elements
        .iter()
        .find(|e| e.index == filled_input.index)
        .expect("input present after bare index fill");
    assert_eq!(re_filled.value.as_deref(), Some("RECETTE-002"));

    // Verify on-demand viewport JPEG and click_at coordinate fallback
    let jpeg_b64 = driver
        .capture_viewport_jpeg(60)
        .expect("capture viewport jpeg");
    assert!(!jpeg_b64.is_empty());
    let _after_click_at = driver.click_at(10.0, 10.0).expect("click_at coordinate");

    driver.click("#submit-btn").expect("click Submit");
    driver.wait_for("text:Done:500").expect("wait for Done:500");

    let screenshot_path = driver.screenshot("after_submit").expect("capture screenshot");
    assert!(PathBuf::from(&screenshot_path).exists());

    let _ = driver.close().expect("close driver");

    let facts = driver.facts();
    assert!(
        facts.visited_origins.contains(&base_url),
        "expected {base_url} in visited_origins: {:?}",
        facts.visited_origins
    );
    assert!(
        facts
            .http_errors
            .iter()
            .any(|e| e.status == 500 && e.url.ends_with("/api/fail")),
        "expected 500 /api/fail in http_errors: {:?}",
        facts.http_errors
    );
    assert!(
        facts
            .console_errors
            .iter()
            .any(|msg| msg.contains("simulated_console_boom")),
        "expected simulated_console_boom in console_errors: {:?}",
        facts.console_errors
    );
    assert_eq!(driver.verified_screenshots().len(), 1);
    assert_eq!(driver.verified_screenshots()[0].sha256.len(), 64);

    stop.store(true, Ordering::Relaxed);
    let _ = server_handle.join();
    let _ = std::fs::remove_dir_all(&evidence_dir);
}

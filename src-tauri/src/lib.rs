//! ImageCrawler native backend.
//!
//! Native engine: direct HTTPS fetch from Rust (ureq + rustls) — bypasses
//! WebView CORS entirely, no third-party proxy. Playwright engine: optional
//! Python sidecar (venv in app-data) that renders JS pages headlessly and
//! returns the rendered HTML to the same frontend parser.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Serialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use tauri::{Emitter, Manager};
use ureq::ResponseExt as _;

const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 \
                  (KHTML, like Gecko) Version/17.4 Safari/605.1.15";
const MAX_PAGE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_IMAGE_BYTES: u64 = 40 * 1024 * 1024;

fn agent() -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent(UA)
            .build(),
    )
}

fn http_get(url: &str, max: u64) -> Result<(Vec<u8>, String, String), String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Only http(s) URLs are supported".into());
    }
    let mut resp = agent()
        .get(url)
        .header(
            "Accept",
            "text/html,application/xhtml+xml,image/*,*/*;q=0.8",
        )
        .header("Accept-Language", "en-MY,en;q=0.9")
        .call()
        .map_err(|e| format!("fetch failed: {e}"))?;
    let status = resp.status().as_u16();
    let ctype = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let final_url = resp.get_uri().to_string();
    let mut buf = Vec::new();
    resp.body_mut()
        .as_reader()
        .take(max + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("read failed: {e}"))?;
    if buf.len() as u64 > max {
        return Err(format!("response larger than {} MB", max / 1024 / 1024));
    }
    if status >= 400 {
        return Err(format!("HTTP {status} from {final_url}"));
    }
    Ok((buf, ctype, final_url))
}

#[derive(Serialize)]
struct PageResult {
    html: String,
    #[serde(rename = "finalUrl")]
    final_url: String,
    engine: String,
}

/// Native engine: fetch page HTML directly.
#[tauri::command]
async fn fetch_page(url: String) -> Result<PageResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let (bytes, _ctype, final_url) = http_get(&url, MAX_PAGE_BYTES)?;
        let html = String::from_utf8_lossy(&bytes).into_owned();
        if html.len() < 500 || !html.contains('<') {
            return Err("empty or non-HTML response".into());
        }
        Ok(PageResult {
            html,
            final_url,
            engine: "Native".into(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
struct ImageResult {
    #[serde(rename = "dataUrl")]
    data_url: String,
    bytes: usize,
}

/// Fetch an image natively and return a data URL (no CORS, no proxy).
#[tauri::command]
async fn fetch_image(url: String) -> Result<ImageResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let (bytes, ctype, _) = http_get(&url, MAX_IMAGE_BYTES)?;
        if bytes.len() < 100 {
            return Err("empty image response".into());
        }
        let mime = if ctype.starts_with("image/") {
            ctype.split(';').next().unwrap_or("image/jpeg").to_string()
        } else if url.to_lowercase().contains(".png") {
            "image/png".into()
        } else if url.to_lowercase().contains(".webp") {
            "image/webp".into()
        } else {
            "image/jpeg".into()
        };
        Ok(ImageResult {
            data_url: format!("data:{mime};base64,{}", STANDARD.encode(&bytes)),
            bytes: bytes.len(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Save base64 content through a native save dialog. Returns chosen path,
/// or empty string if the user cancelled.
#[tauri::command]
async fn save_file(
    app: tauri::AppHandle,
    filename: String,
    base64_data: String,
) -> Result<String, String> {
    use tauri_plugin_dialog::DialogExt;
    let bytes = STANDARD
        .decode(base64_data.as_bytes())
        .map_err(|e| format!("bad base64: {e}"))?;
    let picked = app
        .dialog()
        .file()
        .set_file_name(&filename)
        .blocking_save_file();
    match picked {
        Some(path) => {
            let p = path.into_path().map_err(|e| e.to_string())?;
            std::fs::write(&p, &bytes).map_err(|e| format!("write failed: {e}"))?;
            Ok(p.to_string_lossy().into_owned())
        }
        None => Ok(String::new()),
    }
}

/* ---------------- Playwright optional sidecar ---------------- */

fn sidecar_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("playwright-sidecar");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn venv_python(dir: &Path) -> PathBuf {
    dir.join("venv/bin/python3")
}

fn find_python3() -> Option<PathBuf> {
    for cand in [
        "/opt/homebrew/bin/python3",
        "/usr/local/bin/python3",
        "/usr/bin/python3",
    ] {
        if Path::new(cand).exists() {
            return Some(PathBuf::from(cand));
        }
    }
    None
}

#[derive(Serialize)]
struct PlaywrightStatus {
    installed: bool,
    python: Option<String>,
    detail: String,
}

#[tauri::command]
async fn playwright_status(app: tauri::AppHandle) -> Result<PlaywrightStatus, String> {
    let dir = sidecar_dir(&app)?;
    let py = venv_python(&dir);
    let installed = py.exists() && dir.join(".installed").exists();
    let python = find_python3().map(|p| p.to_string_lossy().into_owned());
    Ok(PlaywrightStatus {
        installed,
        detail: if installed {
            "Playwright sidecar installed".into()
        } else if python.is_some() {
            "Not installed yet (~150 MB Chromium download)".into()
        } else {
            "Python 3 not found — install from python.org first".into()
        },
        python,
    })
}

fn run_streaming(app: &tauri::AppHandle, mut cmd: Command, label: &str) -> Result<(), String> {
    let _ = app.emit("playwright-progress", format!("{label}…"));
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("{label}: {e}"))?;
    // Drain stdout/stderr on threads, forwarding lines as progress events.
    let mut handles = Vec::new();
    for stream in [
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let app2 = app.clone();
        handles.push(std::thread::spawn(move || {
            use std::io::BufRead;
            let reader = std::io::BufReader::new(stream);
            for line in reader.lines().map_while(Result::ok) {
                let line = line.trim().to_string();
                if !line.is_empty() {
                    let _ = app2.emit("playwright-progress", line);
                }
            }
        }));
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    for h in handles {
        let _ = h.join();
    }
    if status.success() {
        Ok(())
    } else {
        Err(format!("{label} failed (exit {status})"))
    }
}

/// One-time install: venv + pip install playwright + chromium download.
/// Honest size: ~150 MB. Progress streamed via "playwright-progress" events.
#[tauri::command]
async fn playwright_install(app: tauri::AppHandle) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = sidecar_dir(&app)?;
        let python = find_python3()
            .ok_or("Python 3 not found. Install Python 3.12+ from python.org, then retry.")?;
        if !venv_python(&dir).exists() {
            let mut c = Command::new(&python);
            c.arg("-m").arg("venv").arg(dir.join("venv"));
            run_streaming(&app, c, "Creating Python venv")?;
        }
        let py = venv_python(&dir);
        let mut c = Command::new(&py);
        c.args(["-m", "pip", "install", "--upgrade", "pip", "playwright"]);
        run_streaming(&app, c, "Installing Playwright (pip)")?;
        let mut c = Command::new(&py);
        c.args(["-m", "playwright", "install", "chromium"]);
        c.env("PLAYWRIGHT_BROWSERS_PATH", dir.join("browsers"));
        run_streaming(&app, c, "Downloading Chromium (~150 MB)")?;
        std::fs::write(dir.join(".installed"), "ok").map_err(|e| e.to_string())?;
        let _ = app.emit("playwright-progress", "Playwright ready ✓");
        Ok("Playwright sidecar installed".into())
    })
    .await
    .map_err(|e| e.to_string())?
}

const PW_SCRIPT: &str = r#"
import sys
from playwright.sync_api import sync_playwright
url, out = sys.argv[1], sys.argv[2]
with sync_playwright() as p:
    b = p.chromium.launch(headless=True)
    page = b.new_page(user_agent="Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Safari/605.1.15")
    page.goto(url, wait_until="networkidle", timeout=60000)
    page.wait_for_timeout(2500)
    # scroll to trigger lazy-loaded images
    page.evaluate("window.scrollTo(0, document.body.scrollHeight)")
    page.wait_for_timeout(2000)
    html = page.content()
    final = page.url
    b.close()
with open(out, "w", encoding="utf-8") as f:
    f.write(final + "\n" + html)
"#;

/// Playwright engine: render JS page headlessly, return rendered HTML.
#[tauri::command]
async fn playwright_fetch(app: tauri::AppHandle, url: String) -> Result<PageResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = sidecar_dir(&app)?;
        let py = venv_python(&dir);
        if !py.exists() || !dir.join(".installed").exists() {
            return Err("Playwright not installed yet — use the Install button first.".into());
        }
        let script = dir.join("fetch_page.py");
        std::fs::write(&script, PW_SCRIPT).map_err(|e| e.to_string())?;
        let out = dir.join("rendered.html");
        let mut c = Command::new(&py);
        c.arg(&script).arg(&url).arg(&out);
        c.env("PLAYWRIGHT_BROWSERS_PATH", dir.join("browsers"));
        run_streaming(&app, c, "Rendering page with Playwright")?;
        let raw = std::fs::read_to_string(&out).map_err(|e| e.to_string())?;
        let (final_url, html) = raw.split_once('\n').ok_or("Playwright returned no HTML")?;
        if html.len() < 500 {
            return Err("Playwright rendered an empty page".into());
        }
        Ok(PageResult {
            html: html.to_string(),
            final_url: final_url.to_string(),
            engine: "Playwright".into(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            fetch_page,
            fetch_image,
            save_file,
            playwright_status,
            playwright_install,
            playwright_fetch
        ])
        .run(tauri::generate_context!())
        .expect("error while running ImageCrawler");
}

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn collect_slicer_files(root: &PathBuf) -> Vec<(String, String)> {
    let mut files = Vec::new();
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                    if ext == "rs" {
                        if let Ok(content) = fs::read_to_string(&path) {
                            let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue; };
                            files.push((name, content));
                        }
                    }
                }
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

fn build_page(files: &[(String, String)]) -> String {
    let mut html = String::new();
    html.push_str(r#"<!DOCTYPE html>
<html><head><meta charset="utf-8"><title>Slicer Engine Files</title>
<style>
body{font-family:system-ui,sans-serif;margin:0;padding:1rem;background:#0b0e14;color:#e6e6e6}
h1{font-size:1.4rem;margin-bottom:1rem}
section{border:1px solid #2a3340;border-radius:8px;margin-bottom:1rem;background:#111622}
header{display:flex;justify-content:space-between;align-items:center;padding:0.6rem 1rem;background:#0f1420;border-bottom:1px solid #2a3340}
pre{background:#0b0e14;padding:1rem;overflow:auto;margin:0}
button{background:#1e2a44;border:1px solid #2a3340;color:#e6e6e6;padding:0.3rem 0.7rem;border-radius:6px;cursor:pointer}
button:hover{background:#243456}
</style>
</head><body>
<h1>Tessera Slicer Engine Files</h1>
"#);
    for (i, (name, content)) in files.iter().enumerate() {
        let escaped = html_escape(content);
        let _ = std::fmt::Write::write_fmt(
            &mut html,
            format_args!(
                r#"<section>
<header><strong>{}</strong><button onclick="copyText('c{}')">Copy</button></header>
<pre id="c{}"><code>{}</code></pre>
</section>
"#,
                name, i, i, escaped
            ),
        );
    }
    html.push_str(
        r#"<script>
function copyText(id){
  const el=document.getElementById(id);
  navigator.clipboard.writeText(el.innerText);
}
</script>
</body></html>"#,
    );
    html
}

fn handle_client(mut stream: TcpStream) {
    let mut buf = [0u8; 1024];
    let _ = stream.read(&mut buf);
    // simple GET response
    let root = PathBuf::from("/home/fff/vectrafw-tesseraslice/crates/tessera-slicer/src");
    let files = collect_slicer_files(&root);
    let page = build_page(&files);
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        page.len(),
        page
    );
    let _ = stream.write_all(response.as_bytes());
}

fn main() {
    let addr = "127.0.0.1:1337";
    let listener = match TcpListener::bind(addr) { Ok(l) => l, Err(e) => { eprintln!("bind failed: {e}"); return; } };
    println!("Slicer files server listening on http://{}/", addr);
    for stream in listener.incoming() {
        if let Ok(s) = stream {
            std::thread::spawn(|| handle_client(s));
        }
    }
}

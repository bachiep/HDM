//! HDM Site Grabber: crawls http(s) HTML pages and extracts downloadable resources.

use crate::engine::{
    extract_filename_from_url, is_link_local_or_unspecified_url, safe_redirect_policy,
    validate_subresource_url, validate_url,
};
use crate::media_parser::tokenize_tags;
use crate::models::{GrabbedResource, GrabberRequest};
use futures_util::StreamExt;
use reqwest::Client;
use std::collections::{HashSet, VecDeque};
use std::time::Duration;
use url::Url;

const MAX_HTML_BYTES: usize = 2 * 1024 * 1024;
const MAX_ITEMS_CAP: usize = 500;
const MAX_PAGES: usize = 20;

const PAGE_EXTENSIONS: &[&str] = &[
    "html", "htm", "php", "asp", "aspx", "jsp", "shtml", "xhtml", "cgi",
];

pub fn classify_extension(ext: &str) -> &'static str {
    match ext {
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "flv" | "wmv" | "m4v" | "ts" | "m3u8" | "mpd" => {
            "video"
        }
        "mp3" | "flac" | "wav" | "aac" | "ogg" | "m4a" | "opus" | "wma" => "audio",
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "svg" | "ico" | "avif" | "tif"
        | "tiff" => "image",
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "zst" | "iso" | "cab" => "archive",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "csv" | "epub"
        | "rtf" => "document",
        "exe" | "msi" | "dmg" | "pkg" | "deb" | "rpm" | "appimage" | "apk" | "msix" => "program",
        _ => "other",
    }
}

fn url_extension(u: &Url) -> String {
    let last = u
        .path_segments()
        .and_then(|mut s| s.next_back())
        .unwrap_or("");
    match last.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.len() <= 8 => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

fn normalize_extension_filter(exts: &[String]) -> HashSet<String> {
    exts.iter()
        .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|e| !e.is_empty())
        .collect()
}

/// Simple glob wildcard matching (`*` matches any sequence of characters, case-insensitive).
pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let t: Vec<char> = text.to_ascii_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(s) = star_idx {
            pi = s + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Pure extraction: returns `(resources, page_links)` found in `html` relative to `base`.
pub fn extract_from_html(base: &Url, html: &str) -> (Vec<GrabbedResource>, Vec<Url>) {
    let mut resources: Vec<GrabbedResource> = Vec::new();
    let mut pages: Vec<Url> = Vec::new();

    // Honour <base href> only when it satisfies cross-boundary SSRF rules
    let mut effective_base = base.clone();
    let tags = tokenize_tags(html);
    for t in &tags {
        if t.is("base") && !t.closing {
            if let Some(h) = t.attr_ci("href") {
                if let Ok(b) = base.join(h) {
                    if validate_subresource_url(base, &b).is_ok() {
                        effective_base = b;
                    }
                }
            }
            break;
        }
    }

    for t in &tags {
        if t.closing {
            continue;
        }
        let candidate = if t.is("a") {
            t.attr_ci("href")
        } else if t.is("img") || t.is("video") || t.is("audio") || t.is("source") {
            t.attr_ci("src")
        } else {
            None
        };
        let Some(raw) = candidate else { continue };
        let raw = raw.trim();
        if raw.is_empty()
            || raw.starts_with('#')
            || raw.to_ascii_lowercase().starts_with("javascript:")
            || raw.to_ascii_lowercase().starts_with("mailto:")
            || raw.to_ascii_lowercase().starts_with("data:")
        {
            continue;
        }
        let Ok(mut resolved) = effective_base.join(raw) else {
            continue;
        };
        if resolved.scheme() != "http" && resolved.scheme() != "https" {
            continue;
        }
        if validate_subresource_url(base, &resolved).is_err() {
            continue;
        }
        resolved.set_fragment(None);

        let ext = url_extension(&resolved);
        if t.is("a") {
            if ext.is_empty() || PAGE_EXTENSIONS.contains(&ext.as_str()) {
                pages.push(resolved);
                continue;
            }
        }
        let filename = extract_filename_from_url(&resolved).unwrap_or_else(|| {
            resolved
                .host_str()
                .map(|h| format!("{}.bin", h))
                .unwrap_or_else(|| "download.bin".to_string())
        });
        let resource_type = if t.is("img") {
            "image"
        } else if t.is("video") {
            "video"
        } else if t.is("audio") {
            "audio"
        } else if ext.is_empty() {
            "other"
        } else {
            classify_extension(&ext)
        };
        resources.push(GrabbedResource {
            url: resolved.to_string(),
            filename,
            resource_type: resource_type.to_string(),
            extension: ext,
        });
    }

    (resources, pages)
}

async fn fetch_html(client: &Client, url: &Url) -> Result<Option<String>, String> {
    let resp = client
        .get(url.as_str())
        .header("Accept", "text/html,application/xhtml+xml;q=0.9,*/*;q=0.5")
        .send()
        .await
        .map_err(|e| format!("Request failed for {}: {}", url, e))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {} for {}", resp.status(), url));
    }
    let is_html = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|ct| {
            let l = ct.to_ascii_lowercase();
            l.contains("text/html") || l.contains("xhtml")
        })
        .unwrap_or(true);
    if !is_html {
        return Ok(None);
    }

    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("Stream error for {}: {}", url, e))?;
        let room = MAX_HTML_BYTES.saturating_sub(buf.len());
        if chunk.len() >= room {
            buf.extend_from_slice(&chunk[..room]);
            break;
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(Some(String::from_utf8_lossy(&buf).to_string()))
}

pub async fn scan_site(req: GrabberRequest) -> Result<Vec<GrabbedResource>, String> {
    let root = validate_url(&req.url)?;
    if is_link_local_or_unspecified_url(&root) {
        return Err("Blocked link-local or cloud metadata URL".to_string());
    }
    let depth = req.depth.clamp(1, 2);
    let max_items = req.max_items.clamp(1, MAX_ITEMS_CAP);
    let ext_filter = normalize_extension_filter(&req.extensions);
    let include_pat = req
        .include_pattern
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let exclude_pat = req
        .exclude_pattern
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let same_host_only = req.same_host_only.unwrap_or(false);

    let client = Client::builder()
        .user_agent("HDM/1.1 (Site Grabber)")
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(30))
        .redirect(safe_redirect_policy())
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {}", e))?;

    let mut results: Vec<GrabbedResource> = Vec::new();
    let mut seen_resources: HashSet<String> = HashSet::new();
    let mut seen_pages: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<(Url, u8)> = VecDeque::new();

    seen_pages.insert(root.to_string());
    queue.push_back((root.clone(), 1));
    let mut pages_fetched = 0usize;
    let mut first_error: Option<String> = None;

    while let Some((page_url, level)) = queue.pop_front() {
        if pages_fetched >= MAX_PAGES || results.len() >= max_items {
            break;
        }
        pages_fetched += 1;

        let html = match fetch_html(&client, &page_url).await {
            Ok(Some(h)) => h,
            Ok(None) => continue,
            Err(e) => {
                if first_error.is_none() {
                    first_error = Some(e);
                }
                continue;
            }
        };

        let (resources, page_links) = extract_from_html(&page_url, &html);
        for r in resources {
            if results.len() >= max_items {
                break;
            }
            if !ext_filter.is_empty() && !ext_filter.contains(&r.extension) {
                continue;
            }
            if same_host_only {
                if let Ok(ru) = Url::parse(&r.url) {
                    if ru.host_str() != root.host_str() {
                        continue;
                    }
                }
            }
            if let Some(ref inc) = include_pat {
                if !wildcard_match(inc, &r.filename) && !wildcard_match(inc, &r.url) {
                    continue;
                }
            }
            if let Some(ref exc) = exclude_pat {
                if wildcard_match(exc, &r.filename) || wildcard_match(exc, &r.url) {
                    continue;
                }
            }
            if seen_resources.insert(r.url.clone()) {
                results.push(r);
            }
        }

        if level < depth {
            for link in page_links {
                // Stay on the same host for crawling to avoid wandering across the web.
                if link.host_str() == root.host_str() && seen_pages.insert(link.to_string()) {
                    queue.push_back((link, level + 1));
                }
            }
        }
    }

    if results.is_empty() {
        if let Some(e) = first_error {
            return Err(e);
        }
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HTML: &str = r##"<html><head><base href="https://site.example/files/"></head><body>
      <a href="report.pdf">Report</a>
      <a href="/archives/pack.ZIP?dl=1">Pack</a>
      <a href="about.html">About</a>
      <a href="sub/">Dir</a>
      <a href="#top">Top</a>
      <a href="javascript:void(0)">JS</a>
      <a href="mailto:a@b.c">Mail</a>
      <a href="ftp://x.example/f.zip">FTP</a>
      <img src="img/pic.PNG">
      <video src="clip.mp4"><source src="clip.webm" type="video/webm"></video>
      <audio src="//cdn.example.org/song.mp3"></audio>
      <a href="report.pdf#page=2">Dup</a>
    </body></html>"##;

    #[test]
    fn test_extract_from_html_links_media_and_pages() {
        let base = Url::parse("https://site.example/index.html").unwrap();
        let (res, pages) = extract_from_html(&base, HTML);
        let urls: Vec<&str> = res.iter().map(|r| r.url.as_str()).collect();

        assert!(urls.contains(&"https://site.example/files/report.pdf"));
        assert!(urls.contains(&"https://site.example/archives/pack.ZIP?dl=1"));
        assert!(urls.contains(&"https://site.example/files/img/pic.PNG"));
        assert!(urls.contains(&"https://site.example/files/clip.mp4"));
        assert!(urls.contains(&"https://site.example/files/clip.webm"));
        assert!(urls.contains(&"https://cdn.example.org/song.mp3"));
        assert!(!urls.iter().any(|u| u.starts_with("ftp:") || u.contains("mailto")));

        let pdf = res.iter().find(|r| r.filename == "report.pdf").unwrap();
        assert_eq!(pdf.resource_type, "document");
        assert_eq!(pdf.extension, "pdf");
        let zip = res.iter().find(|r| r.filename == "pack.ZIP").unwrap();
        assert_eq!(zip.resource_type, "archive");
        assert_eq!(zip.extension, "zip");
        let png = res.iter().find(|r| r.extension == "png").unwrap();
        assert_eq!(png.resource_type, "image");

        let page_urls: Vec<&str> = pages.iter().map(|u| u.as_str()).collect();
        assert!(page_urls.contains(&"https://site.example/files/about.html"));
        assert!(page_urls.contains(&"https://site.example/files/sub/"));
    }

    #[tokio::test]
    async fn test_scan_site_local_server_depth_filter_and_dedup() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/")
                        .to_string();
                    let body = match path.as_str() {
                        "/" => r#"<a href="a.zip">a</a><a href="b.pdf">b</a><a href="page2.html">p2</a>"#,
                        "/page2.html" => r#"<a href="c.zip">c</a><a href="a.zip">dup</a>"#,
                        _ => "",
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });

        let root = format!("http://{}/", addr);

        // Depth 1 + extension filter => only a.zip
        let d1 = scan_site(GrabberRequest {
            url: root.clone(),
            depth: 1,
            extensions: vec![".ZIP".to_string()],
            max_items: 100,
            ..Default::default()
        })
        .await
        .unwrap();
        assert_eq!(d1.len(), 1);
        assert_eq!(d1[0].filename, "a.zip");

        // Depth 2, no filter => a.zip, b.pdf, c.zip (deduplicated)
        let d2 = scan_site(GrabberRequest {
            url: root.clone(),
            depth: 2,
            extensions: vec![],
            max_items: 100,
            ..Default::default()
        })
        .await
        .unwrap();
        let mut names: Vec<String> = d2.iter().map(|r| r.filename.clone()).collect();
        names.sort();
        assert_eq!(names, vec!["a.zip", "b.pdf", "c.zip"]);

        // max_items cap
        let capped = scan_site(GrabberRequest {
            url: root,
            depth: 2,
            extensions: vec![],
            max_items: 2,
            ..Default::default()
        })
        .await
        .unwrap();
        assert_eq!(capped.len(), 2);

        // Non-http scheme rejected
        assert!(scan_site(GrabberRequest {
            url: "file:///etc/passwd".to_string(),
            depth: 1,
            extensions: vec![],
            max_items: 10,
            ..Default::default()
        })
        .await
        .is_err());

        // BH-18: public page <base href> & links targeting private/metadata IPs must be blocked
        let pub_base = Url::parse("https://public.example/index.html").unwrap();
        let hostile_html = r#"<html><head><base href="http://192.168.1.1/admin/"></head><body>
            <a href="backup.zip">Admin</a>
            <a href="http://169.254.169.254/latest/meta-data/">IMDS</a>
            <a href="http://127.0.0.1:8080/dump.tar">Local</a>
            <a href="https://cdn.public.example/good.pdf">Good</a>
        </body></html>"#;
        let (res, pages) = extract_from_html(&pub_base, hostile_html);
        assert_eq!(res.len(), 2); // backup.zip resolves against original pub_base (hostile <base> ignored) + good.pdf
        assert!(res.iter().all(|r| !r.url.contains("192.168.1.1") && !r.url.contains("169.254.169.254") && !r.url.contains("127.0.0.1")));
        assert!(pages.is_empty());

        server.abort();
    }

    #[test]
    fn test_v43_grabber_wildcard_filters() {
        assert!(wildcard_match("image*.jpg", "image01.jpg"));
        assert!(wildcard_match("*archive*", "https://cdn.example.com/my_archive_v2.zip"));
        assert!(!wildcard_match("*thumb*", "full_photo.png"));
    }
}

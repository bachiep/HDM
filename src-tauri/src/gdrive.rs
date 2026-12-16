//! Google Drive direct download resolver.
//!
//! Extracts file IDs from `drive.google.com` share/open/uc URLs and resolves them to
//! `drive.usercontent.google.com/download?id=<ID>&export=download&confirm=t` (parsing
//! virus-scan interstitial confirm/uuid tokens if Google returns HTML) so HDM can
//! download large Drive files through its 8-connection HTTP Range engine.

use crate::engine::{parse_content_disposition_filename, sanitize_filename};
use crate::media_parser::tokenize_tags;
use futures_util::StreamExt;
use reqwest::header::{HeaderMap, HeaderValue, CONTENT_DISPOSITION, CONTENT_TYPE, RANGE};
use reqwest::Client;
use url::Url;

const MAX_INTERSTITIAL_BYTES: usize = 256 * 1024;

fn is_valid_drive_id(s: &str) -> bool {
    (10..=80).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Extracts the Google Drive file ID from `/file/d/<ID>`, `/open?id=<ID>`, `/uc?id=<ID>`,
/// or `drive.usercontent.google.com/download?id=<ID>`.
pub fn extract_gdrive_file_id(raw_url: &str) -> Option<String> {
    let parsed = Url::parse(raw_url.trim()).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host != "drive.google.com" && host != "drive.usercontent.google.com" {
        return None;
    }

    // Check `/file/d/<ID>/...`
    let segs: Vec<&str> = parsed.path_segments()?.collect();
    if segs.len() >= 3 && segs[0] == "file" && segs[1] == "d" {
        let id = segs[2].trim();
        if is_valid_drive_id(id) {
            return Some(id.to_string());
        }
    }

    // Check `?id=<ID>` on `/open`, `/uc`, `/download`, etc.
    for (k, v) in parsed.query_pairs() {
        if k == "id" && is_valid_drive_id(v.trim()) {
            return Some(v.trim().to_string());
        }
    }

    None
}

/// Builds the standard Google Drive direct-download URL with `confirm=t`.
pub fn build_gdrive_direct_url(file_id: &str) -> String {
    format!(
        "https://drive.usercontent.google.com/download?id={}&export=download&confirm=t",
        file_id
    )
}

/// Preserves signed query parameters (`at`, `uuid`, `authuser`, `resourcekey`) when `raw_url`
/// is already on `drive.usercontent.google.com/download`, only adding `export=download` or
/// `confirm=t` if absent. Otherwise builds the canonical direct URL.
pub fn build_or_preserve_gdrive_url(raw_url: &str, file_id: &str) -> String {
    if let Ok(mut parsed) = Url::parse(raw_url.trim()) {
        if parsed
            .host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case("drive.usercontent.google.com"))
            && parsed.path().starts_with("/download")
        {
            let has_export = parsed.query_pairs().any(|(k, _)| k == "export");
            let has_confirm = parsed.query_pairs().any(|(k, _)| k == "confirm");
            if !has_export || !has_confirm {
                let mut qp = parsed.query_pairs_mut();
                if !has_export {
                    qp.append_pair("export", "download");
                }
                if !has_confirm {
                    qp.append_pair("confirm", "t");
                }
            }
            return parsed.to_string();
        }
    }
    build_gdrive_direct_url(file_id)
}

/// Parses Google Drive's HTML virus-scan warning page (`<form id="download-form" ...>`)
/// to extract the confirm URL, `uuid`, and optional filename.
pub fn parse_gdrive_interstitial(html: &str, file_id: &str) -> Option<(String, Option<String>)> {
    let tags = tokenize_tags(html);
    let mut action: Option<String> = None;
    let mut params: Vec<(String, String)> = Vec::new();
    let mut in_form = false;
    let mut filename: Option<String> = None;

    for t in &tags {
        if t.is("form") && !t.closing {
            if t.attr_ci("id") == Some("download-form")
                || t.attr_ci("action")
                    .is_some_and(|a| a.contains("usercontent.google.com") || a.contains("/download"))
            {
                in_form = true;
                action = t.attr_ci("action").map(String::from);
            }
        } else if t.is("form") && t.closing {
            in_form = false;
        } else if in_form && t.is("input") && !t.closing {
            if let (Some(name), Some(val)) = (t.attr_ci("name"), t.attr_ci("value")) {
                if !name.trim().is_empty() {
                    params.push((name.trim().to_string(), val.to_string()));
                }
            }
        } else if t.is("a") && !t.closing {
            if let Some(href) = t.attr_ci("href") {
                if (href.contains("/file/d/")
                    || href.contains("/open?id=")
                    || href.contains("id="))
                    && !t.text.trim().is_empty()
                {
                    filename = Some(sanitize_filename(t.text.trim()));
                }
            }
        }
    }

    let base_action = action
        .as_deref()
        .filter(|a| {
            Url::parse(a).is_ok_and(|u| {
                u.scheme() == "https"
                    && u.host_str().is_some_and(|h| {
                        let hl = h.to_ascii_lowercase();
                        hl == "google.com"
                            || hl.ends_with(".google.com")
                            || hl == "googleusercontent.com"
                            || hl.ends_with(".googleusercontent.com")
                    })
            })
        })
        .unwrap_or("https://drive.usercontent.google.com/download");

    if let Ok(mut url) = Url::parse(base_action) {
        if !params.is_empty() {
            {
                let mut qp = url.query_pairs_mut();
                qp.clear();
                for (k, v) in &params {
                    qp.append_pair(k, v);
                }
            }
            return Some((url.to_string(), filename));
        }
    }

    // Fallback: regex-free scan for `confirm=` and `uuid=` in HTML
    let confirm = extract_query_token(html, "confirm=").unwrap_or_else(|| "t".to_string());
    let uuid = extract_query_token(html, "uuid=");
    let mut url = Url::parse("https://drive.usercontent.google.com/download").ok()?;
    {
        let mut qp = url.query_pairs_mut();
        qp.append_pair("id", file_id);
        qp.append_pair("export", "download");
        qp.append_pair("confirm", &confirm);
        if let Some(u) = uuid {
            qp.append_pair("uuid", &u);
        }
    }
    Some((url.to_string(), filename))
}

fn extract_query_token(html: &str, key: &str) -> Option<String> {
    let idx = html.find(key)?;
    let rest = &html[idx + key.len()..];
    let val: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if val.is_empty() {
        None
    } else {
        Some(val)
    }
}

/// Resolves a Google Drive link to `(direct_url, optional_filename)`.
/// Forwards optional browser headers (`Cookie`, `User-Agent`, `Referer`) so private/Workspace
/// files authenticate properly, and preserves signed `drive.usercontent.google.com` query params.
/// Returns `Ok(None)` if `raw_url` is not a Google Drive link.
pub async fn resolve_gdrive_download(
    client: &Client,
    raw_url: &str,
    headers: Option<&HeaderMap>,
) -> Result<Option<(String, Option<String>)>, String> {
    let Some(file_id) = extract_gdrive_file_id(raw_url) else {
        return Ok(None);
    };
    let direct_url = build_or_preserve_gdrive_url(raw_url, &file_id);

    // Probe with Range: bytes=0-0 + caller headers (or normal GET if Drive returns HTML warning)
    let mut req_headers = headers.cloned().unwrap_or_default();
    req_headers.insert(RANGE, HeaderValue::from_static("bytes=0-0"));

    let resp = match client.get(&direct_url).headers(req_headers).send().await {
        Ok(r) => r,
        Err(_) => return Ok(Some((direct_url, None))),
    };

    let is_html = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/html"));

    if !is_html {
        let cd_name = resp
            .headers()
            .get(CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_content_disposition_filename);
        return Ok(Some((direct_url, cd_name)));
    }

    let mut stream = resp.bytes_stream();
    let mut buf = Vec::new();
    while let Some(Ok(chunk)) = stream.next().await {
        let room = MAX_INTERSTITIAL_BYTES.saturating_sub(buf.len());
        if room == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..chunk.len().min(room)]);
    }
    let html = String::from_utf8_lossy(&buf);
    if let Some((resolved, fname)) = parse_gdrive_interstitial(&html, &file_id) {
        return Ok(Some((resolved, fname)));
    }

    Ok(Some((direct_url, None)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_gdrive_file_id_variants() {
        let id = "1BxiMVs0XRA5nFMdKvBdBZjgmUUqptlbs74OgvE2upms";
        assert_eq!(
            extract_gdrive_file_id(&format!(
                "https://drive.google.com/file/d/{}/view?usp=sharing",
                id
            ))
            .as_deref(),
            Some(id)
        );
        assert_eq!(
            extract_gdrive_file_id(&format!("https://drive.google.com/open?id={}", id)).as_deref(),
            Some(id)
        );
        assert_eq!(
            extract_gdrive_file_id(&format!(
                "https://drive.google.com/uc?id={}&export=download",
                id
            ))
            .as_deref(),
            Some(id)
        );
        assert_eq!(
            extract_gdrive_file_id(&format!(
                "https://drive.usercontent.google.com/download?id={}&export=download",
                id
            ))
            .as_deref(),
            Some(id)
        );
        assert_eq!(extract_gdrive_file_id("https://example.com/file/d/123456789012"), None);
        assert_eq!(extract_gdrive_file_id("https://drive.google.com/drive/my-drive"), None);
    }

    #[test]
    fn test_build_direct_url_and_interstitial_parser() {
        let id = "1AbCdEfGhIjKlMnOpQrStUvWxYz012345";
        assert_eq!(
            build_gdrive_direct_url(id),
            format!(
                "https://drive.usercontent.google.com/download?id={}&export=download&confirm=t",
                id
            )
        );

        let html = r#"<html><body>
            <span class="uc-name-size"><a href="/file/d/1AbCdEfGhIjKlMnOpQrStUvWxYz012345/view">ubuntu-24.04-desktop.iso</a> (4.7G)</span>
            <form id="download-form" action="https://drive.usercontent.google.com/download" method="get">
                <input type="hidden" name="id" value="1AbCdEfGhIjKlMnOpQrStUvWxYz012345">
                <input type="hidden" name="export" value="download">
                <input type="hidden" name="confirm" value="t">
                <input type="hidden" name="uuid" value="deadbeef-1234-5678">
            </form>
        </body></html>"#;

        let (resolved, fname) = parse_gdrive_interstitial(html, id).unwrap();
        assert_eq!(fname.as_deref(), Some("ubuntu-24.04-desktop.iso"));
        assert!(resolved.contains("uuid=deadbeef-1234-5678"));
        assert!(resolved.contains("confirm=t"));

        // Non-Google form action host must be ignored and fall back to drive.usercontent.google.com
        let evil_html = r#"<form id="download-form" action="https://evil.example.com/steal" method="get"><input type="hidden" name="id" value="1AbCdEfGhIjKlMnOpQrStUvWxYz012345"></form>"#;
        let (safe_url, _) = parse_gdrive_interstitial(evil_html, id).unwrap();
        assert!(safe_url.starts_with("https://drive.usercontent.google.com/download"));
    }

    #[test]
    fn test_build_or_preserve_gdrive_url_keeps_signed_tokens() {
        let id = "19M1gTIbcwPpuNMfxwdanAriFsYtFfshP";
        let signed = format!(
            "https://drive.usercontent.google.com/download?id={}&export=download&authuser=0&confirm=t&uuid=abc-123&at=SIGNED_TOKEN_XYZ",
            id
        );
        let preserved = build_or_preserve_gdrive_url(&signed, id);
        assert!(preserved.contains("authuser=0"));
        assert!(preserved.contains("uuid=abc-123"));
        assert!(preserved.contains("at=SIGNED_TOKEN_XYZ"));
        assert!(preserved.contains("confirm=t"));

        let missing_confirm = format!(
            "https://drive.usercontent.google.com/download?id={}&authuser=0&at=TOKEN2",
            id
        );
        let fixed = build_or_preserve_gdrive_url(&missing_confirm, id);
        assert!(fixed.contains("at=TOKEN2"));
        assert!(fixed.contains("export=download"));
        assert!(fixed.contains("confirm=t"));

        let share_link = format!("https://drive.google.com/file/d/{}/view?usp=sharing", id);
        assert_eq!(
            build_or_preserve_gdrive_url(&share_link, id),
            build_gdrive_direct_url(id)
        );
    }
}

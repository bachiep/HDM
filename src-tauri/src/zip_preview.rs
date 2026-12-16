//! IDM-style Local & Remote (HTTP Range) `.zip` Archive Preview.

use crate::engine::{build_header_map, strip_bidi_and_controls, validate_url, DownloadEngine};
use crate::models::{ZipPreviewEntry, ZipPreviewResult};
use futures_util::StreamExt;
use reqwest::header::{HeaderValue, RANGE};
use std::collections::HashMap;
use std::path::Path;

const MAX_PREVIEW_ENTRIES: usize = 500;
const TAIL_FETCH_BYTES: u64 = 131_072; // 128 KiB
const MAX_CENTRAL_DIR_BYTES: u64 = 2 * 1024 * 1024; // 2 MiB

fn format_dos_datetime(dos_date: u16, dos_time: u16) -> Option<String> {
    if dos_date == 0 {
        return None;
    }
    let year = 1980 + ((dos_date >> 9) & 0x7f) as u32;
    let month = ((dos_date >> 5) & 0x0f) as u32;
    let day = (dos_date & 0x1f) as u32;
    let hour = ((dos_time >> 11) & 0x1f) as u32;
    let min = ((dos_time >> 5) & 0x3f) as u32;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        year, month, day, hour, min
    ))
}

/// Previews a local `.zip` file using `zip::ZipArchive` (capped at 500 entries).
pub fn preview_local_zip(path: &Path) -> Result<ZipPreviewResult, String> {
    let file = std::fs::File::open(path)
        .map_err(|e| format!("Failed opening ZIP file {:?}: {}", path, e))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("Invalid ZIP archive: {}", e))?;

    let total_entries = archive.len();
    let mut total_unpacked_size: u64 = 0;
    let mut entries = Vec::with_capacity(total_entries.min(MAX_PREVIEW_ENTRIES));

    for i in 0..total_entries {
        let entry = archive
            .by_index_raw(i)
            .map_err(|e| format!("Failed reading ZIP entry {}: {}", i, e))?;
        let unpacked = entry.size();
        total_unpacked_size = total_unpacked_size.saturating_add(unpacked);

        if entries.len() < MAX_PREVIEW_ENTRIES {
            let modified = entry.last_modified().map(|dt| {
                format!(
                    "{:04}-{:02}-{:02} {:02}:{:02}",
                    dt.year(),
                    dt.month(),
                    dt.day(),
                    dt.hour(),
                    dt.minute()
                )
            });
            entries.push(ZipPreviewEntry {
                name: strip_bidi_and_controls(entry.name()),
                packed_size: entry.compressed_size(),
                uncompressed_size: unpacked,
                modified,
                is_dir: entry.is_dir(),
            });
        }
    }

    Ok(ZipPreviewResult {
        total_entries,
        total_unpacked_size,
        entries,
        truncated: total_entries > MAX_PREVIEW_ENTRIES,
    })
}

fn read_u16_le(buf: &[u8], off: usize) -> Option<u16> {
    let slice = buf.get(off..off + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let slice = buf.get(off..off + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64_le(buf: &[u8], off: usize) -> Option<u64> {
    let slice = buf.get(off..off + 8)?;
    Some(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

pub fn parse_central_directory(cd: &[u8]) -> Result<ZipPreviewResult, String> {
    let mut pos = 0usize;
    let mut total_entries = 0usize;
    let mut total_unpacked_size = 0u64;
    let mut entries = Vec::new();

    while pos + 46 <= cd.len() {
        let sig = read_u32_le(cd, pos).ok_or("Truncated ZIP central directory")?;
        if sig != 0x0201_4b50 {
            break;
        }

        let dos_time = read_u16_le(cd, pos + 12).unwrap_or(0);
        let dos_date = read_u16_le(cd, pos + 14).unwrap_or(0);
        let mut packed = read_u32_le(cd, pos + 20).unwrap_or(0) as u64;
        let mut unpacked = read_u32_le(cd, pos + 24).unwrap_or(0) as u64;
        let fname_len = read_u16_le(cd, pos + 28).unwrap_or(0) as usize;
        let extra_len = read_u16_le(cd, pos + 30).unwrap_or(0) as usize;
        let comment_len = read_u16_le(cd, pos + 32).unwrap_or(0) as usize;

        let name_start = pos + 46;
        let name_end = name_start + fname_len;
        let extra_end = name_end + extra_len;
        let next_pos = extra_end + comment_len;
        if next_pos > cd.len() {
            break;
        }

        // Parse ZIP64 extra field (0x0001) if sizes are 0xFFFFFFFF
        if (packed == 0xFFFF_FFFF || unpacked == 0xFFFF_FFFF) && extra_len >= 4 {
            let mut ep = name_end;
            while ep + 4 <= extra_end {
                let tag = read_u16_le(cd, ep).unwrap_or(0);
                let sz = read_u16_le(cd, ep + 2).unwrap_or(0) as usize;
                let data_start = ep + 4;
                let data_end = (data_start + sz).min(extra_end);
                if tag == 0x0001 {
                    let mut fp = data_start;
                    if unpacked == 0xFFFF_FFFF && fp + 8 <= data_end {
                        unpacked = read_u64_le(cd, fp).unwrap_or(unpacked);
                        fp += 8;
                    }
                    if packed == 0xFFFF_FFFF && fp + 8 <= data_end {
                        packed = read_u64_le(cd, fp).unwrap_or(packed);
                    }
                    break;
                }
                ep = data_end;
            }
        }

        let name = strip_bidi_and_controls(&String::from_utf8_lossy(&cd[name_start..name_end]));
        let is_dir = name.ends_with('/') || name.ends_with('\\');

        total_entries += 1;
        total_unpacked_size = total_unpacked_size.saturating_add(unpacked);

        if entries.len() < MAX_PREVIEW_ENTRIES {
            entries.push(ZipPreviewEntry {
                name,
                packed_size: packed,
                uncompressed_size: unpacked,
                modified: format_dos_datetime(dos_date, dos_time),
                is_dir,
            });
        }

        pos = next_pos;
    }

    if total_entries == 0 && !cd.is_empty() {
        return Err("No valid ZIP central directory entries found".to_string());
    }

    Ok(ZipPreviewResult {
        total_entries,
        total_unpacked_size,
        entries,
        truncated: total_entries > MAX_PREVIEW_ENTRIES,
    })
}

fn find_eocd(tail: &[u8]) -> Option<usize> {
    if tail.len() < 22 {
        return None;
    }
    let min_off = tail.len().saturating_sub(65_557);
    for pos in (min_off..=tail.len() - 22).rev() {
        if read_u32_le(tail, pos) == Some(0x0605_4b50) {
            let comment_len = read_u16_le(tail, pos + 20)? as usize;
            if pos + 22 + comment_len == tail.len() {
                return Some(pos);
            }
        }
    }
    None
}

async fn fetch_range(
    client: &reqwest::Client,
    url: &str,
    headers: &reqwest::header::HeaderMap,
    start: u64,
    end: u64,
) -> Result<Vec<u8>, String> {
    let mut hdrs = headers.clone();
    let range_val = format!("bytes={}-{}", start, end);
    hdrs.insert(
        RANGE,
        HeaderValue::from_str(&range_val).map_err(|e| format!("Invalid range: {}", e))?,
    );
    let resp = client
        .get(url)
        .headers(hdrs)
        .send()
        .await
        .map_err(|e| format!("ZIP range request failed: {}", e))?;
    if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        return Err(format!(
            "Server does not support HTTP 206 Range for ZIP preview (got {})",
            resp.status()
        ));
    }
    let expected_cap = (end.saturating_sub(start) + 1) as usize;
    let hard_cap = expected_cap.saturating_add(64);
    let mut stream = resp.bytes_stream();
    let mut out = Vec::with_capacity(expected_cap.min(65_536));
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|e| format!("Failed reading ZIP range body: {}", e))?;
        if out.len().saturating_add(chunk.len()) > hard_cap {
            return Err("Server returned oversized range payload".to_string());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Previews a remote `.zip` archive via HTTP Range requests (fetching only EoCD + Central Directory).
pub async fn preview_remote_zip(
    engine: &DownloadEngine,
    raw_url: &str,
    headers: Option<&HashMap<String, String>>,
) -> Result<ZipPreviewResult, String> {
    let parsed = validate_url(raw_url)?;
    let info = engine.probe_url_info(parsed.as_str(), headers).await?;
    let total_size = info
        .total_size
        .ok_or_else(|| "Remote server did not report Content-Length for ZIP preview".to_string())?;
    if total_size < 22 {
        return Err("Remote file is too small to be a valid ZIP archive".to_string());
    }
    if !info.resumable {
        return Err("Remote server does not support Range requests for ZIP preview".to_string());
    }

    let tail_len = total_size.min(TAIL_FETCH_BYTES);
    let tail_start = total_size - tail_len;
    let tail_end = total_size - 1;

    let client = engine.http_client();
    let hdr_map = build_header_map(headers);
    let tail = fetch_range(&client, parsed.as_str(), &hdr_map, tail_start, tail_end).await?;

    let eocd_off = find_eocd(&tail)
        .ok_or_else(|| "Could not locate ZIP End-of-Central-Directory record".to_string())?;

    let mut cd_size = read_u32_le(&tail, eocd_off + 12).unwrap_or(0) as u64;
    let mut cd_offset = read_u32_le(&tail, eocd_off + 16).unwrap_or(0) as u64;

    // Handle ZIP64 locator (`0x07064b50`) immediately before EoCD if needed
    if (cd_size == 0xFFFF_FFFF || cd_offset == 0xFFFF_FFFF) && eocd_off >= 20 {
        let loc_off = eocd_off - 20;
        if read_u32_le(&tail, loc_off) == Some(0x0706_4b50) {
            if let Some(z64_off) = read_u64_le(&tail, loc_off + 8) {
                if z64_off >= tail_start {
                    let rel = (z64_off - tail_start) as usize;
                    if rel + 56 <= tail.len() && read_u32_le(&tail, rel) == Some(0x0606_4b50) {
                        cd_size = read_u64_le(&tail, rel + 40).unwrap_or(cd_size);
                        cd_offset = read_u64_le(&tail, rel + 48).unwrap_or(cd_offset);
                    }
                }
            }
        }
    }

    if cd_size == 0 || cd_size > MAX_CENTRAL_DIR_BYTES {
        return Err(format!(
            "ZIP Central Directory size ({} bytes) exceeds 2 MiB preview limit",
            cd_size
        ));
    }
    if cd_offset.saturating_add(cd_size) > total_size {
        return Err("ZIP Central Directory offset exceeds archive size".to_string());
    }

    let cd_bytes = if cd_offset >= tail_start && cd_offset + cd_size <= total_size {
        let rel_start = (cd_offset - tail_start) as usize;
        let rel_end = rel_start + cd_size as usize;
        tail.get(rel_start..rel_end)
            .ok_or("ZIP Central Directory slice out of bounds")?
            .to_vec()
    } else {
        fetch_range(
            &client,
            parsed.as_str(),
            &hdr_map,
            cd_offset,
            cd_offset + cd_size - 1,
        )
        .await?
    };

    parse_central_directory(&cd_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use uuid::Uuid;

    fn build_sample_zip_bytes() -> Vec<u8> {
        let buf = std::io::Cursor::new(Vec::new());
        let mut zw = zip::ZipWriter::new(buf);
        let opts = zip::write::SimpleFileOptions::default();
        zw.add_directory("docs/", opts).unwrap();
        zw.start_file("docs/readme.txt", opts).unwrap();
        zw.write_all(b"Hello ZIP Preview!").unwrap();
        zw.start_file("data/test.bin", opts).unwrap();
        zw.write_all(&[0x42u8; 256]).unwrap();
        zw.finish().unwrap().into_inner()
    }

    #[test]
    fn test_preview_local_zip() {
        let dir = std::env::temp_dir().join(format!("hdm_zip_local_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("sample.zip");
        std::fs::write(&zip_path, build_sample_zip_bytes()).unwrap();

        let res = preview_local_zip(&zip_path).unwrap();
        assert_eq!(res.total_entries, 3);
        assert_eq!(res.total_unpacked_size, 18 + 256);
        assert!(!res.truncated);
        assert!(res.entries.iter().any(|e| e.name == "docs/" && e.is_dir));
        assert!(res
            .entries
            .iter()
            .any(|e| e.name == "docs/readme.txt" && !e.is_dir && e.uncompressed_size == 18));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_preview_remote_zip_http_range() {
        let zip_bytes = std::sync::Arc::new(build_sample_zip_bytes());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let data = std::sync::Arc::clone(&zip_bytes);
        let srv = tokio::spawn(async move {
            for _ in 0..4 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let d = std::sync::Arc::clone(&data);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let total = d.len();
                    if req.starts_with("HEAD ") {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                            total
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    } else if let Some(rline) = req.lines().find(|l| l.to_ascii_lowercase().starts_with("range:")) {
                        let spec = rline.split_once(':').unwrap().1.trim().strip_prefix("bytes=").unwrap();
                        let (s_str, e_str) = spec.split_once('-').unwrap();
                        let s: usize = s_str.parse().unwrap();
                        let e: usize = e_str.parse::<usize>().unwrap().min(total - 1);
                        let slice = &d[s..=e];
                        let head = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            s,
                            e,
                            total,
                            slice.len()
                        );
                        let _ = sock.write_all(head.as_bytes()).await;
                        let _ = sock.write_all(slice).await;
                    }
                });
            }
        });

        let engine = DownloadEngine::new_for_test();
        let res = preview_remote_zip(&engine, &format!("http://{}/archive.zip", addr), None)
            .await
            .unwrap();
        srv.abort();

        assert_eq!(res.total_entries, 3);
        assert_eq!(res.total_unpacked_size, 18 + 256);
        assert!(res.entries.iter().any(|e| e.name == "data/test.bin"));
    }

    #[test]
    fn test_bh21_zip_preview_strips_bidi_rlo() {
        let buf = std::io::Cursor::new(Vec::new());
        let mut zw = zip::ZipWriter::new(buf);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("invoice_\u{202E}fdp.exe", opts).unwrap();
        zw.write_all(b"MZ").unwrap();
        let bytes = zw.finish().unwrap().into_inner();
        let eocd_off = find_eocd(&bytes).unwrap();
        let cd_size = read_u32_le(&bytes, eocd_off + 12).unwrap() as usize;
        let cd_off = read_u32_le(&bytes, eocd_off + 16).unwrap() as usize;
        let res = parse_central_directory(&bytes[cd_off..cd_off + cd_size]).unwrap();
        assert_eq!(res.entries.len(), 1);
        assert!(!res.entries[0].name.contains('\u{202E}'));
        assert_eq!(res.entries[0].name, "invoice_fdp.exe");
    }

    #[tokio::test]
    async fn test_bh17_fetch_range_rejects_oversized_stream() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let big = vec![b'A'; 4096];
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-9/4096\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    big.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(&big).await;
            }
        });
        let client = reqwest::Client::new();
        let err = fetch_range(
            &client,
            &format!("http://{}/bomb.zip", addr),
            &reqwest::header::HeaderMap::new(),
            0,
            9,
        )
        .await
        .unwrap_err();
        let _ = srv.await;
        assert!(err.contains("oversized range payload"));
    }
}

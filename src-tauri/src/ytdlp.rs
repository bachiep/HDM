use crate::engine::{sanitize_filename, validate_url, ControlSignal};
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;

#[derive(Debug, Clone)]
pub struct YtdlpProgressUpdate {
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub speed_bytes_per_sec: Option<u64>,
    pub eta_seconds: Option<u64>,
    pub final_filepath: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum YtdlpOutcome {
    Completed,
    Paused,
    Cancelled,
}

fn sanitize_header_value(s: &str) -> String {
    s.chars()
        .filter(|&c| c != '\r' && c != '\n' && c != '\0')
        .collect()
}

fn parse_opt_u64(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("NA") || trimmed.eq_ignore_ascii_case("None") {
        return None;
    }
    trimmed
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| v as u64)
}

pub fn parse_progress_line(line: &str) -> Option<YtdlpProgressUpdate> {
    if let Some(rest) = line.strip_prefix("HDM_PROG|") {
        let parts: Vec<&str> = rest.split('|').collect();
        if parts.len() >= 5 {
            let downloaded_bytes = parse_opt_u64(parts[0]);
            let total_bytes = parse_opt_u64(parts[1]).or_else(|| parse_opt_u64(parts[2]));
            let speed_bytes_per_sec = parse_opt_u64(parts[3]);
            let eta_seconds = parse_opt_u64(parts[4]);
            return Some(YtdlpProgressUpdate {
                downloaded_bytes,
                total_bytes,
                speed_bytes_per_sec,
                eta_seconds,
                final_filepath: None,
            });
        }
    }

    if let Some(rest) = line.strip_prefix("HDM_FILE|") {
        let trimmed = rest.trim();
        if !trimmed.is_empty() {
            return Some(YtdlpProgressUpdate {
                downloaded_bytes: None,
                total_bytes: None,
                speed_bytes_per_sec: None,
                eta_seconds: None,
                final_filepath: Some(trimmed.to_string()),
            });
        }
    }

    None
}

/// Returns true when `name --version` (or `-version` for ffmpeg) runs successfully.
pub fn is_tool_available(name: &str) -> bool {
    let mut cmd = std::process::Command::new(name);
    cmd.arg(if name == "ffmpeg" { "-version" } else { "--version" })
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.status().map(|s| s.success()).unwrap_or(false)
}

pub fn format_ytdlp_output_template(save_dir: &Path, desired_filename: Option<&str>) -> String {
    match desired_filename
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(name) => {
            // Escape '%' as '%%' so user-supplied filenames cannot trigger yt-dlp template expansion.
            let safe = sanitize_filename(name).replace('%', "%%");
            save_dir.join(safe).to_string_lossy().to_string()
        }
        None => save_dir
            .join("%(title).180B.%(ext)s")
            .to_string_lossy()
            .to_string(),
    }
}

/// Safely runs `yt-dlp` directly (no shell) with `--` separating options from the URL.
pub async fn run_ytdlp_download<F>(
    url: &str,
    save_dir: &Path,
    desired_filename: Option<&str>,
    headers: Option<&HashMap<String, String>>,
    speed_limit_kbps: u64,
    mut control_rx: watch::Receiver<ControlSignal>,
    mut on_progress: F,
) -> Result<YtdlpOutcome, String>
where
    F: FnMut(YtdlpProgressUpdate),
{
    let validated_url = validate_url(url)?;

    tokio::fs::create_dir_all(save_dir)
        .await
        .map_err(|e| format!("Failed to create save directory {:?}: {}", save_dir, e))?;

    let output_template = format_ytdlp_output_template(save_dir, desired_filename);

    let mut cmd = Command::new("yt-dlp");
    cmd.arg("--newline")
        .arg("--no-colors")
        .arg("--progress")
        .arg("--progress-template")
        .arg("download:HDM_PROG|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s")
        .arg("--print")
        .arg("after_move:HDM_FILE|%(filepath)s")
        .arg("-o")
        .arg(&output_template);

    if speed_limit_kbps > 0 {
        cmd.arg("--limit-rate").arg(format!("{}K", speed_limit_kbps));
    }

    if let Some(hdrs) = headers {
        for (k, v) in hdrs {
            let clean_k = sanitize_header_value(k);
            let clean_v = sanitize_header_value(v);
            if !clean_k.trim().is_empty() {
                cmd.arg("--add-header")
                    .arg(format!("{}: {}", clean_k.trim(), clean_v.trim()));
            }
        }
    }

    // Strict `--` argument separator prevents URL from ever being parsed as a CLI flag.
    cmd.arg("--").arg(validated_url.as_str());

    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "yt-dlp executable not found in PATH. Please install yt-dlp to download media streams."
                .to_string()
        } else {
            format!("Failed to spawn yt-dlp: {}", e)
        }
    })?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Failed to capture yt-dlp stdout".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "Failed to capture yt-dlp stderr".to_string())?;

    let stderr_handle = tokio::spawn(async move {
        let mut reader = BufReader::new(stderr).lines();
        let mut last_lines = Vec::new();
        while let Ok(Some(line)) = reader.next_line().await {
            if last_lines.len() >= 10 {
                last_lines.remove(0);
            }
            last_lines.push(line);
        }
        last_lines.join("\n")
    });

    let mut stdout_lines = BufReader::new(stdout).lines();

    loop {
        if *control_rx.borrow() != ControlSignal::Run {
            let sig = *control_rx.borrow();
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Ok(if sig == ControlSignal::Pause {
                YtdlpOutcome::Paused
            } else {
                YtdlpOutcome::Cancelled
            });
        }

        tokio::select! {
            changed = control_rx.changed() => {
                if changed.is_ok() {
                    let sig = *control_rx.borrow();
                    if sig != ControlSignal::Run {
                        let _ = child.kill().await;
                        let _ = child.wait().await;
                        return Ok(if sig == ControlSignal::Pause {
                            YtdlpOutcome::Paused
                        } else {
                            YtdlpOutcome::Cancelled
                        });
                    }
                }
            }
            line_res = stdout_lines.next_line() => {
                match line_res {
                    Ok(Some(line)) => {
                        if let Some(update) = parse_progress_line(&line) {
                            on_progress(update);
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        let _ = child.kill().await;
                        return Err(format!("Error reading yt-dlp output: {}", e));
                    }
                }
            }
        }
    }

    let status = child
        .wait()
        .await
        .map_err(|e| format!("Failed waiting for yt-dlp exit: {}", e))?;
    let stderr_tail = stderr_handle.await.unwrap_or_default();

    if status.success() {
        Ok(YtdlpOutcome::Completed)
    } else {
        let detail = if stderr_tail.trim().is_empty() {
            format!("yt-dlp exited with status {}", status)
        } else {
            format!("yt-dlp failed ({}): {}", status, stderr_tail.trim())
        };
        Err(detail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_ytdlp_output_template_escapes_percent() {
        let dir = Path::new("C:\\Downloads");
        let tpl = format_ytdlp_output_template(dir, Some("%(title)s_100%.mp4"));
        assert!(tpl.ends_with("%%(title)s_100%%.mp4"), "got: {}", tpl);

        let default_tpl = format_ytdlp_output_template(dir, None);
        assert!(default_tpl.ends_with("%(title).180B.%(ext)s"));
    }
}

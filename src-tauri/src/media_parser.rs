//! Pure-Rust HLS (`.m3u8`) and MPEG-DASH (`.mpd`) manifest parser.
//!
//! Produces a flat, ordered `SegmentPlan` (optional init segment + media segments)
//! that the engine downloads concurrently and concatenates into a single file.
//! Also hosts the tiny tolerant markup tokenizer reused by the site grabber.

use reqwest::header::HeaderMap;
use reqwest::Client;
use std::collections::HashMap;
use url::Url;

const MAX_MANIFEST_BYTES: usize = 8 * 1024 * 1024;
const MAX_SEGMENTS: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestKind {
    Hls,
    Dash,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SegmentPlan {
    pub kind: ManifestKind,
    pub init: Option<Url>,
    pub segments: Vec<Url>,
    /// Suggested output extension without dot ("ts" | "mp4").
    pub ext: &'static str,
}

impl SegmentPlan {
    /// Ordered list of every URL to fetch (init segment first when present).
    pub fn all_urls(&self) -> Vec<Url> {
        let mut v = Vec::with_capacity(self.segments.len() + 1);
        if let Some(i) = &self.init {
            v.push(i.clone());
        }
        v.extend(self.segments.iter().cloned());
        v
    }
}

pub fn manifest_kind_from_url(raw: &str) -> Option<ManifestKind> {
    let path = Url::parse(raw).ok()?.path().to_ascii_lowercase();
    if path.ends_with(".m3u8") {
        Some(ManifestKind::Hls)
    } else if path.ends_with(".mpd") {
        Some(ManifestKind::Dash)
    } else {
        None
    }
}

pub fn manifest_kind_from_content_type(ct: &str) -> Option<ManifestKind> {
    let lower = ct.to_ascii_lowercase();
    let main = lower.split(';').next().unwrap_or("").trim();
    match main {
        "application/vnd.apple.mpegurl"
        | "application/x-mpegurl"
        | "audio/mpegurl"
        | "audio/x-mpegurl" => Some(ManifestKind::Hls),
        "application/dash+xml" => Some(ManifestKind::Dash),
        _ => None,
    }
}

// ───────────────────────────── Markup tokenizer ─────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct Tag {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub closing: bool,
    pub self_closing: bool,
    /// Entity-decoded, trimmed text between this tag and the next `<`.
    pub text: String,
}

impl Tag {
    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn attr_ci(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }

    pub fn is(&self, name: &str) -> bool {
        self.name.eq_ignore_ascii_case(name)
    }
}

pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    s.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&#x2F;", "/")
        .replace("&amp;", "&")
}

/// Tolerant tag tokenizer for XML (MPD) and real-world HTML. Skips comments,
/// processing instructions, doctype and CDATA. Never panics on malformed input.
pub fn tokenize_tags(text: &str) -> Vec<Tag> {
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let mut tags: Vec<Tag> = Vec::new();

    while i < n {
        let Some(rel) = text[i..].find('<') else {
            break;
        };
        i += rel;

        if text[i..].starts_with("<!--") {
            match text[i + 4..].find("-->") {
                Some(end) => i = i + 4 + end + 3,
                None => break,
            }
            continue;
        }
        if text[i..].starts_with("<![CDATA[") {
            match text[i + 9..].find("]]>") {
                Some(end) => i = i + 9 + end + 3,
                None => break,
            }
            continue;
        }
        if i + 1 < n && (bytes[i + 1] == b'?' || bytes[i + 1] == b'!') {
            match text[i..].find('>') {
                Some(end) => i += end + 1,
                None => break,
            }
            continue;
        }

        let mut j = i + 1;
        let mut tag = Tag::default();
        if j < n && bytes[j] == b'/' {
            tag.closing = true;
            j += 1;
        }
        let name_start = j;
        while j < n && !bytes[j].is_ascii_whitespace() && bytes[j] != b'>' && bytes[j] != b'/' {
            j += 1;
        }
        if j == name_start || !(bytes[name_start] as char).is_ascii_alphabetic() {
            // Not a real tag (e.g. "a < b"); skip the '<'.
            i += 1;
            continue;
        }
        tag.name = text[name_start..j].to_string();

        // Attributes
        loop {
            while j < n && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j >= n {
                break;
            }
            match bytes[j] {
                b'>' => {
                    j += 1;
                    break;
                }
                b'/' => {
                    tag.self_closing = true;
                    j += 1;
                    continue;
                }
                _ => {}
            }
            let key_start = j;
            while j < n
                && !bytes[j].is_ascii_whitespace()
                && bytes[j] != b'='
                && bytes[j] != b'>'
                && bytes[j] != b'/'
            {
                j += 1;
            }
            if j == key_start {
                j += 1;
                continue;
            }
            let key = text[key_start..j].to_string();
            while j < n && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let mut value = String::new();
            if j < n && bytes[j] == b'=' {
                j += 1;
                while j < n && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < n && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let quote = bytes[j];
                    j += 1;
                    let vs = j;
                    while j < n && bytes[j] != quote {
                        j += 1;
                    }
                    value = decode_entities(&text[vs..j.min(n)]);
                    if j < n {
                        j += 1;
                    }
                } else {
                    let vs = j;
                    while j < n && !bytes[j].is_ascii_whitespace() && bytes[j] != b'>' {
                        j += 1;
                    }
                    value = decode_entities(&text[vs..j]);
                }
            }
            tag.attrs.push((key, value));
        }

        // Text up to the next '<'
        let text_end = text[j.min(n)..].find('<').map(|p| j + p).unwrap_or(n);
        if j <= text_end && j <= n {
            tag.text = decode_entities(text[j..text_end].trim());
        }
        i = j.max(i + 1);
        tags.push(tag);
    }

    tags
}

// ─────────────────────────────────── HLS ────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct HlsVariant {
    pub bandwidth: u64,
    pub url: Url,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HlsMediaPlaylist {
    pub init: Option<Url>,
    pub segments: Vec<Url>,
    pub encrypted: bool,
    pub ended: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum HlsPlaylist {
    Master(Vec<HlsVariant>),
    Media(HlsMediaPlaylist),
}

fn parse_attr_list(s: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut key = String::new();
    let mut val = String::new();
    let mut in_key = true;
    let mut in_quote = false;
    for c in s.chars() {
        if in_key {
            match c {
                '=' => in_key = false,
                ',' => key.clear(),
                _ => key.push(c),
            }
        } else if c == '"' {
            in_quote = !in_quote;
        } else if c == ',' && !in_quote {
            map.insert(key.trim().to_ascii_uppercase(), val.clone());
            key.clear();
            val.clear();
            in_key = true;
        } else {
            val.push(c);
        }
    }
    if !in_key && !key.trim().is_empty() {
        map.insert(key.trim().to_ascii_uppercase(), val);
    }
    map
}

pub fn parse_hls(base: &Url, text: &str) -> Result<HlsPlaylist, String> {
    let body = text.trim_start_matches('\u{feff}');
    let mut lines = body.lines().map(str::trim).filter(|l| !l.is_empty());
    match lines.next() {
        Some(first) if first.starts_with("#EXTM3U") => {}
        _ => return Err("Not a valid HLS playlist (missing #EXTM3U)".to_string()),
    }

    let mut variants: Vec<HlsVariant> = Vec::new();
    let mut segments: Vec<Url> = Vec::new();
    let mut init: Option<Url> = None;
    let mut encrypted = false;
    let mut ended = false;
    let mut pending_variant_bw: Option<u64> = None;
    let mut pending_segment = false;

    for line in lines {
        if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let attrs = parse_attr_list(rest);
            pending_variant_bw = Some(
                attrs
                    .get("BANDWIDTH")
                    .or_else(|| attrs.get("AVERAGE-BANDWIDTH"))
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .unwrap_or(0),
            );
        } else if line.starts_with("#EXTINF") {
            pending_segment = true;
        } else if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            let attrs = parse_attr_list(rest);
            if let Some(uri) = attrs.get("URI") {
                init = base.join(uri).ok();
            }
        } else if let Some(rest) = line.strip_prefix("#EXT-X-KEY:") {
            let attrs = parse_attr_list(rest);
            if let Some(method) = attrs.get("METHOD") {
                if !method.eq_ignore_ascii_case("NONE") {
                    encrypted = true;
                }
            }
        } else if line.starts_with("#EXT-X-ENDLIST") {
            ended = true;
        } else if line.starts_with('#') {
            continue;
        } else if let Some(bw) = pending_variant_bw.take() {
            if let Ok(u) = base.join(line) {
                variants.push(HlsVariant {
                    bandwidth: bw,
                    url: u,
                });
            }
        } else if pending_segment {
            pending_segment = false;
            if let Ok(u) = base.join(line) {
                segments.push(u);
            }
            if segments.len() > MAX_SEGMENTS {
                return Err("HLS playlist has too many segments".to_string());
            }
        }
    }

    if !variants.is_empty() {
        return Ok(HlsPlaylist::Master(variants));
    }
    Ok(HlsPlaylist::Media(HlsMediaPlaylist {
        init,
        segments,
        encrypted,
        ended,
    }))
}

pub fn pick_best_variant(variants: &[HlsVariant]) -> Option<&HlsVariant> {
    variants.iter().max_by_key(|v| v.bandwidth)
}

// ─────────────────────────────────── DASH ───────────────────────────────────

/// Parses ISO-8601 durations such as `PT1H2M3.5S` / `P1DT2H` into seconds.
pub fn parse_iso_duration(s: &str) -> Option<f64> {
    let s = s.trim();
    let rest = s.strip_prefix('P')?;
    let (date_part, time_part) = match rest.split_once('T') {
        Some((d, t)) => (d, t),
        None => (rest, ""),
    };
    let mut total = 0.0f64;
    let mut num = String::new();
    for c in date_part.chars() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
        } else {
            let v: f64 = num.parse().ok()?;
            num.clear();
            match c {
                'Y' => total += v * 365.0 * 86400.0,
                'M' => total += v * 30.0 * 86400.0,
                'W' => total += v * 7.0 * 86400.0,
                'D' => total += v * 86400.0,
                _ => return None,
            }
        }
    }
    for c in time_part.chars() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
        } else {
            let v: f64 = num.parse().ok()?;
            num.clear();
            match c {
                'H' => total += v * 3600.0,
                'M' => total += v * 60.0,
                'S' => total += v,
                _ => return None,
            }
        }
    }
    Some(total)
}

/// Expands `$RepresentationID$`, `$Bandwidth$`, `$Number%05d$`, `$Time$`, `$$`.
pub fn expand_template(tpl: &str, rep_id: &str, bandwidth: u64, number: u64, time: u64) -> String {
    let mut out = String::new();
    let mut rest = tpl;
    while let Some(pos) = rest.find('$') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        match after.find('$') {
            None => {
                out.push_str(&rest[pos..]);
                return out;
            }
            Some(end) => {
                let tok = &after[..end];
                if tok.is_empty() {
                    out.push('$');
                } else {
                    let (name, fmt) = match tok.find('%') {
                        Some(i) => (&tok[..i], Some(&tok[i + 1..])),
                        None => (tok, None),
                    };
                    let width = fmt
                        .map(|f| {
                            f.trim_start_matches('0')
                                .trim_end_matches('d')
                                .parse::<usize>()
                                .unwrap_or(0)
                        })
                        .unwrap_or(0);
                    let value = match name {
                        "RepresentationID" => Some(rep_id.to_string()),
                        "Bandwidth" => Some(bandwidth.to_string()),
                        "Number" => Some(number.to_string()),
                        "Time" => Some(time.to_string()),
                        _ => None,
                    };
                    match value {
                        Some(v) => {
                            for _ in v.len()..width {
                                out.push('0');
                            }
                            out.push_str(&v);
                        }
                        None => {
                            out.push('$');
                            out.push_str(tok);
                            out.push('$');
                        }
                    }
                }
                rest = &after[end + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[derive(Debug, Clone, Default)]
struct TemplateDef {
    media: String,
    init: Option<String>,
    start_number: u64,
    timescale: u64,
    duration: u64,
    /// (t, d, r)
    timeline: Vec<(Option<u64>, u64, i64)>,
}

#[derive(Debug, Clone, Default)]
struct ListDef {
    init: Option<String>,
    media: Vec<String>,
}

#[derive(Debug, Clone)]
struct RepDef {
    id: String,
    bandwidth: u64,
    is_video: bool,
    base: Url,
    has_base_url: bool,
    template: Option<TemplateDef>,
    list: Option<ListDef>,
    period_duration: Option<f64>,
}

#[derive(Default)]
struct RepAcc {
    id: String,
    bandwidth: u64,
    is_video: bool,
    has_base_url: bool,
    template: Option<TemplateDef>,
    list: Option<ListDef>,
}

fn expand_rep(rep: &RepDef) -> Result<(Option<Url>, Vec<Url>), String> {
    if let Some(list) = &rep.list {
        let init = list
            .init
            .as_ref()
            .and_then(|s| rep.base.join(s).ok());
        let segs: Vec<Url> = list
            .media
            .iter()
            .filter_map(|m| rep.base.join(m).ok())
            .collect();
        if !segs.is_empty() {
            return Ok((init, segs));
        }
    }

    if let Some(t) = &rep.template {
        if t.media.is_empty() {
            return Err("DASH SegmentTemplate has no media attribute".to_string());
        }
        let init = t
            .init
            .as_ref()
            .map(|i| expand_template(i, &rep.id, rep.bandwidth, 0, 0))
            .and_then(|s| rep.base.join(&s).ok());

        let mut segs: Vec<Url> = Vec::new();
        let mut number = t.start_number;

        if !t.timeline.is_empty() {
            let mut time = 0u64;
            for (t_opt, d, r) in &t.timeline {
                if let Some(tt) = t_opt {
                    time = *tt;
                }
                let repeats = if *r < 0 { 0 } else { *r as u64 };
                for _ in 0..=repeats {
                    let path = expand_template(&t.media, &rep.id, rep.bandwidth, number, time);
                    segs.push(
                        rep.base
                            .join(&path)
                            .map_err(|e| format!("Bad DASH segment URL '{}': {}", path, e))?,
                    );
                    number += 1;
                    time += *d;
                    if segs.len() > MAX_SEGMENTS {
                        return Err("DASH manifest has too many segments".to_string());
                    }
                }
            }
        } else if t.duration > 0 {
            let dur = rep
                .period_duration
                .ok_or_else(|| "DASH manifest lacks a presentation duration".to_string())?;
            let count = ((dur * t.timescale as f64) / t.duration as f64).ceil() as u64;
            if count as usize > MAX_SEGMENTS {
                return Err("DASH manifest has too many segments".to_string());
            }
            for k in 0..count {
                let time = k * t.duration;
                let path = expand_template(&t.media, &rep.id, rep.bandwidth, number, time);
                segs.push(
                    rep.base
                        .join(&path)
                        .map_err(|e| format!("Bad DASH segment URL '{}': {}", path, e))?,
                );
                number += 1;
            }
        } else {
            return Err("DASH SegmentTemplate has neither timeline nor duration".to_string());
        }
        return Ok((init, segs));
    }

    if rep.has_base_url {
        return Ok((None, vec![rep.base.clone()]));
    }
    Err("DASH Representation has no downloadable segment info".to_string())
}

pub fn parse_dash(base: &Url, text: &str) -> Result<SegmentPlan, String> {
    let tags = tokenize_tags(text);
    if !tags.iter().any(|t| t.name == "MPD" && !t.closing) {
        return Err("Not a valid DASH manifest (missing <MPD>)".to_string());
    }

    let mut base_stack: Vec<(String, Url)> = vec![("root".to_string(), base.clone())];
    let mut mpd_dur: Option<f64> = None;
    let mut period_dur: Option<f64> = None;
    let mut adapt_mime = String::new();
    let mut adapt_template: Option<TemplateDef> = None;
    let mut adapt_list: Option<ListDef> = None;
    let mut cur_rep: Option<RepAcc> = None;
    let mut cur_tpl: Option<TemplateDef> = None;
    let mut cur_list: Option<ListDef> = None;
    let mut reps: Vec<RepDef> = Vec::new();

    macro_rules! commit_tpl {
        () => {
            if let Some(t) = cur_tpl.take() {
                if let Some(r) = cur_rep.as_mut() {
                    r.template = Some(t);
                } else {
                    adapt_template = Some(t);
                }
            }
        };
    }
    macro_rules! commit_list {
        () => {
            if let Some(l) = cur_list.take() {
                if let Some(r) = cur_rep.as_mut() {
                    r.list = Some(l);
                } else {
                    adapt_list = Some(l);
                }
            }
        };
    }

    for tag in &tags {
        let top_base = base_stack.last().map(|b| b.1.clone()).unwrap_or_else(|| base.clone());

        if tag.closing {
            match tag.name.as_str() {
                "SegmentTemplate" => {
                    commit_tpl!();
                }
                "SegmentList" => {
                    commit_list!();
                }
                "Representation" => {
                    if let Some(acc) = cur_rep.take() {
                        reps.push(RepDef {
                            id: acc.id,
                            bandwidth: acc.bandwidth,
                            is_video: acc.is_video,
                            base: top_base.clone(),
                            has_base_url: acc.has_base_url,
                            template: acc.template.or_else(|| adapt_template.clone()),
                            list: acc.list.or_else(|| adapt_list.clone()),
                            period_duration: period_dur.or(mpd_dur),
                        });
                    }
                    if base_stack.len() > 1 {
                        base_stack.pop();
                    }
                }
                "AdaptationSet" => {
                    adapt_template = None;
                    adapt_list = None;
                    adapt_mime.clear();
                    if base_stack.len() > 1 {
                        base_stack.pop();
                    }
                }
                "Period" => {
                    period_dur = None;
                    if base_stack.len() > 1 {
                        base_stack.pop();
                    }
                }
                "MPD" => {
                    if base_stack.len() > 1 {
                        base_stack.pop();
                    }
                }
                _ => {}
            }
            continue;
        }

        match tag.name.as_str() {
            "MPD" => {
                mpd_dur = tag.attr("mediaPresentationDuration").and_then(parse_iso_duration);
                if !tag.self_closing {
                    base_stack.push(("MPD".to_string(), top_base));
                }
            }
            "Period" => {
                period_dur = tag.attr("duration").and_then(parse_iso_duration);
                if !tag.self_closing {
                    base_stack.push(("Period".to_string(), top_base));
                }
            }
            "AdaptationSet" => {
                adapt_mime = tag
                    .attr("mimeType")
                    .or_else(|| tag.attr("contentType"))
                    .unwrap_or("")
                    .to_ascii_lowercase();
                adapt_template = None;
                adapt_list = None;
                if !tag.self_closing {
                    base_stack.push(("AdaptationSet".to_string(), top_base));
                }
            }
            "BaseURL" => {
                let t = tag.text.trim();
                if !t.is_empty() {
                    if let Some(top) = base_stack.last_mut() {
                        if let Ok(joined) = top.1.join(t) {
                            top.1 = joined;
                        }
                        if top.0 == "Representation" {
                            if let Some(r) = cur_rep.as_mut() {
                                r.has_base_url = true;
                            }
                        }
                    }
                }
            }
            "Representation" => {
                let mime = tag
                    .attr("mimeType")
                    .or_else(|| tag.attr("contentType"))
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_else(|| adapt_mime.clone());
                let acc = RepAcc {
                    id: tag.attr("id").unwrap_or("").to_string(),
                    bandwidth: tag
                        .attr("bandwidth")
                        .and_then(|b| b.parse::<u64>().ok())
                        .unwrap_or(0),
                    is_video: mime.contains("video"),
                    has_base_url: false,
                    template: None,
                    list: None,
                };
                if tag.self_closing {
                    reps.push(RepDef {
                        id: acc.id,
                        bandwidth: acc.bandwidth,
                        is_video: acc.is_video,
                        base: top_base,
                        has_base_url: false,
                        template: adapt_template.clone(),
                        list: adapt_list.clone(),
                        period_duration: period_dur.or(mpd_dur),
                    });
                } else {
                    cur_rep = Some(acc);
                    base_stack.push(("Representation".to_string(), top_base));
                }
            }
            "SegmentTemplate" => {
                cur_tpl = Some(TemplateDef {
                    media: tag.attr("media").unwrap_or("").to_string(),
                    init: tag.attr("initialization").map(|s| s.to_string()),
                    start_number: tag
                        .attr("startNumber")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(1),
                    timescale: tag
                        .attr("timescale")
                        .and_then(|v| v.parse().ok())
                        .filter(|v| *v > 0)
                        .unwrap_or(1),
                    duration: tag.attr("duration").and_then(|v| v.parse().ok()).unwrap_or(0),
                    timeline: Vec::new(),
                });
                if tag.self_closing {
                    commit_tpl!();
                }
            }
            "S" => {
                if let Some(t) = cur_tpl.as_mut() {
                    let d = tag.attr("d").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
                    if d > 0 {
                        t.timeline.push((
                            tag.attr("t").and_then(|v| v.parse::<u64>().ok()),
                            d,
                            tag.attr("r").and_then(|v| v.parse::<i64>().ok()).unwrap_or(0),
                        ));
                    }
                }
            }
            "SegmentList" => {
                cur_list = Some(ListDef::default());
                if tag.self_closing {
                    commit_list!();
                }
            }
            "Initialization" => {
                if let Some(l) = cur_list.as_mut() {
                    l.init = tag.attr("sourceURL").map(|s| s.to_string());
                }
            }
            "SegmentURL" => {
                if let Some(l) = cur_list.as_mut() {
                    if let Some(m) = tag.attr("media") {
                        l.media.push(m.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    if reps.is_empty() {
        return Err("DASH manifest contains no Representation".to_string());
    }

    // Prefer the highest-bandwidth video representation; fall back to any.
    let chosen = reps
        .iter()
        .filter(|r| r.is_video)
        .max_by_key(|r| r.bandwidth)
        .or_else(|| reps.iter().max_by_key(|r| r.bandwidth))
        .ok_or_else(|| "No DASH representation available".to_string())?;

    let (init, segments) = expand_rep(chosen)?;
    if segments.is_empty() {
        return Err("DASH manifest produced zero segments".to_string());
    }
    Ok(SegmentPlan {
        kind: ManifestKind::Dash,
        init,
        segments,
        ext: "mp4",
    })
}

// ─────────────────────────── Network resolution ────────────────────────────

async fn fetch_text(client: &Client, url: &Url, headers: &HeaderMap) -> Result<String, String> {
    use futures_util::StreamExt;

    let resp = client
        .get(url.as_str())
        .headers(headers.clone())
        .send()
        .await
        .map_err(|e| format!("Manifest request failed: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("Manifest server returned HTTP {}", resp.status()));
    }
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("Manifest stream error: {}", e))?;
        buf.extend_from_slice(&chunk);
        if buf.len() > MAX_MANIFEST_BYTES {
            return Err("Manifest exceeds 8 MiB size cap".to_string());
        }
    }
    Ok(String::from_utf8_lossy(&buf).to_string())
}

pub fn plan_from_hls_media(pl: HlsMediaPlaylist) -> Result<SegmentPlan, String> {
    if pl.encrypted {
        return Err(
            "Encrypted HLS (AES-128/SAMPLE-AES) is not supported by the native downloader; install yt-dlp + ffmpeg"
                .to_string(),
        );
    }
    if !pl.ended {
        return Err(
            "Live HLS streams (no #EXT-X-ENDLIST) are not supported by the native downloader"
                .to_string(),
        );
    }
    if pl.segments.is_empty() {
        return Err("HLS playlist contains no segments".to_string());
    }
    let ext = if pl.init.is_some() { "mp4" } else { "ts" };
    Ok(SegmentPlan {
        kind: ManifestKind::Hls,
        init: pl.init,
        segments: pl.segments,
        ext,
    })
}

/// Fetches and resolves an HLS/DASH manifest into a flat `SegmentPlan`.
pub async fn resolve_segment_plan(
    client: &Client,
    url: &str,
    headers: &HeaderMap,
    hint: Option<ManifestKind>,
) -> Result<SegmentPlan, String> {
    let parsed = Url::parse(url).map_err(|e| format!("Invalid manifest URL: {}", e))?;
    let text = fetch_text(client, &parsed, headers).await?;

    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    let kind = if trimmed.starts_with("#EXTM3U") {
        ManifestKind::Hls
    } else if trimmed.contains("<MPD") {
        ManifestKind::Dash
    } else {
        hint.ok_or_else(|| "Unrecognized manifest format".to_string())?
    };

    match kind {
        ManifestKind::Dash => parse_dash(&parsed, &text),
        ManifestKind::Hls => match parse_hls(&parsed, &text)? {
            HlsPlaylist::Media(m) => plan_from_hls_media(m),
            HlsPlaylist::Master(variants) => {
                let best = pick_best_variant(&variants)
                    .ok_or_else(|| "HLS master playlist has no variants".to_string())?;
                crate::engine::validate_subresource_url(&parsed, &best.url)?;
                let variant_headers =
                    crate::engine::sanitize_header_map_for_target(&parsed, &best.url, headers);
                let media_text = fetch_text(client, &best.url, &variant_headers).await?;
                match parse_hls(&best.url, &media_text)? {
                    HlsPlaylist::Media(m) => plan_from_hls_media(m),
                    HlsPlaylist::Master(_) => {
                        Err("Nested HLS master playlists are not supported".to_string())
                    }
                }
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://cdn.example.com/video/index.m3u8").unwrap()
    }

    #[test]
    fn test_kind_detection() {
        assert_eq!(
            manifest_kind_from_url("https://a.com/x/playlist.m3u8?token=1"),
            Some(ManifestKind::Hls)
        );
        assert_eq!(
            manifest_kind_from_url("https://a.com/manifest.MPD"),
            Some(ManifestKind::Dash)
        );
        assert_eq!(manifest_kind_from_url("https://a.com/file.zip"), None);
        assert_eq!(
            manifest_kind_from_content_type("application/vnd.apple.mpegurl; charset=utf-8"),
            Some(ManifestKind::Hls)
        );
        assert_eq!(
            manifest_kind_from_content_type("application/dash+xml"),
            Some(ManifestKind::Dash)
        );
    }

    #[test]
    fn test_hls_master_picks_highest_bandwidth() {
        let text = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360\nlow/index.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=3000000,CODECS=\"avc1.4d401f,mp4a.40.2\"\nhigh/index.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=1500000\nmid/index.m3u8\n";
        let HlsPlaylist::Master(vars) = parse_hls(&base(), text).unwrap() else {
            panic!("expected master");
        };
        assert_eq!(vars.len(), 3);
        let best = pick_best_variant(&vars).unwrap();
        assert_eq!(best.bandwidth, 3_000_000);
        assert_eq!(best.url.as_str(), "https://cdn.example.com/video/high/index.m3u8");
    }

    #[test]
    fn test_hls_media_playlist_relative_and_init() {
        let text = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:4.0,\nseg0.m4s\n#EXTINF:4.0,\n/abs/seg1.m4s\n#EXTINF:2.5,\nhttps://other.example.org/seg2.m4s\n#EXT-X-ENDLIST\n";
        let HlsPlaylist::Media(m) = parse_hls(&base(), text).unwrap() else {
            panic!("expected media");
        };
        assert!(m.ended && !m.encrypted);
        assert_eq!(m.init.unwrap().as_str(), "https://cdn.example.com/video/init.mp4");
        assert_eq!(m.segments.len(), 3);
        assert_eq!(m.segments[0].as_str(), "https://cdn.example.com/video/seg0.m4s");
        assert_eq!(m.segments[1].as_str(), "https://cdn.example.com/abs/seg1.m4s");
        assert_eq!(m.segments[2].as_str(), "https://other.example.org/seg2.m4s");
    }

    #[test]
    fn test_hls_rejects_encrypted_and_live() {
        let enc = "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k.key\"\n#EXTINF:4,\na.ts\n#EXT-X-ENDLIST\n";
        let HlsPlaylist::Media(m) = parse_hls(&base(), enc).unwrap() else {
            panic!()
        };
        assert!(plan_from_hls_media(m).is_err());

        let live = "#EXTM3U\n#EXTINF:4,\na.ts\n";
        let HlsPlaylist::Media(m) = parse_hls(&base(), live).unwrap() else {
            panic!()
        };
        assert!(plan_from_hls_media(m).is_err());
        assert!(parse_hls(&base(), "garbage").is_err());
    }

    #[test]
    fn test_expand_template_tokens() {
        assert_eq!(
            expand_template("seg_$RepresentationID$_$Number%05d$_$Time$.m4s", "v1", 500, 7, 9000),
            "seg_v1_00007_9000.m4s"
        );
        assert_eq!(expand_template("a$$b", "x", 0, 0, 0), "a$b");
        assert_eq!(expand_template("$Unknown$", "x", 0, 0, 0), "$Unknown$");
    }

    #[test]
    fn test_iso_duration() {
        assert_eq!(parse_iso_duration("PT1H2M3.5S"), Some(3723.5));
        assert_eq!(parse_iso_duration("PT30S"), Some(30.0));
        assert_eq!(parse_iso_duration("P1DT1H"), Some(90000.0));
        assert_eq!(parse_iso_duration("garbage"), None);
    }

    #[test]
    fn test_dash_segment_template_with_timeline() {
        let mpd = r#"<?xml version="1.0"?>
<MPD mediaPresentationDuration="PT20S">
 <BaseURL>media/</BaseURL>
 <Period>
  <AdaptationSet mimeType="audio/mp4">
   <Representation id="a1" bandwidth="128000">
     <SegmentTemplate media="a_$Number$.m4s" initialization="a_init.mp4" startNumber="1" timescale="1000" duration="5000"/>
   </Representation>
  </AdaptationSet>
  <AdaptationSet mimeType="video/mp4">
   <SegmentTemplate media="v_$RepresentationID$_$Time$.m4s" initialization="v_$RepresentationID$_init.mp4" timescale="1000">
     <SegmentTimeline><S t="0" d="4000" r="2"/><S d="2000"/></SegmentTimeline>
   </SegmentTemplate>
   <Representation id="lo" bandwidth="500000"/>
   <Representation id="hi" bandwidth="2500000"/>
  </AdaptationSet>
 </Period>
</MPD>"#;
        let b = Url::parse("https://cdn.example.com/dash/manifest.mpd").unwrap();
        let plan = parse_dash(&b, mpd).unwrap();
        assert_eq!(plan.kind, ManifestKind::Dash);
        assert_eq!(
            plan.init.as_ref().unwrap().as_str(),
            "https://cdn.example.com/dash/media/v_hi_init.mp4"
        );
        let urls: Vec<&str> = plan.segments.iter().map(|u| u.as_str()).collect();
        assert_eq!(
            urls,
            vec![
                "https://cdn.example.com/dash/media/v_hi_0.m4s",
                "https://cdn.example.com/dash/media/v_hi_4000.m4s",
                "https://cdn.example.com/dash/media/v_hi_8000.m4s",
                "https://cdn.example.com/dash/media/v_hi_12000.m4s",
            ]
        );
        assert_eq!(plan.ext, "mp4");
    }

    #[test]
    fn test_dash_duration_based_and_segment_list() {
        let mpd = r#"<MPD mediaPresentationDuration="PT12S"><Period><AdaptationSet mimeType="video/mp4">
          <Representation id="r" bandwidth="1">
            <SegmentTemplate media="s$Number%03d$.m4s" startNumber="0" timescale="1" duration="5"/>
          </Representation></AdaptationSet></Period></MPD>"#;
        let b = Url::parse("https://h.example/p/m.mpd").unwrap();
        let plan = parse_dash(&b, mpd).unwrap();
        let urls: Vec<&str> = plan.segments.iter().map(|u| u.as_str()).collect();
        assert_eq!(
            urls,
            vec![
                "https://h.example/p/s000.m4s",
                "https://h.example/p/s001.m4s",
                "https://h.example/p/s002.m4s"
            ]
        );

        let list = r#"<MPD><Period><AdaptationSet mimeType="video/mp4"><Representation id="x" bandwidth="9">
          <BaseURL>chunks/</BaseURL>
          <SegmentList><Initialization sourceURL="i.mp4"/><SegmentURL media="1.m4s"/><SegmentURL media="2.m4s"/></SegmentList>
          </Representation></AdaptationSet></Period></MPD>"#;
        let plan = parse_dash(&b, list).unwrap();
        assert_eq!(plan.init.unwrap().as_str(), "https://h.example/p/chunks/i.mp4");
        assert_eq!(plan.segments.len(), 2);
        assert_eq!(plan.segments[1].as_str(), "https://h.example/p/chunks/2.m4s");
        assert!(parse_dash(&b, "<html></html>").is_err());
    }

    #[test]
    fn test_tokenizer_entities_comments_and_unquoted() {
        let html = "<!-- <a href=x> --><a href=\"/p?a=1&amp;b=2\" class=btn>Go</a><img src='i.png'/><p>1 < 2</p>";
        let tags = tokenize_tags(html);
        let a = tags.iter().find(|t| t.is("a") && !t.closing).unwrap();
        assert_eq!(a.attr("href"), Some("/p?a=1&b=2"));
        assert_eq!(a.attr("class"), Some("btn"));
        assert_eq!(a.text, "Go");
        let img = tags.iter().find(|t| t.is("img")).unwrap();
        assert_eq!(img.attr("src"), Some("i.png"));
        assert!(img.self_closing);
        assert!(!tags.iter().any(|t| t.is("a") && t.attr("href") == Some("x")));
    }

    #[tokio::test]
    async fn test_bh08_hls_master_blocks_metadata_variant_ssrf() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=5000000\nhttp://169.254.169.254/latest/meta-data/\n";

        let srv = tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.apple.mpegurl\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    master.len(),
                    master
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let client = Client::new();
        let res = resolve_segment_plan(
            &client,
            &format!("http://{}/master.m3u8", addr),
            &HeaderMap::new(),
            Some(ManifestKind::Hls),
        )
        .await;
        let _ = srv.await;
        assert!(res.is_err());
        assert!(res
            .unwrap_err()
            .to_ascii_lowercase()
            .contains("link-local"));
    }
}

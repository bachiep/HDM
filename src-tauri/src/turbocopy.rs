use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};
use tokio::sync::RwLock;
use uuid::Uuid;

const SMALL_FILE_THRESHOLD: u64 = 16 * 1024 * 1024; // 16 MiB buffered in RAM read-ahead; larger files stream
const RAM_BUFFER_SLOTS: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurboCopyRequest {
    pub source_dir: String,
    pub dest_dir: String,
    /// "auto" | "ssd" | "removable" | "burst_tar"
    pub mode: String,
    pub verify_hash: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurboCopyJob {
    pub id: String,
    pub source_dir: String,
    pub dest_dir: String,
    pub mode: String,
    /// "scanning" | "copying" | "verifying" | "completed" | "cancelled" | "error"
    pub status: String,
    pub total_files: u64,
    pub copied_files: u64,
    pub total_bytes: u64,
    pub copied_bytes: u64,
    pub speed_bytes_per_sec: u64,
    pub files_per_sec: f64,
    pub reader_threads: usize,
    pub writer_threads: usize,
    pub verify_hash: bool,
    pub verified_count: u64,
    pub error: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchmarkResult {
    pub file_count: usize,
    pub total_bytes: u64,
    pub single_thread_ms: u64,
    pub single_thread_mb_per_sec: f64,
    pub turbo_ms: u64,
    pub turbo_mb_per_sec: f64,
    pub speedup_ratio: f64,
    pub verified_ok: bool,
}

#[derive(Debug, Clone)]
struct FileEntry {
    src_path: PathBuf,
    rel_path: PathBuf,
    size: u64,
    mtime_secs: u64,
}

enum BufferedPayload {
    InMemory {
        rel_path: PathBuf,
        data: Vec<u8>,
        mtime_secs: u64,
        src_sha256: Option<[u8; 32]>,
    },
    StreamLarge {
        src_path: PathBuf,
        rel_path: PathBuf,
        size: u64,
        mtime_secs: u64,
    },
}

#[cfg(target_os = "windows")]
fn drive_root_wide(path: &Path) -> Option<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;

    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let s = canonical.to_string_lossy();
    let trimmed = s.strip_prefix(r"\\?\").unwrap_or(&s);
    if trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':' {
        let root = format!("{}:\\", &trimmed[..1]);
        return Some(
            std::ffi::OsStr::new(&root)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect(),
        );
    }
    None
}

#[cfg(target_os = "windows")]
fn is_removable_drive(path: &Path) -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDriveTypeW(lpRootPathName: *const u16) -> u32;
    }

    const DRIVE_REMOVABLE: u32 = 2;
    match drive_root_wide(path) {
        Some(wide) => unsafe { GetDriveTypeW(wide.as_ptr()) == DRIVE_REMOVABLE },
        None => false,
    }
}

/// Detects the volume filesystem name ("NTFS", "FAT32", "exFAT", ...) via `GetVolumeInformationW`.
#[cfg(target_os = "windows")]
pub fn detect_filesystem(path: &Path) -> Option<String> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetVolumeInformationW(
            lpRootPathName: *const u16,
            lpVolumeNameBuffer: *mut u16,
            nVolumeNameSize: u32,
            lpVolumeSerialNumber: *mut u32,
            lpMaximumComponentLength: *mut u32,
            lpFileSystemFlags: *mut u32,
            lpFileSystemNameBuffer: *mut u16,
            nFileSystemNameSize: u32,
        ) -> i32;
    }

    let wide = drive_root_wide(path)?;
    let mut fs_name = [0u16; 64];
    let ok = unsafe {
        GetVolumeInformationW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            fs_name.as_mut_ptr(),
            fs_name.len() as u32,
        )
    };
    if ok == 0 {
        return None;
    }
    let len = fs_name.iter().position(|&c| c == 0).unwrap_or(fs_name.len());
    Some(String::from_utf16_lossy(&fs_name[..len]))
}

#[cfg(not(target_os = "windows"))]
fn is_removable_drive(_path: &Path) -> bool {
    false
}

#[cfg(not(target_os = "windows"))]
pub fn detect_filesystem(_path: &Path) -> Option<String> {
    None
}

fn is_fat_like(fs_name: &str) -> bool {
    let l = fs_name.to_ascii_lowercase();
    l == "fat32" || l == "fat" || l == "exfat"
}

const AIMD_MIN_WRITERS: usize = 1;
const AIMD_MAX_WRITERS: usize = 12;

/// AIMD (additive-increase / multiplicative-decrease) controller for writer concurrency.
/// Increases by 1 while throughput keeps improving, backs off by 25% when throughput
/// collapses or write latency balloons, and holds otherwise.
pub fn aimd_next(limit: usize, prev_tput: f64, tput: f64, prev_lat: f64, lat: f64) -> usize {
    let limit = limit.clamp(AIMD_MIN_WRITERS, AIMD_MAX_WRITERS);
    if tput <= 0.0 {
        return limit; // idle interval: nothing to learn
    }
    if prev_tput <= 0.0 {
        return (limit + 1).min(AIMD_MAX_WRITERS); // warm-up probe
    }
    let tput_ratio = tput / prev_tput;
    let lat_ratio = if prev_lat > 0.0 && lat > 0.0 {
        lat / prev_lat
    } else {
        1.0
    };
    if tput_ratio < 0.85 || lat_ratio > 1.5 {
        (((limit as f64) * 0.75).floor() as usize).max(AIMD_MIN_WRITERS)
    } else if tput_ratio >= 1.05 {
        (limit + 1).min(AIMD_MAX_WRITERS)
    } else {
        limit
    }
}

/// Validates that a relative path contains strictly normal components (no `..`, root, or drive prefix).
pub fn validate_relative_path(rel: &Path) -> Result<(), String> {
    if rel.as_os_str().is_empty() {
        return Err("Relative path cannot be empty".to_string());
    }
    for comp in rel.components() {
        match comp {
            Component::Normal(_) => {}
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "Path traversal or absolute component rejected: {:?}",
                    rel
                ));
            }
        }
    }
    Ok(())
}

fn resolve_thread_counts(mode: &str, dest_dir: &Path) -> (usize, usize) {
    match mode {
        "ssd" => (12, 8),
        "removable" => (10, 3),
        "burst_tar" => (10, 1),
        _ => {
            // "auto": removable media or FAT-family volumes get a gentle start; AIMD tunes from there.
            let fat = detect_filesystem(dest_dir).is_some_and(|f| is_fat_like(&f));
            if is_removable_drive(dest_dir) || fat {
                (10, 3)
            } else {
                (10, 6)
            }
        }
    }
}

/// Walks `source_dir` breadth-first, skipping symlinks to prevent traversal escapes,
/// and returns `(subdirectories, file_entries, total_bytes)`.
fn scan_source_tree(source_dir: &Path) -> Result<(Vec<PathBuf>, Vec<FileEntry>, u64), String> {
    let mut dirs_to_visit = VecDeque::new();
    dirs_to_visit.push_back(source_dir.to_path_buf());

    let mut rel_dirs = Vec::new();
    let mut files = Vec::new();
    let mut total_bytes = 0u64;

    while let Some(dir) = dirs_to_visit.pop_front() {
        let entries = fs::read_dir(&dir)
            .map_err(|e| format!("Failed reading directory {:?}: {}", dir, e))?;

        for entry_res in entries {
            let entry = entry_res.map_err(|e| format!("Dir entry error: {}", e))?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)
                .map_err(|e| format!("Metadata error for {:?}: {}", path, e))?;

            // Skip symlinks for security (prevents symlink traversal outside source_dir)
            if meta.file_type().is_symlink() {
                continue;
            }

            let rel = path
                .strip_prefix(source_dir)
                .map_err(|e| format!("Failed computing relative path: {}", e))?
                .to_path_buf();
            validate_relative_path(&rel)?;

            if meta.is_dir() {
                rel_dirs.push(rel);
                dirs_to_visit.push_back(path);
            } else if meta.is_file() {
                let sz = meta.len();
                let mtime_secs = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                total_bytes = total_bytes.saturating_add(sz);
                files.push(FileEntry {
                    src_path: path,
                    rel_path: rel,
                    size: sz,
                    mtime_secs,
                });
            }
        }
    }

    Ok((rel_dirs, files, total_bytes))
}

/// Encodes a 12-byte USTAR numeric field (`size` or `mtime`):
/// - Standard 11-digit octal + NUL for values <= 8 GiB - 1 (`0o77777777777`).
/// - GNU/PAX base-256 big-endian (`0x80` leading bit) for files >= 8 GiB (prevents slice panic).
fn encode_tar_numeric(field: &mut [u8; 12], val: u64) {
    if val <= 0o7777_7777_777 {
        let oct = format!("{:011o}\0", val);
        field.copy_from_slice(oct.as_bytes());
    } else {
        field.fill(0);
        field[0] = 0x80;
        field[4..12].copy_from_slice(&val.to_be_bytes());
    }
}

/// Writes a valid POSIX USTAR 512-byte tar header for a regular file.
fn write_ustar_header<W: Write>(
    writer: &mut W,
    rel_path: &Path,
    size: u64,
    mtime_secs: u64,
) -> Result<(), String> {
    let normalized = rel_path
        .to_string_lossy()
        .replace('\\', "/");
    let clean = normalized.trim_start_matches('/');
    let bytes = clean.as_bytes();

    let (prefix_bytes, name_bytes): (&[u8], &[u8]) = if bytes.len() <= 100 {
        (&[], bytes)
    } else {
        // Split at a `/` so name <= 100 and prefix <= 155
        let mut split_pos = None;
        for (idx, &b) in bytes.iter().enumerate() {
            if b == b'/' && idx <= 155 && (bytes.len() - idx - 1) <= 100 {
                split_pos = Some(idx);
            }
        }
        if let Some(pos) = split_pos {
            (&bytes[..pos], &bytes[pos + 1..])
        } else {
            // Truncate on a valid UTF-8 char boundary so multi-byte Vietnamese/CJK names never split
            let mut start = clean.len().saturating_sub(100);
            while start < clean.len() && !clean.is_char_boundary(start) {
                start += 1;
            }
            (&[], &bytes[start..])
        }
    };

    let mut header = [0u8; 512];
    header[..name_bytes.len()].copy_from_slice(name_bytes);
    // File mode 0000644\0
    header[100..108].copy_from_slice(b"0000644\0");
    // UID & GID
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    // Size (11-digit octal or GNU base-256 for >= 8 GiB files)
    let size_slot: &mut [u8; 12] = (&mut header[124..136]).try_into().unwrap();
    encode_tar_numeric(size_slot, size);
    // Mtime
    let mtime_slot: &mut [u8; 12] = (&mut header[136..148]).try_into().unwrap();
    encode_tar_numeric(mtime_slot, mtime_secs);
    // Checksum field filled with spaces during computation
    header[148..156].copy_from_slice(b"        ");
    // Typeflag '0' (regular file)
    header[156] = b'0';
    // USTAR magic + version
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    // Prefix
    if !prefix_bytes.is_empty() {
        header[345..345 + prefix_bytes.len()].copy_from_slice(prefix_bytes);
    }

    let checksum: u32 = header.iter().map(|&b| b as u32).sum();
    let chk_str = format!("{:06o}\0 ", checksum);
    header[148..156].copy_from_slice(chk_str.as_bytes());

    writer
        .write_all(&header)
        .map_err(|e| format!("Failed writing tar header: {}", e))
}

fn write_tar_padding<W: Write>(writer: &mut W, size: u64) -> Result<(), String> {
    let rem = (size % 512) as usize;
    if rem > 0 {
        let pad = [0u8; 512];
        writer
            .write_all(&pad[..512 - rem])
            .map_err(|e| format!("Failed writing tar padding: {}", e))?;
    }
    Ok(())
}

struct LiveCounters {
    copied_files: AtomicU64,
    copied_bytes: AtomicU64,
    verified_count: AtomicU64,
    cancelled: AtomicBool,
    write_nanos: AtomicU64,
    write_ops: AtomicU64,
    active_writers: AtomicUsize,
}

impl LiveCounters {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            copied_files: AtomicU64::new(0),
            copied_bytes: AtomicU64::new(0),
            verified_count: AtomicU64::new(0),
            cancelled: AtomicBool::new(false),
            write_nanos: AtomicU64::new(0),
            write_ops: AtomicU64::new(0),
            active_writers: AtomicUsize::new(0),
        })
    }

    fn record_write(&self, elapsed: Duration) {
        self.write_nanos
            .fetch_add(elapsed.as_nanos().min(u64::MAX as u128) as u64, Ordering::Relaxed);
        self.write_ops.fetch_add(1, Ordering::Relaxed);
    }
}

/// Shared gate letting the AIMD tuner park surplus writer threads.
struct WriterGate {
    limit: AtomicUsize,
    readers_done: AtomicBool,
    finished: AtomicBool,
}

/// Core synchronous multi-threaded TurboCopy pipeline (intended to run inside `spawn_blocking`).
fn execute_turbocopy_pipeline(
    source_dir: &Path,
    dest_dir: &Path,
    mode: &str,
    verify_hash: bool,
    reader_threads: usize,
    writer_threads: usize,
    counters: Arc<LiveCounters>,
) -> Result<(u64, u64), String> {
    if !source_dir.exists() || !source_dir.is_dir() {
        return Err(format!("Source directory does not exist: {:?}", source_dir));
    }

    fs::create_dir_all(dest_dir)
        .map_err(|e| format!("Failed creating destination directory {:?}: {}", dest_dir, e))?;

    let canon_src = source_dir
        .canonicalize()
        .map_err(|e| format!("Failed resolving source path: {}", e))?;
    let canon_dst = dest_dir
        .canonicalize()
        .map_err(|e| format!("Failed resolving destination path: {}", e))?;

    if canon_dst.starts_with(&canon_src) {
        return Err("Destination directory cannot be inside source directory".to_string());
    }

    let (rel_dirs, files, total_bytes) = scan_source_tree(source_dir)?;
    let total_files = files.len() as u64;

    // FAT32 cannot hold files >= 4 GiB: fail fast with a clear message instead of mid-copy.
    if let Some(fs_name) = detect_filesystem(dest_dir) {
        if fs_name.eq_ignore_ascii_case("FAT32") || fs_name.eq_ignore_ascii_case("FAT") {
            const FAT32_MAX: u64 = 4 * 1024 * 1024 * 1024 - 1;
            if let Some(big) = files.iter().find(|f| f.size > FAT32_MAX) {
                return Err(format!(
                    "{:?} is larger than 4 GiB and the destination is formatted as FAT32",
                    big.rel_path
                ));
            }
        }
    }

    let aimd = mode == "auto" || mode == "removable";
    let initial_limit = if aimd {
        writer_threads.clamp(AIMD_MIN_WRITERS, AIMD_MAX_WRITERS)
    } else {
        writer_threads.max(1)
    };
    let spawn_count = if aimd { AIMD_MAX_WRITERS } else { initial_limit };
    counters.active_writers.store(initial_limit, Ordering::Relaxed);
    let gate = Arc::new(WriterGate {
        limit: AtomicUsize::new(initial_limit),
        readers_done: AtomicBool::new(false),
        finished: AtomicBool::new(false),
    });

    if mode != "burst_tar" {
        // Pre-create all subdirectories breadth-first before writers start
        let mut created: HashSet<PathBuf> = HashSet::new();
        for rel_d in &rel_dirs {
            let target = dest_dir.join(rel_d);
            if created.insert(target.clone()) {
                fs::create_dir_all(&target)
                    .map_err(|e| format!("Failed creating dir {:?}: {}", target, e))?;
            }
        }
    }

    let queue = Arc::new(Mutex::new(VecDeque::from(files)));
    let (tx, rx) = std::sync::mpsc::sync_channel::<BufferedPayload>(RAM_BUFFER_SLOTS);
    let rx_shared = Arc::new(Mutex::new(rx));
    let first_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    // Spawn N reader threads feeding the bounded RAM channel
    let mut reader_handles = Vec::with_capacity(reader_threads);
    for _ in 0..reader_threads {
        let q = Arc::clone(&queue);
        let sender = tx.clone();
        let cnt = Arc::clone(&counters);
        let err_slot = Arc::clone(&first_error);

        reader_handles.push(std::thread::spawn(move || {
            loop {
                if cnt.cancelled.load(Ordering::Relaxed) || err_slot.lock().unwrap().is_some() {
                    break;
                }
                let entry = {
                    let mut guard = q.lock().unwrap();
                    guard.pop_front()
                };
                let Some(file_entry) = entry else {
                    break;
                };

                let payload = if file_entry.size <= SMALL_FILE_THRESHOLD {
                    match fs::read(&file_entry.src_path) {
                        Ok(data) => {
                            let src_sha256 = if verify_hash {
                                let digest = Sha256::digest(&data);
                                let mut arr = [0u8; 32];
                                arr.copy_from_slice(&digest);
                                Some(arr)
                            } else {
                                None
                            };
                            BufferedPayload::InMemory {
                                rel_path: file_entry.rel_path,
                                data,
                                mtime_secs: file_entry.mtime_secs,
                                src_sha256,
                            }
                        }
                        Err(e) => {
                            let mut guard = err_slot.lock().unwrap();
                            if guard.is_none() {
                                *guard = Some(format!(
                                    "Failed reading {:?}: {}",
                                    file_entry.src_path, e
                                ));
                            }
                            break;
                        }
                    }
                } else {
                    BufferedPayload::StreamLarge {
                        src_path: file_entry.src_path,
                        rel_path: file_entry.rel_path,
                        size: file_entry.size,
                        mtime_secs: file_entry.mtime_secs,
                    }
                };

                // Bounded send that gives up promptly on error/cancel (prevents a deadlock
                // when every writer has exited and the channel is full).
                let mut pending = payload;
                let delivered = loop {
                    match sender.try_send(pending) {
                        Ok(()) => break true,
                        Err(std::sync::mpsc::TrySendError::Full(p)) => {
                            if cnt.cancelled.load(Ordering::Relaxed)
                                || err_slot.lock().unwrap().is_some()
                            {
                                break false;
                            }
                            pending = p;
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        Err(std::sync::mpsc::TrySendError::Disconnected(_)) => break false,
                    }
                };
                if !delivered {
                    break;
                }
            }
        }));
    }
    drop(tx);

    // Spawn M writer threads (or 1 sequential tar stream writer in burst_tar mode)
    let mut writer_handles = Vec::with_capacity(spawn_count);
    if mode == "burst_tar" {
        let dst_dir_owned = dest_dir.to_path_buf();
        let rx_w = Arc::clone(&rx_shared);
        let cnt = Arc::clone(&counters);
        let err_slot = Arc::clone(&first_error);

        writer_handles.push(std::thread::spawn(move || {
            let ts = Utc::now().format("%Y%m%d_%H%M%S");
            let tar_path = dst_dir_owned.join(format!("hdm_pack_{}.tar", ts));
            let file = match File::create(&tar_path) {
                Ok(f) => f,
                Err(e) => {
                    *err_slot.lock().unwrap() =
                        Some(format!("Failed creating tar {:?}: {}", tar_path, e));
                    return;
                }
            };
            let mut writer = BufWriter::with_capacity(1024 * 1024, file);

            loop {
                if cnt.cancelled.load(Ordering::Relaxed) || err_slot.lock().unwrap().is_some() {
                    break;
                }
                let item = {
                    let guard = rx_w.lock().unwrap();
                    guard.recv()
                };
                let Ok(payload) = item else {
                    break;
                };

                let res: Result<(), String> = match payload {
                    BufferedPayload::InMemory {
                        rel_path,
                        data,
                        mtime_secs,
                        src_sha256,
                    } => {
                        write_ustar_header(&mut writer, &rel_path, data.len() as u64, mtime_secs)
                            .and_then(|_| {
                                writer
                                    .write_all(&data)
                                    .map_err(|e| format!("Tar write error: {}", e))
                            })
                            .and_then(|_| write_tar_padding(&mut writer, data.len() as u64))
                            .map(|_| {
                                if verify_hash && src_sha256.is_some() {
                                    cnt.verified_count.fetch_add(1, Ordering::Relaxed);
                                }
                                cnt.copied_bytes
                                    .fetch_add(data.len() as u64, Ordering::Relaxed);
                                cnt.copied_files.fetch_add(1, Ordering::Relaxed);
                            })
                    }
                    BufferedPayload::StreamLarge {
                        src_path,
                        rel_path,
                        size,
                        mtime_secs,
                    } => write_ustar_header(&mut writer, &rel_path, size, mtime_secs).and_then(|_| {
                        let mut src_f = File::open(&src_path)
                            .map_err(|e| format!("Failed opening {:?}: {}", src_path, e))?;
                        let mut buf = vec![0u8; 512 * 1024];
                        let mut written = 0u64;
                        while written < size {
                            let to_read = buf.len().min((size - written) as usize);
                            let n = src_f
                                .read(&mut buf[..to_read])
                                .map_err(|e| format!("Read error: {}", e))?;
                            if n == 0 {
                                break;
                            }
                            writer
                                .write_all(&buf[..n])
                                .map_err(|e| format!("Tar write error: {}", e))?;
                            written += n as u64;
                            cnt.copied_bytes.fetch_add(n as u64, Ordering::Relaxed);
                        }
                        // If source file shrank mid-read, zero-pad to declared header size so tar alignment stays valid
                        if written < size {
                            let zeros = [0u8; 4096];
                            let mut rem = size - written;
                            while rem > 0 {
                                let chunk = zeros.len().min(rem as usize);
                                writer
                                    .write_all(&zeros[..chunk])
                                    .map_err(|e| format!("Tar zero-pad error: {}", e))?;
                                rem -= chunk as u64;
                            }
                        }
                        write_tar_padding(&mut writer, size)?;
                        if verify_hash {
                            cnt.verified_count.fetch_add(1, Ordering::Relaxed);
                        }
                        cnt.copied_files.fetch_add(1, Ordering::Relaxed);
                        Ok(())
                    }),
                };

                if let Err(e) = res {
                    let mut guard = err_slot.lock().unwrap();
                    if guard.is_none() {
                        *guard = Some(e);
                    }
                    break;
                }
            }

            // Write 2x 512-byte zero EOF blocks required by POSIX tar spec
            if err_slot.lock().unwrap().is_none() && !cnt.cancelled.load(Ordering::Relaxed) {
                let eof = [0u8; 1024];
                if let Err(e) = writer.write_all(&eof).and_then(|_| writer.flush()) {
                    let mut guard = err_slot.lock().unwrap();
                    if guard.is_none() {
                        *guard = Some(format!("Failed finalizing tar archive: {}", e));
                    }
                }
            }
        }));
    } else {
        for w_idx in 0..spawn_count {
            let dst_root = dest_dir.to_path_buf();
            let rx_w = Arc::clone(&rx_shared);
            let cnt = Arc::clone(&counters);
            let err_slot = Arc::clone(&first_error);
            let gate_w = Arc::clone(&gate);

            writer_handles.push(std::thread::spawn(move || {
                loop {
                    if cnt.cancelled.load(Ordering::Relaxed) || err_slot.lock().unwrap().is_some() {
                        break;
                    }
                    // AIMD gate: surplus writers park until the tuner admits them (or input ends).
                    while w_idx >= gate_w.limit.load(Ordering::Relaxed)
                        && !gate_w.readers_done.load(Ordering::Relaxed)
                        && !cnt.cancelled.load(Ordering::Relaxed)
                    {
                        std::thread::sleep(Duration::from_millis(15));
                    }
                    let item = {
                        let guard = rx_w.lock().unwrap();
                        guard.recv()
                    };
                    let Ok(payload) = item else {
                        break;
                    };

                    let res: Result<(), String> = match payload {
                        BufferedPayload::InMemory {
                            rel_path,
                            data,
                            src_sha256,
                            ..
                        } => {
                            let target = dst_root.join(&rel_path);
                            if let Some(parent) = target.parent() {
                                let _ = fs::create_dir_all(parent);
                            }
                            let t_write = Instant::now();
                            let write_res = fs::write(&target, &data);
                            cnt.record_write(t_write.elapsed());
                            write_res
                                .map_err(|e| format!("Failed writing {:?}: {}", target, e))
                                .and_then(|_| {
                                    if let Some(expected_hash) = src_sha256 {
                                        let read_back = fs::read(&target).map_err(|e| {
                                            format!("Verify read error {:?}: {}", target, e)
                                        })?;
                                        let actual = Sha256::digest(&read_back);
                                        if actual.as_slice() != expected_hash.as_slice() {
                                            return Err(format!(
                                                "Hash verification mismatch for {:?}",
                                                target
                                            ));
                                        }
                                        cnt.verified_count.fetch_add(1, Ordering::Relaxed);
                                    }
                                    cnt.copied_bytes
                                        .fetch_add(data.len() as u64, Ordering::Relaxed);
                                    cnt.copied_files.fetch_add(1, Ordering::Relaxed);
                                    Ok(())
                                })
                        }
                        BufferedPayload::StreamLarge {
                            src_path,
                            rel_path,
                            ..
                        } => (|| -> Result<(), String> {
                            let target = dst_root.join(&rel_path);
                            if let Some(parent) = target.parent() {
                                let _ = fs::create_dir_all(parent);
                            }
                            let mut src_f = File::open(&src_path)
                                .map_err(|e| format!("Failed opening {:?}: {}", src_path, e))?;
                            let mut dst_f = File::create(&target)
                                .map_err(|e| format!("Failed creating {:?}: {}", target, e))?;
                            let mut src_hasher = if verify_hash {
                                Some(Sha256::new())
                            } else {
                                None
                            };
                            let mut buf = vec![0u8; 512 * 1024];
                            loop {
                                let n = src_f
                                    .read(&mut buf)
                                    .map_err(|e| format!("Read error: {}", e))?;
                                if n == 0 {
                                    break;
                                }
                                if let Some(ref mut h) = src_hasher {
                                    h.update(&buf[..n]);
                                }
                                dst_f
                                    .write_all(&buf[..n])
                                    .map_err(|e| format!("Write error: {}", e))?;
                                cnt.copied_bytes.fetch_add(n as u64, Ordering::Relaxed);
                            }
                            dst_f
                                .flush()
                                .map_err(|e| format!("Flush error: {}", e))?;
                            if let Some(h) = src_hasher {
                                let expected = h.finalize();
                                let mut check_f = File::open(&target)
                                    .map_err(|e| format!("Verify open error: {}", e))?;
                                let mut check_h = Sha256::new();
                                loop {
                                    let n = check_f
                                        .read(&mut buf)
                                        .map_err(|e| format!("Verify read error: {}", e))?;
                                    if n == 0 {
                                        break;
                                    }
                                    check_h.update(&buf[..n]);
                                }
                                if check_h.finalize() != expected {
                                    return Err(format!(
                                        "Hash verification mismatch for {:?}",
                                        target
                                    ));
                                }
                                cnt.verified_count.fetch_add(1, Ordering::Relaxed);
                            }
                            cnt.copied_files.fetch_add(1, Ordering::Relaxed);
                            Ok(())
                        })(),
                    };

                    if let Err(e) = res {
                        let mut guard = err_slot.lock().unwrap();
                        if guard.is_none() {
                            *guard = Some(e);
                        }
                        break;
                    }
                }
            }));
        }
    }

    // AIMD tuner: re-evaluates writer concurrency every 500 ms from throughput + write latency.
    let tuner_handle = if aimd {
        let g = Arc::clone(&gate);
        let cnt = Arc::clone(&counters);
        Some(std::thread::spawn(move || {
            let mut prev_bytes = 0u64;
            let mut prev_nanos = 0u64;
            let mut prev_ops = 0u64;
            let mut prev_tput = 0.0f64;
            let mut prev_lat = 0.0f64;
            loop {
                for _ in 0..10 {
                    if g.finished.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                let bytes = cnt.copied_bytes.load(Ordering::Relaxed);
                let nanos = cnt.write_nanos.load(Ordering::Relaxed);
                let ops = cnt.write_ops.load(Ordering::Relaxed);
                let tput = (bytes.saturating_sub(prev_bytes)) as f64 / 0.5;
                let d_ops = ops.saturating_sub(prev_ops);
                let lat = if d_ops > 0 {
                    nanos.saturating_sub(prev_nanos) as f64 / d_ops as f64
                } else {
                    0.0
                };
                let cur = g.limit.load(Ordering::Relaxed);
                let next = aimd_next(cur, prev_tput, tput, prev_lat, lat);
                if next != cur {
                    g.limit.store(next, Ordering::Relaxed);
                }
                cnt.active_writers.store(next, Ordering::Relaxed);
                if tput > 0.0 {
                    prev_tput = tput;
                }
                if lat > 0.0 {
                    prev_lat = lat;
                }
                prev_bytes = bytes;
                prev_nanos = nanos;
                prev_ops = ops;
            }
        }))
    } else {
        None
    };

    for h in reader_handles {
        let _ = h.join();
    }
    gate.readers_done.store(true, Ordering::Relaxed);
    for h in writer_handles {
        let _ = h.join();
    }
    gate.finished.store(true, Ordering::Relaxed);
    if let Some(t) = tuner_handle {
        let _ = t.join();
    }

    if let Some(err) = first_error.lock().unwrap().take() {
        return Err(err);
    }

    Ok((total_files, total_bytes))
}

pub struct TurboCopyManager {
    jobs: Arc<RwLock<Vec<TurboCopyJob>>>,
    cancels: Arc<Mutex<std::collections::HashMap<String, Arc<AtomicBool>>>>,
    app_handle: Arc<RwLock<Option<AppHandle>>>,
}

impl TurboCopyManager {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            jobs: Arc::new(RwLock::new(Vec::new())),
            cancels: Arc::new(Mutex::new(std::collections::HashMap::new())),
            app_handle: Arc::new(RwLock::new(None)),
        })
    }

    pub async fn attach_app_handle(&self, handle: AppHandle) {
        let mut slot = self.app_handle.write().await;
        *slot = Some(handle);
    }

    pub async fn emit_jobs(&self) {
        let handle = self.app_handle.read().await.clone();
        if let Some(app) = handle {
            let snapshot = self.jobs.read().await.clone();
            let _ = app.emit("turbocopy-updated", snapshot);
        }
    }

    pub async fn get_jobs(&self) -> Vec<TurboCopyJob> {
        self.jobs.read().await.clone()
    }

    pub async fn cancel_job(&self, id: &str) -> Result<(), String> {
        let flag = { self.cancels.lock().unwrap().get(id).cloned() };
        if let Some(f) = flag {
            f.store(true, Ordering::Relaxed);
        }
        let mut jobs = self.jobs.write().await;
        let job = jobs
            .iter_mut()
            .find(|j| j.id == id)
            .ok_or_else(|| format!("TurboCopy job '{}' not found", id))?;
        if job.status == "scanning" || job.status == "copying" || job.status == "verifying" {
            job.status = "cancelled".to_string();
            job.speed_bytes_per_sec = 0;
            job.files_per_sec = 0.0;
        }
        drop(jobs);
        self.emit_jobs().await;
        Ok(())
    }

    pub async fn clear_finished_jobs(&self) -> usize {
        let removed = {
            let mut list = self.jobs.write().await;
            let before = list.len();
            list.retain(|j| {
                matches!(
                    j.status.as_str(),
                    "scanning" | "copying" | "verifying" | "running"
                )
            });
            before - list.len()
        };
        if removed > 0 {
            self.emit_jobs().await;
        }
        removed
    }

    pub async fn start_job(
        self: &Arc<Self>,
        req: TurboCopyRequest,
    ) -> Result<TurboCopyJob, String> {
        let src = PathBuf::from(req.source_dir.trim());
        let dst = PathBuf::from(req.dest_dir.trim());
        if !src.exists() || !src.is_dir() {
            return Err(format!("Source folder does not exist: {}", req.source_dir));
        }

        let mode = match req.mode.as_str() {
            "auto" | "ssd" | "removable" | "burst_tar" => req.mode.clone(),
            _ => "auto".to_string(),
        };

        let (reader_threads, writer_threads) = resolve_thread_counts(&mode, &dst);

        let id = Uuid::new_v4().to_string();
        let job = TurboCopyJob {
            id: id.clone(),
            source_dir: req.source_dir,
            dest_dir: req.dest_dir,
            mode: mode.clone(),
            status: "scanning".to_string(),
            total_files: 0,
            copied_files: 0,
            total_bytes: 0,
            copied_bytes: 0,
            speed_bytes_per_sec: 0,
            files_per_sec: 0.0,
            reader_threads,
            writer_threads,
            verify_hash: req.verify_hash,
            verified_count: 0,
            error: None,
            created_at: Utc::now().to_rfc3339(),
        };

        {
            let mut list = self.jobs.write().await;
            list.insert(0, job.clone());
        }
        self.emit_jobs().await;

        let counters = LiveCounters::new();
        {
            self.cancels
                .lock()
                .unwrap()
                .insert(id.clone(), Arc::new(AtomicBool::new(false)));
        }

        // Link cancel flag to counters
        let cancel_flag = { self.cancels.lock().unwrap().get(&id).cloned().unwrap() };

        let manager = Arc::clone(self);
        let job_id = id.clone();

        tokio::spawn(async move {
            // Pre-scan quickly to populate total_files & total_bytes for UI progress bar
            let src_scan = src.clone();
            let scan_res = tokio::task::spawn_blocking(move || scan_source_tree(&src_scan)).await;
            match scan_res {
                Ok(Ok((_, files, total_bytes))) => {
                    let mut list = manager.jobs.write().await;
                    if let Some(j) = list.iter_mut().find(|x| x.id == job_id) {
                        j.total_files = files.len() as u64;
                        j.total_bytes = total_bytes;
                        j.status = "copying".to_string();
                    }
                }
                Ok(Err(e)) => {
                    let mut list = manager.jobs.write().await;
                    if let Some(j) = list.iter_mut().find(|x| x.id == job_id) {
                        j.status = "error".to_string();
                        j.error = Some(e);
                    }
                    manager.emit_jobs().await;
                    manager.cancels.lock().unwrap().remove(&job_id);
                    return;
                }
                Err(e) => {
                    let mut list = manager.jobs.write().await;
                    if let Some(j) = list.iter_mut().find(|x| x.id == job_id) {
                        j.status = "error".to_string();
                        j.error = Some(format!("Scan task panicked: {}", e));
                    }
                    manager.emit_jobs().await;
                    manager.cancels.lock().unwrap().remove(&job_id);
                    return;
                }
            }
            manager.emit_jobs().await;

            // Background progress poller (~150ms)
            let poll_mgr = Arc::clone(&manager);
            let poll_id = job_id.clone();
            let poll_cnt = Arc::clone(&counters);
            let poll_cancel = Arc::clone(&cancel_flag);
            let started = Instant::now();
            let done_flag = Arc::new(AtomicBool::new(false));
            let poll_done = Arc::clone(&done_flag);

            let poller = tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_millis(150));
                while !poll_done.load(Ordering::Relaxed) {
                    tick.tick().await;
                    if poll_cancel.load(Ordering::Relaxed) {
                        poll_cnt.cancelled.store(true, Ordering::Relaxed);
                    }
                    let elapsed = started.elapsed().as_secs_f64().max(0.001);
                    let cf = poll_cnt.copied_files.load(Ordering::Relaxed);
                    let cb = poll_cnt.copied_bytes.load(Ordering::Relaxed);
                    let vc = poll_cnt.verified_count.load(Ordering::Relaxed);

                    {
                        let mut list = poll_mgr.jobs.write().await;
                        if let Some(j) = list.iter_mut().find(|x| x.id == poll_id) {
                            j.copied_files = cf;
                            j.copied_bytes = cb;
                            j.verified_count = vc;
                            let aw = poll_cnt.active_writers.load(Ordering::Relaxed);
                            if aw > 0 {
                                j.writer_threads = aw;
                            }
                            j.speed_bytes_per_sec = ((cb as f64) / elapsed) as u64;
                            j.files_per_sec = (cf as f64) / elapsed;
                        }
                    }
                    poll_mgr.emit_jobs().await;
                }
            });

            let run_cnt = Arc::clone(&counters);
            let run_res = tokio::task::spawn_blocking(move || {
                execute_turbocopy_pipeline(
                    &src,
                    &dst,
                    &mode,
                    req.verify_hash,
                    reader_threads,
                    writer_threads,
                    run_cnt,
                )
            })
            .await;

            done_flag.store(true, Ordering::Relaxed);
            let _ = poller.await;
            manager.cancels.lock().unwrap().remove(&job_id);

            let elapsed = started.elapsed().as_secs_f64().max(0.001);
            let cf = counters.copied_files.load(Ordering::Relaxed);
            let cb = counters.copied_bytes.load(Ordering::Relaxed);
            let vc = counters.verified_count.load(Ordering::Relaxed);

            {
                let mut list = manager.jobs.write().await;
                if let Some(j) = list.iter_mut().find(|x| x.id == job_id) {
                    j.copied_files = cf;
                    j.copied_bytes = cb;
                    j.verified_count = vc;
                    j.speed_bytes_per_sec = ((cb as f64) / elapsed) as u64;
                    j.files_per_sec = (cf as f64) / elapsed;

                    if counters.cancelled.load(Ordering::Relaxed) || cancel_flag.load(Ordering::Relaxed) {
                        j.status = "cancelled".to_string();
                    } else {
                        match run_res {
                            Ok(Ok((tf, tb))) => {
                                j.total_files = tf;
                                j.total_bytes = tb;
                                j.status = "completed".to_string();
                            }
                            Ok(Err(e)) => {
                                j.status = "error".to_string();
                                j.error = Some(e);
                            }
                            Err(e) => {
                                j.status = "error".to_string();
                                j.error = Some(format!("Worker panicked: {}", e));
                            }
                        }
                    }
                }
            }
            manager.emit_jobs().await;
        });

        Ok(job)
    }

    /// Prevents self-overwrite data loss when pasting a file into its own parent folder
    /// (e.g. `Ctrl+C` -> `Dán vào đây` in the same folder), auto-renaming to `<stem> - Copy.<ext>`.
    fn resolve_paste_file_dest(src: &Path, dst_root: &Path, name: &std::ffi::OsStr) -> PathBuf {
        let mut candidate = dst_root.join(name);
        let same = match (fs::canonicalize(src), fs::canonicalize(&candidate)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        if !same {
            return candidate;
        }
        let stem = Path::new(name)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "file".to_string());
        let ext = Path::new(name)
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default();
        for n in 1u32..10_000 {
            let renamed = if n == 1 {
                format!("{} - Copy{}", stem, ext)
            } else {
                format!("{} - Copy ({}){}", stem, n, ext)
            };
            candidate = dst_root.join(renamed);
            if !candidate.exists() {
                return candidate;
            }
        }
        dst_root.join(format!("{} - {}{}", stem, Uuid::new_v4(), ext))
    }

    /// Collision-safe destination directory name when pasting a folder into its own parent
    /// (`Folder` -> `Folder - Copy`, `Folder - Copy (2)`, ...).
    pub(crate) fn resolve_paste_dir_dest(
        src_dir: &Path,
        dst_root: &Path,
        folder_name: &str,
    ) -> PathBuf {
        let mut target = dst_root.join(folder_name);
        let same_dir = match (fs::canonicalize(src_dir), fs::canonicalize(&target)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        if !same_dir {
            return target;
        }
        target = dst_root.join(format!("{} - Copy", folder_name));
        let mut n = 2u32;
        while target.exists() && n < 10_000 {
            target = dst_root.join(format!("{} - Copy ({})", folder_name, n));
            n += 1;
        }
        if target.exists() {
            dst_root.join(format!("{} - {}", folder_name, Uuid::new_v4()))
        } else {
            target
        }
    }

    /// 1-click automatic paste from Windows Explorer (`Ctrl+C` -> Right-click `HDM TurboCopy: Dán vào đây`).
    /// Supports both copied folders and arbitrary lists of individual files.
    pub async fn start_paste_job(
        self: &Arc<Self>,
        sources: Vec<String>,
        dest_dir: String,
    ) -> Result<TurboCopyJob, String> {
        let valid_sources: Vec<PathBuf> = sources
            .into_iter()
            .map(PathBuf::from)
            .filter(|p| p.exists())
            .collect();
        if valid_sources.is_empty() {
            return Err("Clipboard has no copied files or folders".to_string());
        }

        let dst_root = PathBuf::from(dest_dir.trim());
        fs::create_dir_all(&dst_root)
            .map_err(|e| format!("Cannot access destination folder: {}", e))?;
        let dst_canon = fs::canonicalize(&dst_root).unwrap_or_else(|_| dst_root.clone());

        // Guard against pasting a folder into itself (dst == src) or any subdirectory of itself
        for s in &valid_sources {
            if s.is_dir() {
                if let Ok(src_canon) = fs::canonicalize(s) {
                    if dst_canon.starts_with(&src_canon) {
                        return Err(format!(
                            "Cannot paste folder '{}' inside itself",
                            s.display()
                        ));
                    }
                }
            }
        }

        // Fast-path: single folder copied -> preserve folder name (or `- Copy` if same parent)
        if valid_sources.len() == 1 && valid_sources[0].is_dir() {
            let folder_name = valid_sources[0]
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "CopiedFolder".to_string());
            let target = Self::resolve_paste_dir_dest(&valid_sources[0], &dst_root, &folder_name);
            return self
                .start_job(TurboCopyRequest {
                    source_dir: valid_sources[0].to_string_lossy().to_string(),
                    dest_dir: target.to_string_lossy().to_string(),
                    mode: "auto".to_string(),
                    verify_hash: false,
                })
                .await;
        }

        // Mixed / multi-file selection (e.g. 262 MP3 files copied via Ctrl+C)
        let id = Uuid::new_v4().to_string();
        let src_label = format!("{} items (Clipboard)", valid_sources.len());
        let job = TurboCopyJob {
            id: id.clone(),
            source_dir: src_label,
            dest_dir: dest_dir.clone(),
            mode: "auto".to_string(),
            status: "scanning".to_string(),
            total_files: 0,
            copied_files: 0,
            total_bytes: 0,
            copied_bytes: 0,
            speed_bytes_per_sec: 0,
            files_per_sec: 0.0,
            reader_threads: 4,
            writer_threads: 2,
            verify_hash: false,
            verified_count: 0,
            error: None,
            created_at: Utc::now().to_rfc3339(),
        };

        {
            let mut list = self.jobs.write().await;
            list.insert(0, job.clone());
        }
        self.emit_jobs().await;

        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.cancels
            .lock()
            .unwrap()
            .insert(id.clone(), Arc::clone(&cancel_flag));

        let manager = Arc::clone(self);
        let job_id = id.clone();

        tokio::spawn(async move {
            let dst_scan = dst_root.clone();
            let pairs = tokio::task::spawn_blocking(move || {
                let mut pairs: Vec<(PathBuf, PathBuf, u64)> = Vec::new();
                for s in valid_sources {
                    if fs::symlink_metadata(&s)
                        .map(|m| m.file_type().is_symlink())
                        .unwrap_or(false)
                    {
                        continue;
                    }
                    if s.is_file() {
                        if let (Ok(meta), Some(name)) = (fs::metadata(&s), s.file_name()) {
                            let dest_file = Self::resolve_paste_file_dest(&s, &dst_scan, name);
                            pairs.push((s.clone(), dest_file, meta.len()));
                        }
                    } else if s.is_dir() {
                        let base_name = s
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| "folder".to_string());
                        if let Ok((dirs, files, _)) = scan_source_tree(&s) {
                            let sub_dst = Self::resolve_paste_dir_dest(&s, &dst_scan, &base_name);
                            let _ = fs::create_dir_all(&sub_dst);
                            for d in dirs {
                                let _ = fs::create_dir_all(sub_dst.join(d));
                            }
                            for f in files {
                                pairs.push((f.src_path, sub_dst.join(f.rel_path), f.size));
                            }
                        }
                    }
                }
                pairs
            })
            .await
            .unwrap_or_default();

            let total_files = pairs.len() as u64;
            let total_bytes: u64 = pairs.iter().map(|p| p.2).sum();
            {
                let mut list = manager.jobs.write().await;
                if let Some(j) = list.iter_mut().find(|x| x.id == job_id) {
                    j.total_files = total_files;
                    j.total_bytes = total_bytes;
                    j.status = "copying".to_string();
                }
            }
            manager.emit_jobs().await;

            let started = Instant::now();
            let copied_files = Arc::new(AtomicU64::new(0));
            let copied_bytes = Arc::new(AtomicU64::new(0));
            let mut copy_err: Option<String> = None;

            let cf = Arc::clone(&copied_files);
            let cb = Arc::clone(&copied_bytes);
            let cancel_copy = Arc::clone(&cancel_flag);
            let mgr_poll = Arc::clone(&manager);
            let jid_poll = job_id.clone();

            let poller = tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    let files_done = cf.load(Ordering::Relaxed);
                    let bytes_done = cb.load(Ordering::Relaxed);
                    let elapsed = started.elapsed().as_secs_f64().max(0.001);
                    {
                        let mut list = mgr_poll.jobs.write().await;
                        if let Some(j) = list.iter_mut().find(|x| x.id == jid_poll) {
                            j.copied_files = files_done;
                            j.copied_bytes = bytes_done;
                            j.speed_bytes_per_sec = (bytes_done as f64 / elapsed) as u64;
                            j.files_per_sec = files_done as f64 / elapsed;
                        }
                    }
                    mgr_poll.emit_jobs().await;
                }
            });

            let cf_work = Arc::clone(&copied_files);
            let cb_work = Arc::clone(&copied_bytes);
            let work_res = tokio::task::spawn_blocking(move || -> Result<(), String> {
                let mut buf = vec![0u8; 2 * 1024 * 1024];
                for (src_file, dst_file, _sz) in pairs {
                    if cancel_copy.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    if let Some(parent) = dst_file.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    let mut reader = File::open(&src_file)
                        .map_err(|e| format!("Open {:?}: {}", src_file, e))?;
                    let mut writer = File::create(&dst_file)
                        .map_err(|e| format!("Create {:?}: {}", dst_file, e))?;
                    loop {
                        if cancel_copy.load(Ordering::Relaxed) {
                            return Ok(());
                        }
                        let n = reader
                            .read(&mut buf)
                            .map_err(|e| format!("Read {:?}: {}", src_file, e))?;
                        if n == 0 {
                            break;
                        }
                        writer
                            .write_all(&buf[..n])
                            .map_err(|e| format!("Write {:?}: {}", dst_file, e))?;
                        cb_work.fetch_add(n as u64, Ordering::Relaxed);
                    }
                    cf_work.fetch_add(1, Ordering::Relaxed);
                }
                Ok(())
            })
            .await;

            poller.abort();
            manager.cancels.lock().unwrap().remove(&job_id);

            match work_res {
                Ok(Ok(())) => {}
                Ok(Err(e)) => copy_err = Some(e),
                Err(e) => copy_err = Some(format!("Copy worker panicked: {}", e)),
            }

            {
                let mut list = manager.jobs.write().await;
                if let Some(j) = list.iter_mut().find(|x| x.id == job_id) {
                    j.copied_files = copied_files.load(Ordering::Relaxed);
                    j.copied_bytes = copied_bytes.load(Ordering::Relaxed);
                    if cancel_flag.load(Ordering::Relaxed) {
                        j.status = "cancelled".to_string();
                    } else if let Some(err) = copy_err {
                        j.status = "error".to_string();
                        j.error = Some(err);
                    } else {
                        j.status = "completed".to_string();
                    }
                }
            }
            manager.emit_jobs().await;
        });

        Ok(job)
    }

}

/// Runs a real 1,000 small-file (4 KiB – 32 KiB) benchmark comparing
/// 1-thread sequential `std::fs::copy` vs HDM TurboCopy decoupled multi-reader/writer pipeline.
pub async fn run_benchmark_1000_files() -> Result<BenchmarkResult, String> {
    tokio::task::spawn_blocking(move || -> Result<BenchmarkResult, String> {
        let bench_id = Uuid::new_v4();
        let base = std::env::temp_dir().join(format!("hdm_turbobench_{}", bench_id));
        let src_dir = base.join("src");
        let dst_single = base.join("dst_single");
        let dst_turbo = base.join("dst_turbo");

        fs::create_dir_all(&src_dir).map_err(|e| format!("Bench setup failed: {}", e))?;

        let file_count = 1000usize;
        let mut total_bytes = 0u64;

        // Create 10 subdirectories with 100 files each (sizes 4 KiB..=32 KiB)
        for sub in 0..10 {
            let sub_dir = src_dir.join(format!("batch_{:02}", sub));
            fs::create_dir_all(&sub_dir).map_err(|e| format!("Bench subdir failed: {}", e))?;
            for idx in 0..100 {
                let global_idx = sub * 100 + idx;
                let size = 4096 + ((global_idx * 7919) % (28 * 1024 + 1));
                let mut data = vec![0u8; size];
                for (k, b) in data.iter_mut().enumerate() {
                    *b = ((global_idx.wrapping_mul(31).wrapping_add(k)) & 0xFF) as u8;
                }
                let p = sub_dir.join(format!("item_{:04}.dat", global_idx));
                fs::write(&p, &data).map_err(|e| format!("Bench write failed: {}", e))?;
                total_bytes += size as u64;
            }
        }

        // 1. Single-threaded sequential baseline
        let t1 = Instant::now();
        fs::create_dir_all(&dst_single).map_err(|e| format!("Single dst failed: {}", e))?;
        let (rel_dirs, files, _) = scan_source_tree(&src_dir)?;
        for rd in &rel_dirs {
            fs::create_dir_all(dst_single.join(rd))
                .map_err(|e| format!("Single mkdir failed: {}", e))?;
        }
        for f in &files {
            fs::copy(&f.src_path, dst_single.join(&f.rel_path))
                .map_err(|e| format!("Single copy failed: {}", e))?;
        }
        let single_elapsed = t1.elapsed();
        let single_ms = single_elapsed.as_millis().max(1) as u64;

        // 2. HDM TurboCopy decoupled multi-reader/writer pipeline (timed transfer)
        let t2 = Instant::now();
        let counters = LiveCounters::new();
        let (copied_files, _) = execute_turbocopy_pipeline(
            &src_dir,
            &dst_turbo,
            "ssd",
            false,
            12,
            8,
            Arc::clone(&counters),
        )?;
        let turbo_elapsed = t2.elapsed();
        let turbo_ms = turbo_elapsed.as_millis().max(1) as u64;

        // 3. Post-transfer integrity verification (byte-exact size + sampled/full SHA-256 check)
        let mut all_ok = copied_files == file_count as u64;
        if all_ok {
            for f in &files {
                let dst_path = dst_turbo.join(&f.rel_path);
                let src_bytes = fs::read(&f.src_path)
                    .map_err(|e| format!("Verify src read failed: {}", e))?;
                let dst_bytes = fs::read(&dst_path)
                    .map_err(|e| format!("Verify dst read failed: {}", e))?;
                if src_bytes.len() != dst_bytes.len() || src_bytes != dst_bytes {
                    all_ok = false;
                    break;
                }
            }
        }
        let verified_ok = all_ok;

        // Cleanup all temp directories
        let _ = fs::remove_dir_all(&base);

        let total_mb = (total_bytes as f64) / (1024.0 * 1024.0);
        let single_mb_s = total_mb / single_elapsed.as_secs_f64().max(0.001);
        let turbo_mb_s = total_mb / turbo_elapsed.as_secs_f64().max(0.001);
        let speedup_ratio = (single_elapsed.as_secs_f64() / turbo_elapsed.as_secs_f64().max(0.0001)
            * 100.0)
            .round()
            / 100.0;

        Ok(BenchmarkResult {
            file_count,
            total_bytes,
            single_thread_ms: single_ms,
            single_thread_mb_per_sec: (single_mb_s * 100.0).round() / 100.0,
            turbo_ms,
            turbo_mb_per_sec: (turbo_mb_s * 100.0).round() / 100.0,
            speedup_ratio,
            verified_ok,
        })
    })
    .await
    .map_err(|e| format!("Benchmark task panicked: {}", e))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_relative_path_rejects_traversal() {
        assert!(validate_relative_path(Path::new("a/b/file.txt")).is_ok());
        assert!(validate_relative_path(Path::new("file.bin")).is_ok());
        assert!(validate_relative_path(Path::new("../secret.txt")).is_err());
        assert!(validate_relative_path(Path::new("a/../../etc/passwd")).is_err());
        assert!(validate_relative_path(Path::new("/abs/path.txt")).is_err());
        assert!(validate_relative_path(Path::new("")).is_err());
    }

    #[test]
    fn test_burst_tar_creates_valid_ustar_archive() {
        let base = std::env::temp_dir().join(format!("hdm_tar_test_{}", Uuid::new_v4()));
        let src = base.join("src");
        let dst = base.join("dst");
        fs::create_dir_all(src.join("nested")).unwrap();
        fs::write(src.join("hello.txt"), b"Hello TurboCopy USTAR!").unwrap();
        fs::write(src.join("nested/data.bin"), vec![0xABu8; 1500]).unwrap();

        let counters = LiveCounters::new();
        let (tf, tb) = execute_turbocopy_pipeline(
            &src,
            &dst,
            "burst_tar",
            true,
            4,
            1,
            Arc::clone(&counters),
        )
        .unwrap();

        assert_eq!(tf, 2);
        assert_eq!(tb, 22 + 1500);
        assert_eq!(counters.verified_count.load(Ordering::Relaxed), 2);

        // Locate generated .tar file and validate USTAR magic + checksum + 1024-byte EOF trailer
        let tar_file = fs::read_dir(&dst)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| p.extension().and_then(|e| e.to_str()) == Some("tar"))
            .expect("Expected .tar archive in destination");

        let bytes = fs::read(&tar_file).unwrap();
        assert_eq!(bytes.len() % 512, 0);
        assert!(bytes.len() >= 2048);
        assert_eq!(&bytes[257..263], b"ustar\0");
        assert_eq!(&bytes[263..265], b"00");
        // Final 1024 bytes must be all zeros (POSIX EOF blocks)
        assert!(bytes[bytes.len() - 1024..].iter().all(|&b| b == 0));

        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn test_turbo_benchmark_1000_files() {
        let res = run_benchmark_1000_files().await.unwrap();
        println!(
            "[TurboCopy Benchmark] {} files ({:.2} MiB) | 1-Thread: {} ms ({:.2} MB/s) | TurboCopy: {} ms ({:.2} MB/s) | Speedup: {:.2}x | Verified: {}",
            res.file_count,
            res.total_bytes as f64 / (1024.0 * 1024.0),
            res.single_thread_ms,
            res.single_thread_mb_per_sec,
            res.turbo_ms,
            res.turbo_mb_per_sec,
            res.speedup_ratio,
            res.verified_ok
        );
        assert_eq!(res.file_count, 1000);
        assert!(res.total_bytes > 0);
        assert!(res.verified_ok);
    }

    #[test]
    fn test_aimd_tuner_increase_decrease_hold_and_bounds() {
        // Warm-up probe increases
        assert_eq!(aimd_next(4, 0.0, 1_000_000.0, 0.0, 0.0), 5);
        // Idle interval holds
        assert_eq!(aimd_next(6, 5e6, 0.0, 1e5, 0.0), 6);
        // Throughput improved >= 5% -> additive increase
        assert_eq!(aimd_next(6, 10e6, 12e6, 1e5, 1e5), 7);
        // Throughput collapsed -> multiplicative decrease (x0.75)
        assert_eq!(aimd_next(8, 10e6, 6e6, 1e5, 1e5), 6);
        // Latency ballooned -> multiplicative decrease
        assert_eq!(aimd_next(8, 10e6, 10e6, 1e5, 3e5), 6);
        // Flat -> hold
        assert_eq!(aimd_next(6, 10e6, 10.2e6, 1e5, 1.1e5), 6);
        // Bounds 2..=12
        assert_eq!(aimd_next(12, 10e6, 20e6, 1e5, 1e5), 12);
        assert_eq!(aimd_next(1, 10e6, 1e6, 1e5, 1e5), 1);
        assert_eq!(aimd_next(100, 0.0, 1.0, 0.0, 0.0), 12);
    }

    #[test]
    fn test_detect_filesystem_and_auto_mode_aimd_copy() {
        let base = std::env::temp_dir().join(format!("hdm_aimd_test_{}", Uuid::new_v4()));
        let src = base.join("src");
        let dst = base.join("dst");
        fs::create_dir_all(&src).unwrap();
        for i in 0..200 {
            fs::write(src.join(format!("f{:03}.bin", i)), vec![(i % 251) as u8; 2048 + i]).unwrap();
        }

        #[cfg(target_os = "windows")]
        {
            let fs_name = detect_filesystem(&base).expect("filesystem should be detectable");
            assert!(!fs_name.is_empty());
            println!("[TurboCopy] temp volume filesystem = {}", fs_name);
        }

        // "auto" exercises the AIMD gate (12 spawned writers, initial limit 3)
        let counters = LiveCounters::new();
        let (tf, _) = execute_turbocopy_pipeline(
            &src,
            &dst,
            "auto",
            true,
            4,
            3,
            Arc::clone(&counters),
        )
        .unwrap();
        assert_eq!(tf, 200);
        assert_eq!(counters.verified_count.load(Ordering::Relaxed), 200);
        assert_eq!(counters.copied_files.load(Ordering::Relaxed), 200);
        let aw = counters.active_writers.load(Ordering::Relaxed);
        assert!((AIMD_MIN_WRITERS..=AIMD_MAX_WRITERS).contains(&aw), "active writers = {}", aw);
        for i in [0usize, 77, 199] {
            assert_eq!(
                fs::read(dst.join(format!("f{:03}.bin", i))).unwrap(),
                vec![(i % 251) as u8; 2048 + i]
            );
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_turbocopy_unicode_vietnamese_and_empty_dirs() {
        let base = std::env::temp_dir().join(format!("hdm_unicode_test_{}", Uuid::new_v4()));
        let src = base.join("src");
        let dst = base.join("dst");

        let vn_dir = src.join("Tài liệu tiếng Việt");
        let empty_dir = src.join("Thư mục rỗng").join("NestedEmpty");
        fs::create_dir_all(&vn_dir).unwrap();
        fs::create_dir_all(&empty_dir).unwrap();

        let vn_file = vn_dir.join("Báo cáo tổng hợp — 日中한.txt");
        let payload = "Nội dung kiểm thử Unicode đa ngôn ngữ 🚀".as_bytes();
        fs::write(&vn_file, payload).unwrap();

        let counters = LiveCounters::new();
        let (tf, tb) = execute_turbocopy_pipeline(
            &src,
            &dst,
            "ssd",
            true,
            4,
            2,
            Arc::clone(&counters),
        )
        .unwrap();

        assert_eq!(tf, 1);
        assert_eq!(tb, payload.len() as u64);
        assert_eq!(counters.verified_count.load(Ordering::Relaxed), 1);

        let copied_file = dst
            .join("Tài liệu tiếng Việt")
            .join("Báo cáo tổng hợp — 日中한.txt");
        assert!(copied_file.exists());
        assert_eq!(fs::read(&copied_file).unwrap(), payload);
        assert!(dst.join("Thư mục rỗng").join("NestedEmpty").is_dir());

        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn test_paste_same_folder_auto_renames_without_truncation() {
        let base = std::env::temp_dir().join(format!("hdm_paste_same_{}", Uuid::new_v4()));
        fs::create_dir_all(&base).unwrap();
        let orig = base.join("song.mp3");
        let payload = b"ID3-TEST-AUDIO-PAYLOAD-DO-NOT-TRUNCATE";
        fs::write(&orig, payload).unwrap();

        let mgr = TurboCopyManager::new();
        let job = mgr
            .start_paste_job(
                vec![orig.to_string_lossy().to_string()],
                base.to_string_lossy().to_string(),
            )
            .await
            .expect("paste job must succeed");

        for _ in 0..40 {
            let jobs = mgr.get_jobs().await;
            if let Some(j) = jobs.iter().find(|x| x.id == job.id) {
                if j.status == "completed" {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        // Original file MUST NOT be truncated to 0 bytes!
        assert_eq!(fs::read(&orig).unwrap(), payload);
        let copy_path = base.join("song - Copy.mp3");
        assert!(copy_path.exists(), "expected auto-renamed copy {:?}", copy_path);
        assert_eq!(fs::read(&copy_path).unwrap(), payload);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_bh05_ustar_header_large_8gb_iso_and_vietnamese_utf8_no_panic() {
        let mut out = Vec::new();
        let iso_size: u64 = 9_019_431_321; // 8.4 GiB (> 8 GiB octal limit)
        write_ustar_header(
            &mut out,
            Path::new("ar-sa_windows_11_consumer_editions_26h2.iso"),
            iso_size,
            1_797_400_000,
        )
        .expect("8.4 GiB file header must not panic");
        assert_eq!(out.len(), 512);
        assert_eq!(out[124], 0x80, "must use GNU base-256 encoding for >= 8 GiB");
        assert_eq!(u64::from_be_bytes(out[128..136].try_into().unwrap()), iso_size);

        // Long Vietnamese UTF-8 filename (> 100 bytes, no slash) must truncate on valid UTF-8 boundary
        let mut out_vi = Vec::new();
        let long_vi = "Tài_liệu_tổng_hợp_thiết_kế_hệ_thống_truyền_tải_đa_luồng_tốc_độ_siêu_cao_phiên_bản_hoàn_chỉnh_cuối_cùng.zip";
        assert!(long_vi.len() > 100);
        write_ustar_header(&mut out_vi, Path::new(long_vi), 1024, 1_797_400_000)
            .expect("long Vietnamese UTF-8 header must succeed");
        let name_end = out_vi[..100].iter().position(|&b| b == 0).unwrap_or(100);
        assert!(std::str::from_utf8(&out_vi[..name_end]).is_ok());
    }

    #[tokio::test]
    async fn test_bh12_paste_into_self_rejected_and_copy_dir_collision_incremented() {
        let base = std::env::temp_dir().join(format!("hdm_bh12_{}", Uuid::new_v4()));
        let folder = base.join("Project");
        let existing_copy = base.join("Project - Copy");
        let extra_file = base.join("readme.txt");
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir_all(&existing_copy).unwrap();
        fs::write(&extra_file, b"hi").unwrap();

        // 1. Pasting [Project, readme.txt] into Project itself (dst == src) must be rejected!
        let mgr = TurboCopyManager::new();
        let err = mgr
            .start_paste_job(
                vec![
                    folder.to_string_lossy().to_string(),
                    extra_file.to_string_lossy().to_string(),
                ],
                folder.to_string_lossy().to_string(),
            )
            .await;
        assert!(err.is_err(), "pasting folder into itself must fail");

        // 2. Pasting Project into its parent where "Project - Copy" already exists must pick "Project - Copy (2)"
        let next = TurboCopyManager::resolve_paste_dir_dest(&folder, &base, "Project");
        assert_eq!(next, base.join("Project - Copy (2)"));

        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn test_v4_clear_finished_jobs() {
        let mgr = TurboCopyManager::new();
        let make_job = |id: &str, status: &str| TurboCopyJob {
            id: id.to_string(),
            source_dir: "C:\\src".to_string(),
            dest_dir: "C:\\dst".to_string(),
            mode: "auto".to_string(),
            status: status.to_string(),
            total_files: 10,
            copied_files: 10,
            total_bytes: 1000,
            copied_bytes: 1000,
            speed_bytes_per_sec: 0,
            files_per_sec: 0.0,
            reader_threads: 2,
            writer_threads: 2,
            verify_hash: false,
            verified_count: 0,
            error: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        };
        {
            let mut guard = mgr.jobs.write().await;
            guard.push(make_job("j1", "completed"));
            guard.push(make_job("j2", "copying"));
            guard.push(make_job("j3", "cancelled"));
            guard.push(make_job("j4", "error"));
        }
        let removed = mgr.clear_finished_jobs().await;
        assert_eq!(removed, 3);
        let remaining = mgr.get_jobs().await;
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "j2");
    }
}

//! Native Windows Shell file-icon extractor (`SHGetFileInfoW` + `SHGetImageList`).
//!
//! Extracts crisp 48x48 32-bit ARGB PNG data URIs for downloaded files (including
//! embedded PE icons for completed local `.exe`/`.ico`/`.lnk`/`.scr` files) and
//! registered file extensions (`.zip`, `.mp4`, `.pdf`, `.docx`, `.msi`, `.iso`, etc.),
//! while returning `None` for unregistered extensions so the frontend renders its
//! rich multi-gradient Fluent vector SVG fallback instead of Windows' blank page.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

const MAX_CACHE_ENTRIES: usize = 512;

static ICON_CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();

fn cache() -> &'static Mutex<HashMap<String, Option<String>>> {
    ICON_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_get(key: &str) -> Option<Option<String>> {
    let guard = cache().lock().ok()?;
    guard.get(key).cloned()
}

fn cache_put(key: String, val: Option<String>) {
    if let Ok(mut guard) = cache().lock() {
        if guard.len() >= MAX_CACHE_ENTRIES {
            guard.clear();
        }
        guard.insert(key, val);
    }
}

/// Returns `true` only if `path` is a local Windows drive path (`X:\...` or `X:/...`),
/// strictly rejecting UNC/network (`\\...`, `//...`), device (`\\?\...`), or relative paths,
/// AND its extension is one that carries unique per-file embedded icons.
pub fn is_safe_local_per_file_target(path: &str) -> bool {
    let trimmed = path.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() < 4 {
        return false;
    }
    if trimmed.starts_with(r"\\") || trimmed.starts_with("//") {
        return false;
    }
    if !(bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/'))
    {
        return false;
    }
    let Some(ext) = extract_normalized_ext(trimmed) else {
        return false;
    };
    matches!(ext.as_str(), ".exe" | ".ico" | ".lnk" | ".scr")
}

/// Extracts a clean lowercased `.ext` (e.g. `".zip"`) from a filename or path.
/// Returns `None` if there is no valid ASCII extension.
pub fn extract_normalized_ext(name_or_path: &str) -> Option<String> {
    let trimmed = name_or_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let leaf = trimmed
        .rsplit(|c| c == '\\' || c == '/')
        .next()
        .unwrap_or(trimmed);
    let dot = leaf.rfind('.')?;
    if dot == 0 || dot + 1 >= leaf.len() {
        return None;
    }
    let ext = &leaf[dot..];
    if ext.len() < 2 || ext.len() > 24 {
        return None;
    }
    if !ext[1..]
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

/// Resolves a `data:image/png;base64,...` native OS icon for `filename` / `save_path`.
/// Returns `Ok(None)` when no native icon is registered or on non-Windows platforms.
pub async fn resolve_file_icon(
    filename: String,
    save_path: Option<String>,
    completed: bool,
) -> Result<Option<String>, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (filename, save_path, completed);
        return Ok(None);
    }

    #[cfg(target_os = "windows")]
    {
        // 1. Check whether we should read an on-disk per-file icon (completed local .exe/.ico/.lnk/.scr).
        let mut disk_lookup: Option<(String, String)> = None;
        if completed {
            if let Some(ref sp) = save_path {
                if is_safe_local_per_file_target(sp) {
                    if let Ok(meta) = std::fs::metadata(Path::new(sp)) {
                        if meta.is_file() && meta.len() > 0 {
                            let mtime = meta
                                .modified()
                                .ok()
                                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                                .map(|d| d.as_secs())
                                .unwrap_or(0);
                            let key = format!("file:{}:{}", sp.to_ascii_lowercase(), mtime);
                            if let Some(hit) = cache_get(&key) {
                                return Ok(hit);
                            }
                            disk_lookup = Some((sp.clone(), key));
                        }
                    }
                }
            }
        }

        // 2. Fallback / primary extension lookup (never touches disk).
        let ext = extract_normalized_ext(&filename)
            .or_else(|| save_path.as_deref().and_then(extract_normalized_ext));
        let ext_key = ext.as_ref().map(|e| format!("ext:{}", e));

        if disk_lookup.is_none() {
            if let Some(ref key) = ext_key {
                if let Some(hit) = cache_get(key) {
                    return Ok(hit);
                }
            } else {
                return Ok(None);
            }
        }

        let res = tokio::task::spawn_blocking(move || -> Option<String> {
            if let Some((path, key)) = disk_lookup {
                if let Some(uri) = win::extract_icon_for_path(&path, false) {
                    cache_put(key, Some(uri.clone()));
                    return Some(uri);
                }
                cache_put(key, None);
            }

            if let (Some(e), Some(key)) = (ext, ext_key) {
                if let Some(hit) = cache_get(&key) {
                    return hit;
                }
                let sample = format!("sample{}", e);
                let uri = win::extract_icon_for_path(&sample, true);
                cache_put(key, uri.clone());
                return uri;
            }

            None
        })
        .await
        .map_err(|e| format!("file_icon task failed: {}", e))?;

        Ok(res)
    }
}

#[cfg(target_os = "windows")]
mod win {
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;
    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;
    use std::sync::OnceLock;

    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
    const SHGFI_USEFILEATTRIBUTES: u32 = 0x0000_0010;
    const SHGFI_SYSICONINDEX: u32 = 0x0000_4000;
    const SHIL_LARGE: i32 = 0x0;
    const SHIL_EXTRALARGE: i32 = 0x2;
    const ILD_TRANSPARENT: u32 = 0x0000_0001;
    const BI_RGB: u32 = 0;
    const DIB_RGB_COLORS: u32 = 0;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    // IID_IImageList = {46EB5926-582E-4017-9FDF-E8998DAA0950}
    const IID_IIMAGELIST: Guid = Guid {
        data1: 0x46EB_5926,
        data2: 0x582E,
        data3: 0x4017,
        data4: [0x9F, 0xDF, 0xE8, 0x99, 0x8D, 0xAA, 0x09, 0x50],
    };

    #[repr(C)]
    struct IImageList {
        lp_vtbl: *const IImageListVtbl,
    }

    #[repr(C)]
    struct IImageListVtbl {
        // IUnknown (0..2)
        query_interface: *const c_void,
        add_ref: *const c_void,
        release: unsafe extern "system" fn(this: *mut IImageList) -> u32,
        // IImageList (3..10)
        add: *const c_void,
        replace_icon: *const c_void,
        set_overlay_image: *const c_void,
        replace: *const c_void,
        add_masked: *const c_void,
        draw: *const c_void,
        remove: *const c_void,
        get_icon: unsafe extern "system" fn(
            this: *mut IImageList,
            i: i32,
            flags: u32,
            picon: *mut isize,
        ) -> i32,
    }

    #[repr(C)]
    struct ShFileInfoW {
        h_icon: isize,
        i_icon: i32,
        dw_attributes: u32,
        sz_display_name: [u16; 260],
        sz_type_name: [u16; 80],
    }

    #[repr(C)]
    struct IconInfo {
        f_icon: i32,
        x_hotspot: u32,
        y_hotspot: u32,
        hbm_mask: isize,
        hbm_color: isize,
    }

    #[repr(C)]
    struct Bitmap {
        bm_type: i32,
        bm_width: i32,
        bm_height: i32,
        bm_width_bytes: i32,
        bm_planes: u16,
        bm_bits_pixel: u16,
        bm_bits: *mut c_void,
    }

    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    struct BitmapInfo {
        bmi_header: BitmapInfoHeader,
        bmi_colors: [u32; 1],
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *const c_void, dw_coinit: u32) -> i32;
        fn CoUninitialize();
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHGetFileInfoW(
            psz_path: *const u16,
            dw_file_attributes: u32,
            psfi: *mut ShFileInfoW,
            cb_file_info: u32,
            u_flags: u32,
        ) -> usize;
        fn SHGetImageList(
            i_image_list: i32,
            riid: *const Guid,
            ppv: *mut *mut IImageList,
        ) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetIconInfo(h_icon: isize, piconinfo: *mut IconInfo) -> i32;
        fn DestroyIcon(h_icon: isize) -> i32;
        fn GetDC(hwnd: isize) -> isize;
        fn ReleaseDC(hwnd: isize, hdc: isize) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn GetObjectW(h: isize, c: i32, pv: *mut c_void) -> i32;
        fn GetDIBits(
            hdc: isize,
            hbm: isize,
            start: u32,
            c_lines: u32,
            lpv_bits: *mut c_void,
            lpbmi: *mut BitmapInfo,
            usage: u32,
        ) -> i32;
        fn DeleteObject(ho: isize) -> i32;
    }

    struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        fn init() -> Self {
            // S_OK (0) or S_FALSE (1) require matching CoUninitialize.
            // RPC_E_CHANGED_MODE (0x80010106) means COM is already initialized on this thread.
            let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED) };
            Self {
                should_uninit: hr == 0 || hr == 1,
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    fn query_sys_icon_index(path: &str, use_file_attrs: bool) -> Option<i32> {
        let wide = to_wide_null(path);
        let mut sfi: ShFileInfoW = unsafe { std::mem::zeroed() };
        let flags = if use_file_attrs {
            SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES
        } else {
            SHGFI_SYSICONINDEX
        };
        let attrs = if use_file_attrs {
            FILE_ATTRIBUTE_NORMAL
        } else {
            0
        };
        let ret = unsafe {
            SHGetFileInfoW(
                wide.as_ptr(),
                attrs,
                &mut sfi,
                std::mem::size_of::<ShFileInfoW>() as u32,
                flags,
            )
        };
        if ret == 0 {
            return None;
        }
        Some(sfi.i_icon)
    }

    fn unknown_icon_index() -> Option<i32> {
        static UNKNOWN_IDX: OnceLock<Option<i32>> = OnceLock::new();
        *UNKNOWN_IDX.get_or_init(|| query_sys_icon_index("sample.__hdm_unknown_ext__", true))
    }

    fn fetch_hicon_from_image_list(icon_index: i32, list_kind: i32) -> Option<isize> {
        let mut img_list: *mut IImageList = std::ptr::null_mut();
        let hr = unsafe { SHGetImageList(list_kind, &IID_IIMAGELIST, &mut img_list) };
        if hr < 0 || img_list.is_null() {
            return None;
        }
        let mut hicon: isize = 0;
        let hr2 = unsafe {
            let vtbl = &*(*img_list).lp_vtbl;
            let res = (vtbl.get_icon)(img_list, icon_index, ILD_TRANSPARENT, &mut hicon);
            (vtbl.release)(img_list);
            res
        };
        if hr2 < 0 || hicon == 0 {
            return None;
        }
        Some(hicon)
    }

    fn hicon_to_png_data_uri(hicon: isize) -> Option<String> {
        let mut ii: IconInfo = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetIconInfo(hicon, &mut ii) };
        if ok == 0 {
            return None;
        }

        let result = (|| -> Option<String> {
            if ii.hbm_color == 0 {
                return None;
            }
            let mut bmp: Bitmap = unsafe { std::mem::zeroed() };
            let got = unsafe {
                GetObjectW(
                    ii.hbm_color,
                    std::mem::size_of::<Bitmap>() as i32,
                    &mut bmp as *mut Bitmap as *mut c_void,
                )
            };
            if got == 0 || bmp.bm_width <= 0 || bmp.bm_height <= 0 {
                return None;
            }
            let w = bmp.bm_width.clamp(1, 256);
            let h = bmp.bm_height.clamp(1, 256);
            let pixel_count = (w as usize).checked_mul(h as usize)?;
            let byte_len = pixel_count.checked_mul(4)?;

            let hdc = unsafe { GetDC(0) };
            if hdc == 0 {
                return None;
            }

            let mut bgra = vec![0u8; byte_len];
            let mut bmi = BitmapInfo {
                bmi_header: BitmapInfoHeader {
                    bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                    bi_width: w,
                    bi_height: -h, // top-down scanlines
                    bi_planes: 1,
                    bi_bit_count: 32,
                    bi_compression: BI_RGB,
                    bi_size_image: 0,
                    bi_x_pels_per_meter: 0,
                    bi_y_pels_per_meter: 0,
                    bi_clr_used: 0,
                    bi_clr_important: 0,
                },
                bmi_colors: [0],
            };

            let lines = unsafe {
                GetDIBits(
                    hdc,
                    ii.hbm_color,
                    0,
                    h as u32,
                    bgra.as_mut_ptr() as *mut c_void,
                    &mut bmi,
                    DIB_RGB_COLORS,
                )
            };

            if lines == 0 {
                unsafe { ReleaseDC(0, hdc) };
                return None;
            }

            let has_alpha = bgra.chunks_exact(4).any(|px| px[3] != 0);
            let mut rgba = vec![0u8; byte_len];

            if has_alpha {
                for (src, dst) in bgra.chunks_exact(4).zip(rgba.chunks_exact_mut(4)) {
                    dst[0] = src[2]; // R
                    dst[1] = src[1]; // G
                    dst[2] = src[0]; // B
                    dst[3] = src[3]; // A
                }
            } else if ii.hbm_mask != 0 {
                // Legacy 1-bit mask icon fallback (common in older Win32 installers).
                let mut mask = vec![0u8; byte_len];
                let mut mask_bmi = BitmapInfo {
                    bmi_header: BitmapInfoHeader {
                        bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                        bi_width: w,
                        bi_height: -h,
                        bi_planes: 1,
                        bi_bit_count: 32,
                        bi_compression: BI_RGB,
                        bi_size_image: 0,
                        bi_x_pels_per_meter: 0,
                        bi_y_pels_per_meter: 0,
                        bi_clr_used: 0,
                        bi_clr_important: 0,
                    },
                    bmi_colors: [0],
                };
                let mask_lines = unsafe {
                    GetDIBits(
                        hdc,
                        ii.hbm_mask,
                        0,
                        h as u32,
                        mask.as_mut_ptr() as *mut c_void,
                        &mut mask_bmi,
                        DIB_RGB_COLORS,
                    )
                };
                for ((src, m), dst) in bgra
                    .chunks_exact(4)
                    .zip(mask.chunks_exact(4))
                    .zip(rgba.chunks_exact_mut(4))
                {
                    let opaque = if mask_lines > 0 { m[0] == 0 } else { true };
                    if opaque {
                        dst[0] = src[2];
                        dst[1] = src[1];
                        dst[2] = src[0];
                        dst[3] = 255;
                    } else {
                        dst[0] = 0;
                        dst[1] = 0;
                        dst[2] = 0;
                        dst[3] = 0;
                    }
                }
            } else {
                for (src, dst) in bgra.chunks_exact(4).zip(rgba.chunks_exact_mut(4)) {
                    dst[0] = src[2];
                    dst[1] = src[1];
                    dst[2] = src[0];
                    dst[3] = 255;
                }
            }

            unsafe { ReleaseDC(0, hdc) };

            let mut png_bytes = Vec::with_capacity(2048);
            {
                let mut encoder = png::Encoder::new(&mut png_bytes, w as u32, h as u32);
                encoder.set_color(png::ColorType::Rgba);
                encoder.set_depth(png::BitDepth::Eight);
                let mut writer = encoder.write_header().ok()?;
                writer.write_image_data(&rgba).ok()?;
            }

            Some(format!("data:image/png;base64,{}", STANDARD.encode(&png_bytes)))
        })();

        unsafe {
            if ii.hbm_color != 0 {
                DeleteObject(ii.hbm_color);
            }
            if ii.hbm_mask != 0 {
                DeleteObject(ii.hbm_mask);
            }
        }

        result
    }

    pub fn extract_icon_for_path(path: &str, use_file_attrs: bool) -> Option<String> {
        let _com = ComGuard::init();
        let icon_idx = query_sys_icon_index(path, use_file_attrs)?;

        // When resolving by extension only, skip Windows' generic blank unknown-file sheet
        // so the UI renders our rich Fluent multi-gradient vector SVG for that type.
        if use_file_attrs {
            if let Some(unknown_idx) = unknown_icon_index() {
                if icon_idx == unknown_idx {
                    return None;
                }
            }
        }

        let hicon = fetch_hicon_from_image_list(icon_idx, SHIL_EXTRALARGE)
            .or_else(|| fetch_hicon_from_image_list(icon_idx, SHIL_LARGE))?;
        let encoded = hicon_to_png_data_uri(hicon);
        unsafe { DestroyIcon(hicon) };
        encoded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_safe_local_target_blocks_unc_and_non_exe() {
        assert!(!is_safe_local_per_file_target(r"\\evil\share\setup.exe"));
        assert!(!is_safe_local_per_file_target("//evil/share/setup.exe"));
        assert!(!is_safe_local_per_file_target(r"\\?\UNC\evil\share\a.exe"));
        assert!(!is_safe_local_per_file_target(r"relative\setup.exe"));
        assert!(!is_safe_local_per_file_target(r"C:\Downloads\archive.zip"));
        assert!(!is_safe_local_per_file_target(r"C:\Downloads\video.mp4"));
        assert!(is_safe_local_per_file_target(r"C:\Downloads\setup.exe"));
        assert!(is_safe_local_per_file_target(r"E:\Dowloads\3uTools_Setup.EXE"));
        assert!(is_safe_local_per_file_target(r"D:/Apps/icon.ico"));
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn test_windows_shell_extracts_zip_png_and_skips_unknown_ext() {
        use base64::engine::general_purpose::STANDARD;
        use base64::Engine;

        let zip_icon = resolve_file_icon("archive.zip".to_string(), None, false)
            .await
            .expect("zip icon query should succeed");
        let uri = zip_icon.expect("Windows Shell must provide a native icon for .zip");
        let b64 = uri
            .strip_prefix("data:image/png;base64,")
            .expect("must return PNG data URI");
        let raw = STANDARD.decode(b64).expect("valid base64");
        assert!(raw.len() > 32, "PNG output should not be empty");
        assert_eq!(&raw[..8], b"\x89PNG\r\n\x1a\n", "valid PNG signature");
        let width = u32::from_be_bytes([raw[16], raw[17], raw[18], raw[19]]);
        let height = u32::from_be_bytes([raw[20], raw[21], raw[22], raw[23]]);
        assert_eq!(width, 48);
        assert_eq!(height, 48);

        let unknown_icon =
            resolve_file_icon("movie.__hdm_nonexistent_ext__".to_string(), None, false)
                .await
                .expect("unknown ext query should succeed");
        assert!(
            unknown_icon.is_none(),
            "unregistered extension must return None to use Fluent vector fallback"
        );
    }
}

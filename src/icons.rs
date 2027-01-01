//! Shell icons: reading, high-quality scaling and compositing into layered-window surfaces.
//!
//! Layered windows take premultiplied BGRA pixels. Everything here stays in that format:
//! the shell icon (straight alpha, or an old-style AND mask when the colour bitmap has no
//! alpha channel) is premultiplied once, resampled with a Lanczos-3 filter and composited
//! directly into the surface buffer. That avoids GDI+ scaling, which bleeds the black RGB
//! of transparent pixels into icon edges, and it fixes old-style icons that carry no alpha
//! channel at all (they used to turn into black squares).

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP,
};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{
    SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_SYSICONINDEX, SHGetFileInfoW, SHGetImageList,
    SHIL_EXTRALARGE, SHIL_JUMBO,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, HICON, ICONINFO, PostMessageW,
};
use windows::core::PCWSTR;

use crate::model::DesktopItem;
use crate::win;

/// A finished icon, ready to composite: premultiplied BGRA pixels at the exact display size,
/// plus a soft drop shadow (an alpha map) that is blitted under the icon.
pub struct IconImage {
    pub size: i32,
    /// Premultiplied BGRA, `size * size * 4` bytes, top-down.
    pub px: Vec<u8>,
    /// Alpha of the soft shadow, `(size + 2 * pad)` square.
    pub shadow: Vec<u8>,
    pub pad: i32,
}

thread_local! {
    static CACHE: RefCell<HashMap<String, HashMap<i32, Rc<IconImage>>>> =
        RefCell::new(HashMap::new());
    /// Last seen `(modified, size)` per desktop item, used to drop stale cached icons.
    static SEEN: RefCell<HashMap<String, (u64, u64)>> = RefCell::new(HashMap::new());
}

/// Drop cached icons for items that are gone or whose file changed on disk. Call after each
/// desktop scan so a changed shortcut or program gets its new icon on the next paint.
pub fn sync_cache(items: &[DesktopItem]) {
    let mut cache = CACHE.with(|c| c.take());
    SEEN.with(|seen| {
        let mut seen = seen.borrow_mut();
        let mut next: HashMap<String, (u64, u64)> = HashMap::with_capacity(items.len());
        for item in items {
            let print = (item.modified, item.size);
            if seen.get(&item.key).is_some_and(|old| *old != print) {
                cache.remove(&item.key);
            }
            next.insert(item.key.clone(), print);
        }
        cache.retain(|key, _| next.contains_key(key));
        *seen = next;
    });
    CACHE.with(|c| *c.borrow_mut() = cache);
}

/// Cached icon for a shell path at `size` pixels square, loading it when it is not in memory
/// yet. Failed lookups are not cached, so a transient shell miss is retried later.
pub fn icon(key: &str, size: i32) -> Option<Rc<IconImage>> {
    if size <= 0 {
        return None;
    }
    CACHE.with(|cache| {
        if let Some(found) = cache
            .borrow()
            .get(key)
            .and_then(|by_size| by_size.get(&size))
        {
            return Some(found.clone());
        }
        let loaded = load_shared(key, size).map(Rc::new);
        if let Some(img) = &loaded {
            cache
                .borrow_mut()
                .entry(key.to_string())
                .or_default()
                .insert(size, img.clone());
        }
        loaded
    })
}

/// Cached icon without loading anything: `None` until the icon is in memory.
pub fn peek(key: &str, size: i32) -> Option<Rc<IconImage>> {
    if size <= 0 {
        return None;
    }
    CACHE.with(|cache| {
        cache
            .borrow()
            .get(key)
            .and_then(|by_size| by_size.get(&size))
            .cloned()
    })
}

// ---------------------------------------------------------------------------------------------
// Shared disk cache and background loading

/// Directory for the on-disk icon cache; `None` keeps icons in memory only.
static CACHE_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
/// `(hwnd, message)` told when the background loader has a batch of icons ready.
static NOTIFY: Mutex<Option<(isize, u32)>> = Mutex::new(None);
/// Keys waiting for the background loader.
static PENDING: Mutex<VecDeque<(String, i32)>> = Mutex::new(VecDeque::new());
/// True while a loader thread runs.
static BUSY: AtomicBool = AtomicBool::new(false);
/// Icons loaded by the loader thread, waiting for the UI thread.
static READY: Mutex<Vec<(String, i32, IconImage)>> = Mutex::new(Vec::new());
/// Number of disk cache writes, used to trigger a rare size check.
static WRITES: AtomicUsize = AtomicUsize::new(0);

/// Use `dir` for the on-disk icon cache, so icons survive between runs.
pub fn set_cache_dir(dir: PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    *CACHE_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(dir);
}

/// Post `msg` to `hwnd` when the background loader has icons ready to collect.
pub fn set_notify(hwnd: isize, msg: u32) {
    *NOTIFY.lock().unwrap_or_else(|e| e.into_inner()) = Some((hwnd, msg));
}

/// Move icons loaded by the background thread into the memory cache; returns the `(key, size)`
/// pairs that became available.
pub fn take_ready() -> Vec<(String, i32)> {
    let batch: Vec<(String, i32, IconImage)> = {
        let mut ready = READY.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *ready)
    };
    let keys: Vec<(String, i32)> = batch.iter().map(|(k, s, _)| (k.clone(), *s)).collect();
    if !batch.is_empty() {
        CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            for (key, size, img) in batch {
                cache.entry(key).or_default().insert(size, Rc::new(img));
            }
        });
    }
    keys
}

/// True while the background loader has finished icons waiting to be collected.
pub fn has_ready() -> bool {
    !READY.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

/// Queue icons for the background loader. Cheap to call repeatedly: keys already queued are
/// skipped, so duplicates collapse.
pub fn prefetch(keys: &[(String, i32)]) {
    if keys.is_empty() {
        return;
    }
    {
        let mut q = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        for k in keys {
            if k.1 > 0 && !q.contains(k) {
                q.push_back(k.clone());
            }
        }
    }
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("rf-icons".to_string())
        .spawn(worker);
}

fn post_notify() {
    let notify = *NOTIFY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((hwnd, msg)) = notify
        && hwnd != 0
    {
        // SAFETY: posting a message to a window handle owned by this process.
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut c_void)), msg, WPARAM(0), LPARAM(0));
        }
    }
}

/// Background loader: read or extract icons one by one, batch them for the UI thread and post
/// a message when a batch is ready.
fn worker() {
    // SAFETY: initialises COM for this worker thread; released again on return.
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let mut since_notify = 0usize;
    loop {
        let next = PENDING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front();
        match next {
            Some((key, size)) => {
                if let Some(img) = load_shared(&key, size) {
                    READY
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push((key, size, img));
                    since_notify += 1;
                    let drained = PENDING.lock().unwrap_or_else(|e| e.into_inner()).is_empty();
                    if since_notify >= 8 || drained {
                        since_notify = 0;
                        post_notify();
                    }
                }
            }
            None => {
                BUSY.store(false, Ordering::SeqCst);
                if PENDING.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
                    break;
                }
                if BUSY.swap(true, Ordering::SeqCst) {
                    break;
                }
            }
        }
    }
    if com.is_ok() {
        // SAFETY: balances the successful CoInitializeEx above.
        unsafe {
            CoUninitialize();
        }
    }
    let drained = PENDING.lock().unwrap_or_else(|e| e.into_inner()).is_empty();
    if drained {
        post_notify();
    }
}

/// Load an icon at `size` for `key`: from the disk cache when possible, otherwise from the
/// shell and then stored on disk. Safe to call from the loader thread.
fn load_shared(key: &str, size: i32) -> Option<IconImage> {
    if size <= 0 {
        return None;
    }
    let path = cache_file(key, size);
    if let Some(p) = &path
        && let Some(img) = read_icon_file(p, size)
    {
        return Some(img);
    }
    // SAFETY: `load_shell_icon` only creates and releases shell/GDI objects owned here.
    let img = unsafe { load_shell_icon(key) }.and_then(|raw| IconImage::from_raw(&raw, size))?;
    if let Some(p) = &path {
        write_icon_file(p, &img);
    }
    Some(img)
}

/// Disk cache path for one icon: a hash of the path, the file's time and size, and the icon
/// size, so a changed file or another icon size gets its own entry.
fn cache_file(key: &str, size: i32) -> Option<PathBuf> {
    let dir = CACHE_DIR
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()?;
    let meta = std::fs::metadata(key).ok();
    let mtime = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let flen = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    feed(b"rustfence-icon-v1\0");
    feed(key.to_lowercase().as_bytes());
    feed(&mtime.to_le_bytes());
    feed(&flen.to_le_bytes());
    feed(&size.to_le_bytes());
    Some(dir.join(format!("{h:016x}_{size}.rfi")))
}

const ICON_MAGIC: &[u8; 4] = b"RFIC";
const ICON_VERSION: u32 = 1;

fn write_icon_file(path: &Path, img: &IconImage) {
    let mut buf = Vec::with_capacity(24 + img.px.len() + img.shadow.len());
    buf.extend_from_slice(ICON_MAGIC);
    buf.extend_from_slice(&ICON_VERSION.to_le_bytes());
    buf.extend_from_slice(&img.size.to_le_bytes());
    buf.extend_from_slice(&img.pad.to_le_bytes());
    buf.extend_from_slice(&(img.px.len() as u32).to_le_bytes());
    buf.extend_from_slice(&(img.shadow.len() as u32).to_le_bytes());
    buf.extend_from_slice(&img.px);
    buf.extend_from_slice(&img.shadow);
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    if std::fs::write(&tmp, &buf).is_ok() {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::rename(&tmp, path);
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
    // Every few hundred writes, clear the cache when it has grown past its cap.
    if WRITES.fetch_add(1, Ordering::Relaxed) % 256 == 255
        && let Some(dir) = path.parent()
        && let Ok(entries) = std::fs::read_dir(dir)
        && entries.take(6001).count() > 6000
        && let Ok(entries) = std::fs::read_dir(dir)
    {
        for e in entries.flatten() {
            if e.path().extension().is_some_and(|x| x == "rfi") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

fn read_icon_file(path: &Path, size: i32) -> Option<IconImage> {
    let buf = std::fs::read(path).ok()?;
    if buf.len() < 24 || &buf[..4] != ICON_MAGIC {
        return None;
    }
    let word =
        |o: usize| -> Option<u32> { Some(u32::from_le_bytes(buf.get(o..o + 4)?.try_into().ok()?)) };
    let version = word(4)?;
    let w = word(8)? as i32;
    let pad = word(12)? as i32;
    let px_len = word(16)? as usize;
    let sh_len = word(20)? as usize;
    if version != ICON_VERSION || w != size || pad < 0 {
        return None;
    }
    let px_ok = (size as usize).checked_mul(size as usize)?.checked_mul(4)? == px_len;
    let dim = (size as usize).checked_add((pad as usize).checked_mul(2)?)?;
    if !px_ok || dim.checked_mul(dim)? != sh_len || buf.len() != 24 + px_len + sh_len {
        return None;
    }
    let px = buf[24..24 + px_len].to_vec();
    let shadow = buf[24 + px_len..].to_vec();
    Some(IconImage {
        size,
        px,
        shadow,
        pad,
    })
}

/// Raw shell art: premultiplied BGRA at the icon's native size (48, 256, ...).
struct RawIcon {
    w: i32,
    h: i32,
    /// Premultiplied BGRA, top-down.
    bits: Vec<u8>,
}

impl IconImage {
    fn from_raw(raw: &RawIcon, size: i32) -> Option<IconImage> {
        if raw.w <= 0 || raw.h <= 0 || size <= 0 {
            return None;
        }
        let px = resample_premul(
            &raw.bits,
            raw.w as usize,
            raw.h as usize,
            size as usize,
            size as usize,
        );
        let (shadow, pad) = make_shadow(&px, size as usize);
        Some(IconImage {
            size,
            px,
            shadow,
            pad,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Reading icons from the shell

/// Ask the shell for the best icon art of `path`. The system image list has a native 48 px
/// size and a 256 px "jumbo" size; the jumbo list is preferred when it holds real full-size
/// art, otherwise the 48 px list is used (never an upscaled placeholder).
unsafe fn load_shell_icon(path: &str) -> Option<RawIcon> {
    let wpath = win::wide(path);
    let mut sfi = SHFILEINFOW::default();
    let res = SHGetFileInfoW(
        PCWSTR(wpath.as_ptr()),
        FILE_FLAGS_AND_ATTRIBUTES(0x80),
        Some(&mut sfi),
        std::mem::size_of::<SHFILEINFOW>() as u32,
        SHGFI_SYSICONINDEX,
    );
    let mut pixels: Option<RawIcon> = None;
    if res != 0 {
        for list_id in [SHIL_JUMBO, SHIL_EXTRALARGE] {
            let Ok(list) = SHGetImageList::<IImageList>(list_id as i32) else {
                continue;
            };
            let Ok(hicon) = list.GetIcon(sfi.iIcon, ILD_TRANSPARENT.0) else {
                continue;
            };
            if let Some(found) = icon_pixels(hicon) {
                // A 256 px entry for an icon that only has 48 px art can hold that small
                // image unscaled in one corner; take the next list instead.
                if icon_art_fits(&found) {
                    pixels = Some(found);
                }
            }
            let _ = DestroyIcon(hicon);
            if pixels.is_some() {
                break;
            }
        }
    }
    if pixels.is_none() {
        let mut sfi2 = SHFILEINFOW::default();
        let res2 = SHGetFileInfoW(
            PCWSTR(wpath.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0x80),
            Some(&mut sfi2),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if res2 != 0 && !sfi2.hIcon.0.is_null() {
            pixels = icon_pixels(sfi2.hIcon);
            let _ = DestroyIcon(sfi2.hIcon);
        }
    }
    let mut pixels = pixels?;
    premultiply(&mut pixels.bits);
    Some(pixels)
}

/// Read the pixels behind an icon handle, including its alpha channel.
unsafe fn icon_pixels(hicon: HICON) -> Option<RawIcon> {
    let mut info = ICONINFO::default();
    GetIconInfo(hicon, &mut info).ok()?;
    let out = if info.hbmColor.0.is_null() {
        None
    } else {
        read_icon_dib(info.hbmColor, info.hbmMask)
    };
    if !info.hbmColor.0.is_null() {
        let _ = DeleteObject(info.hbmColor.into());
    }
    if !info.hbmMask.0.is_null() {
        let _ = DeleteObject(info.hbmMask.into());
    }
    out
}

/// Read an icon colour bitmap into straight-alpha BGRA (other bit depths are converted to
/// 32-bit). Old-style icons without an alpha channel use the monochrome AND mask to mark
/// transparent pixels.
unsafe fn read_icon_dib(color: HBITMAP, mask: HBITMAP) -> Option<RawIcon> {
    let mut bm = BITMAP::default();
    if GetObjectW(
        color.into(),
        std::mem::size_of::<BITMAP>() as i32,
        Some(&mut bm as *mut BITMAP as *mut c_void),
    ) == 0
    {
        return None;
    }
    let (w, h) = (bm.bmWidth, bm.bmHeight);
    if w <= 0 || h <= 0 || w > 1024 || h > 1024 {
        return None;
    }
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = vec![0u8; (w as usize) * (h as usize) * 4];
    let dc = CreateCompatibleDC(None);
    if dc.0.is_null() {
        return None;
    }
    let lines = GetDIBits(
        dc,
        color,
        0,
        h as u32,
        Some(bits.as_mut_ptr() as *mut c_void),
        &mut bmi,
        DIB_RGB_COLORS,
    );
    let _ = DeleteDC(dc);
    if lines != h {
        return None;
    }
    let has_alpha = bits.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
    if !has_alpha {
        // No alpha channel: the AND mask says which pixels are transparent. When the mask
        // is missing the icon is treated as a solid rectangle.
        let transparent = read_mask_bits(mask, w, h);
        for (i, p) in bits.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let clear = transparent
                .as_ref()
                .is_some_and(|t| t.get(i).copied().unwrap_or(false));
            p[3] = if clear { 0 } else { 255 };
        }
    }
    Some(RawIcon { w, h, bits })
}

/// Transparency mask of an icon as one flag per pixel (true = transparent).
///
/// A 32-bit icon keeps only the AND mask in `hbmMask` (height `h`); an old-style icon keeps
/// the AND mask and the XOR mask stacked (height `2 * h`). Both layouts start with the AND
/// mask, so reading the first `h` scan lines top-down works for both.
unsafe fn read_mask_bits(mask: HBITMAP, w: i32, h: i32) -> Option<Vec<bool>> {
    if mask.0.is_null() {
        return None;
    }
    let mut bm = BITMAP::default();
    if GetObjectW(
        mask.into(),
        std::mem::size_of::<BITMAP>() as i32,
        Some(&mut bm as *mut BITMAP as *mut c_void),
    ) == 0
    {
        return None;
    }
    if bm.bmWidth < w || bm.bmHeight < h {
        return None;
    }
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 1,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let stride = ((w + 31) / 32 * 4) as usize;
    let mut raw = vec![0u8; stride * h as usize];
    let dc = CreateCompatibleDC(None);
    if dc.0.is_null() {
        return None;
    }
    let lines = GetDIBits(
        dc,
        mask,
        0,
        h as u32,
        Some(raw.as_mut_ptr() as *mut c_void),
        &mut bmi,
        DIB_RGB_COLORS,
    );
    let _ = DeleteDC(dc);
    if lines != h {
        return None;
    }
    let mut out = Vec::with_capacity((w * h) as usize);
    for y in 0..h as usize {
        for x in 0..w as usize {
            out.push(raw[y * stride + x / 8] & (0x80 >> (x % 8)) != 0);
        }
    }
    Some(out)
}

/// True when the image really uses its full canvas. A 256 px "jumbo" entry for an icon that
/// only ships 48 px art can come back with the small image unscaled in one corner.
fn icon_art_fits(p: &RawIcon) -> bool {
    if p.w <= 64 || p.h <= 64 {
        return true;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (p.w, p.h, -1i32, -1i32);
    for y in 0..p.h {
        for x in 0..p.w {
            if p.bits[((y * p.w + x) * 4 + 3) as usize] != 0 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    // Art that spans more than half of the canvas in either direction is real full-size art.
    x1 < 0 || (x1 - x0 + 1) * 2 > p.w || (y1 - y0 + 1) * 2 > p.h
}

/// Convert straight-alpha BGRA to premultiplied BGRA in place.
fn premultiply(bits: &mut [u8]) {
    for p in bits.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        p[0] = ((p[0] as u32 * a + 127) / 255) as u8;
        p[1] = ((p[1] as u32 * a + 127) / 255) as u8;
        p[2] = ((p[2] as u32 * a + 127) / 255) as u8;
    }
}

// ---------------------------------------------------------------------------------------------
// Resampling

fn lanczos3(x: f32) -> f32 {
    let x = x.abs();
    if x < 1e-6 {
        return 1.0;
    }
    if x >= 3.0 {
        return 0.0;
    }
    let px = std::f32::consts::PI * x;
    let sinc = px.sin() / px;
    let px3 = px / 3.0;
    sinc * (px3.sin() / px3)
}

/// Filter taps for one output axis: for each output index, the source indices and weights.
/// Downscaling widens the kernel by the scale factor so every source pixel contributes
/// (antialiasing); upscaling keeps the 3-lobe Lanczos window. Out-of-range samples clamp to
/// the nearest edge pixel, so opaque art that fills the canvas keeps a clean edge.
fn axis_taps(src_len: usize, dst_len: usize) -> Vec<Vec<(usize, f32)>> {
    let scale = src_len as f32 / dst_len as f32;
    let window = 3.0 * scale.max(1.0);
    let mut out = Vec::with_capacity(dst_len);
    for i in 0..dst_len {
        let center = (i as f32 + 0.5) * scale - 0.5;
        let lo = (center - window).floor() as i64;
        let hi = (center + window).ceil() as i64;
        let mut taps: Vec<(usize, f32)> = Vec::new();
        let mut sum = 0.0f32;
        for s in lo..=hi {
            let d = (s as f32 - center) / scale.max(1.0);
            let w = lanczos3(d);
            if w.abs() < 1e-6 {
                continue;
            }
            let clamped = s.clamp(0, src_len as i64 - 1) as usize;
            // Merge taps that clamp onto the same edge pixel.
            if let Some(last) = taps.last_mut().filter(|t| t.0 == clamped) {
                last.1 += w;
            } else {
                taps.push((clamped, w));
            }
            sum += w;
        }
        if sum.abs() > 1e-6 {
            for t in &mut taps {
                t.1 /= sum;
            }
        }
        out.push(taps);
    }
    out
}

/// Resample premultiplied BGRA `src` (`sw` x `sh`) to `dw` x `dh` with a separable Lanczos-3
/// filter. Resampling premultiplied colour keeps transparent pixels from bleeding black into
/// the icon edges. The result is clamped so every colour channel stays at or below alpha.
pub fn resample_premul(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return Vec::new();
    }
    let h_taps = axis_taps(sw, dw);
    let v_taps = axis_taps(sh, dh);
    // Horizontal pass: sh rows x dw columns, 4 f32 channels per pixel.
    let mut tmp = vec![0f32; sh * dw * 4];
    for y in 0..sh {
        let row = &src[y * sw * 4..(y + 1) * sw * 4];
        for (x, taps) in h_taps.iter().enumerate() {
            let mut acc = [0f32; 4];
            for &(sx, w) in taps {
                let p = &row[sx * 4..sx * 4 + 4];
                for c in 0..4 {
                    acc[c] += p[c] as f32 * w;
                }
            }
            let o = (y * dw + x) * 4;
            tmp[o..o + 4].copy_from_slice(&acc);
        }
    }
    // Vertical pass.
    let mut out = vec![0u8; dw * dh * 4];
    for (y, taps) in v_taps.iter().enumerate() {
        for x in 0..dw {
            let mut acc = [0f32; 4];
            for &(sy, w) in taps {
                let o = (sy * dw + x) * 4;
                for c in 0..4 {
                    acc[c] += tmp[o + c] * w;
                }
            }
            let a = acc[3].clamp(0.0, 255.0).round() as u8;
            let o = (y * dw + x) * 4;
            out[o] = acc[0].clamp(0.0, a as f32).round() as u8;
            out[o + 1] = acc[1].clamp(0.0, a as f32).round() as u8;
            out[o + 2] = acc[2].clamp(0.0, a as f32).round() as u8;
            out[o + 3] = a;
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Soft drop shadow

/// Box blur a square single-channel alpha map with a `(2r + 1)` window. Each row and column
/// uses a running sum with clamped edges, so the cost is O(n²) for any radius.
fn box_blur(src: &[u8], n: usize, r: usize) -> Vec<u8> {
    if n == 0 || r == 0 {
        return src.to_vec();
    }
    let r = r.min(n - 1);
    let mut tmp = vec![0u32; n * n];
    for y in 0..n {
        let row = &src[y * n..(y + 1) * n];
        // Window for x = 0: indices -r..=r clamp to the first and last columns.
        let mut sum: u32 = (0..=r).map(|x| row[x] as u32).sum::<u32>() + r as u32 * row[0] as u32;
        tmp[y * n] = sum;
        for x in 1..n {
            let leaving = (x - 1).saturating_sub(r);
            let entering = (x + r).min(n - 1);
            sum = sum - row[leaving] as u32 + row[entering] as u32;
            tmp[y * n + x] = sum;
        }
    }
    let mut out = vec![0u8; n * n];
    let w2 = ((2 * r + 1) * (2 * r + 1)) as u32;
    for x in 0..n {
        let mut sum: u32 = (0..=r).map(|y| tmp[y * n + x]).sum::<u32>() + r as u32 * tmp[x] as u32;
        out[x] = (sum / w2).min(255) as u8;
        for y in 1..n {
            let leaving = (y - 1).saturating_sub(r);
            let entering = (y + r).min(n - 1);
            sum = sum - tmp[leaving * n + x] + tmp[entering * n + x];
            out[y * n + x] = (sum / w2).min(255) as u8;
        }
    }
    out
}

/// Soft shadow under an icon: the icon's alpha, blurred and scaled down in strength.
fn make_shadow(px: &[u8], size: usize) -> (Vec<u8>, i32) {
    let pad = ((size as f32 / 48.0) * 6.0).round().clamp(3.0, 24.0) as usize;
    let dim = size + 2 * pad;
    let mut alpha = vec![0u8; dim * dim];
    for y in 0..size {
        for x in 0..size {
            alpha[(y + pad) * dim + x + pad] = px[(y * size + x) * 4 + 3];
        }
    }
    let r = (pad / 2).max(1);
    let blurred = box_blur(&box_blur(&alpha, dim, r), dim, r);
    let shadow = blurred
        .into_iter()
        .map(|v| ((v as u32 * 150) / 255) as u8)
        .collect();
    (shadow, pad as i32)
}

// ---------------------------------------------------------------------------------------------
// Compositing

/// Composite `icon` over a premultiplied BGRA surface at `(x, y)`: first its soft shadow
/// (offset a little downward), then the icon pixels. Pixels outside the surface are clipped.
pub unsafe fn blit(
    surface_bits: *mut u8,
    surf_w: i32,
    surf_h: i32,
    icon: &IconImage,
    x: i32,
    y: i32,
) {
    blit_clipped(
        surface_bits,
        surf_w,
        surf_h,
        icon,
        x,
        y,
        [0, 0, surf_w, surf_h],
    );
}

/// Like [`blit`], but also clipped to `clip` = `[left, top, right, bottom]` in surface pixels.
#[allow(clippy::too_many_arguments)]
pub unsafe fn blit_clipped(
    surface_bits: *mut u8,
    surf_w: i32,
    surf_h: i32,
    icon: &IconImage,
    x: i32,
    y: i32,
    clip: [i32; 4],
) {
    blit_inner(surface_bits, surf_w, surf_h, icon, x, y, clip, true);
}

/// Like [`blit_clipped`], but without the drop shadow. Fence icons are drawn flat on the
/// glass panel, so no shadow darkens the label under the icon.
pub unsafe fn blit_flat_clipped(
    surface_bits: *mut u8,
    surf_w: i32,
    surf_h: i32,
    icon: &IconImage,
    x: i32,
    y: i32,
    clip: [i32; 4],
) {
    blit_inner(surface_bits, surf_w, surf_h, icon, x, y, clip, false);
}

#[allow(clippy::too_many_arguments)]
unsafe fn blit_inner(
    surface_bits: *mut u8,
    surf_w: i32,
    surf_h: i32,
    icon: &IconImage,
    x: i32,
    y: i32,
    clip: [i32; 4],
    with_shadow: bool,
) {
    if surface_bits.is_null() || surf_w <= 0 || surf_h <= 0 {
        return;
    }
    let sw = surf_w as usize;
    let cl = clip[0].max(0);
    let ct = clip[1].max(0);
    let cr = clip[2].min(surf_w);
    let cb = clip[3].min(surf_h);
    if cl >= cr || ct >= cb {
        return;
    }

    // 1. Shadow: premultiplied black over the surface = scale the surface down.
    let dim = (icon.size + 2 * icon.pad) as usize;
    let sx = x - icon.pad;
    let sy = y - icon.pad + icon.pad / 2;
    for row in 0..dim as i32 {
        if !with_shadow {
            break;
        }
        let dy = sy + row;
        if dy < ct || dy >= cb {
            continue;
        }
        for col in 0..dim as i32 {
            let dx = sx + col;
            if dx < cl || dx >= cr {
                continue;
            }
            let sa = icon.shadow[row as usize * dim + col as usize] as u32;
            if sa == 0 {
                continue;
            }
            let inv = 255 - sa;
            let p = (dy as usize * sw + dx as usize) * 4;
            let d = std::slice::from_raw_parts_mut(surface_bits.add(p), 4);
            for c in d.iter_mut() {
                *c = ((*c as u32 * inv + 127) / 255) as u8;
            }
        }
    }

    // 2. Icon pixels: premultiplied source-over.
    let n = icon.size as usize;
    for row in 0..n as i32 {
        let dy = y + row;
        if dy < ct || dy >= cb {
            continue;
        }
        let srow = &icon.px[row as usize * n * 4..(row as usize + 1) * n * 4];
        for col in 0..n as i32 {
            let dx = x + col;
            if dx < cl || dx >= cr {
                continue;
            }
            let s = &srow[col as usize * 4..col as usize * 4 + 4];
            let sa = s[3] as u32;
            if sa == 0 {
                continue;
            }
            if sa == 255 {
                let p = (dy as usize * sw + dx as usize) * 4;
                std::ptr::copy_nonoverlapping(s.as_ptr(), surface_bits.add(p), 4);
                continue;
            }
            let inv = 255 - sa;
            let p = (dy as usize * sw + dx as usize) * 4;
            let d = std::slice::from_raw_parts_mut(surface_bits.add(p), 4);
            for c in 0..4 {
                d[c] = (s[c] as u32 + (d[c] as u32 * inv + 127) / 255).min(255) as u8;
            }
        }
    }
}

/// Load an icon at `size` and return it composited over mid-grey, for the `--probe-icon`
/// diagnostic (`--preview <dir> --probe-icon <path> [<size>]` writes `icon-probe.bmp`).
/// The image shows exactly what the shell returned, so a bad source icon is easy to spot.
pub fn probe_pixels(path: &str, size: i32) -> Option<(i32, i32, Vec<u8>)> {
    let img = icon(path, size)?;
    let dim = img.size + 2 * img.pad;
    let mut out = vec![128u8; (dim * dim * 4) as usize];
    for p in out.as_chunks_mut::<4>().0 {
        p[3] = 255;
    }
    // SAFETY: `out` is a valid premultiplied surface buffer of `dim * dim` pixels.
    unsafe {
        blit(out.as_mut_ptr(), dim, dim, &img, img.pad, img.pad);
    }
    Some((dim, dim, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_file_roundtrip_and_validation() {
        let dir = std::env::temp_dir().join(format!("rf-icontest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let img = IconImage {
            size: 8,
            px: (0..8 * 8 * 4).map(|i| (i % 251) as u8).collect(),
            shadow: (0..12 * 12).map(|i| (i % 200) as u8).collect(),
            pad: 2,
        };
        let path = dir.join("one.rfi");
        write_icon_file(&path, &img);
        let back = read_icon_file(&path, 8).expect("cached icon");
        assert_eq!(back.size, img.size);
        assert_eq!(back.pad, img.pad);
        assert_eq!(back.px, img.px);
        assert_eq!(back.shadow, img.shadow);
        // Another size, truncated data or a bad magic is rejected.
        assert!(read_icon_file(&path, 9).is_none());
        let raw = std::fs::read(&path).unwrap();
        let short = dir.join("short.rfi");
        std::fs::write(&short, &raw[..raw.len() - 3]).unwrap();
        assert!(read_icon_file(&short, 8).is_none());
        let bad = dir.join("bad.rfi");
        let mut junk = raw.clone();
        junk[0] = b'X';
        std::fs::write(&bad, &junk).unwrap();
        assert!(read_icon_file(&bad, 8).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_cache_drops_changed_and_removed_items() {
        fn item(key: &str, modified: u64) -> DesktopItem {
            DesktopItem {
                key: key.to_string(),
                name: key.to_string(),
                is_dir: false,
                category: "media",
                ext: String::new(),
                modified,
                size: 1,
            }
        }
        fn seed(key: &str) {
            let img = Rc::new(IconImage {
                size: 1,
                px: vec![0; 4],
                shadow: vec![0; 1],
                pad: 0,
            });
            CACHE.with(|c| {
                c.borrow_mut()
                    .entry(key.to_string())
                    .or_default()
                    .insert(1, img);
            });
        }
        fn cached(key: &str) -> bool {
            CACHE.with(|c| c.borrow().contains_key(key))
        }
        seed(r"C:\a.lnk");
        seed(r"C:\b.lnk");
        sync_cache(&[item(r"C:\a.lnk", 10), item(r"C:\b.lnk", 20)]);
        assert!(cached(r"C:\a.lnk") && cached(r"C:\b.lnk"));
        // Rewriting the shortcut changes its modified time: the stale icon is dropped.
        sync_cache(&[item(r"C:\a.lnk", 11), item(r"C:\b.lnk", 20)]);
        assert!(!cached(r"C:\a.lnk"));
        assert!(cached(r"C:\b.lnk"));
        // Removing the file drops its cached icon too.
        sync_cache(&[item(r"C:\a.lnk", 11)]);
        assert!(!cached(r"C:\b.lnk"));
    }

    fn canvas_with_art(w: i32, h: i32, art: i32) -> RawIcon {
        let mut bits = vec![0u8; (w * h * 4) as usize];
        for y in 0..art {
            for x in 0..art {
                bits[((y * w + x) * 4 + 3) as usize] = 255;
            }
        }
        RawIcon { w, h, bits }
    }

    #[test]
    fn icon_art_fits_rejects_corner_art() {
        // 48 px art unscaled in the corner of a 256 px canvas is not real jumbo art.
        assert!(!icon_art_fits(&canvas_with_art(256, 256, 48)));
        assert!(!icon_art_fits(&canvas_with_art(256, 256, 32)));
        // Real full-size art spans most of the canvas.
        assert!(icon_art_fits(&canvas_with_art(256, 256, 200)));
        // Native 48 px art is always accepted.
        assert!(icon_art_fits(&canvas_with_art(48, 48, 30)));
        // Empty art is accepted so the caller does not loop forever.
        assert!(icon_art_fits(&canvas_with_art(256, 256, 0)));
    }

    fn solid(w: usize, h: usize, b: u8, g: u8, r: u8, a: u8) -> Vec<u8> {
        let mut v = vec![0u8; w * h * 4];
        for p in v.as_chunks_mut::<4>().0 {
            *p = [b, g, r, a];
        }
        v
    }

    #[test]
    fn lanczos_kernel_has_unit_peak_and_zeroes() {
        assert!((lanczos3(0.0) - 1.0).abs() < 1e-6);
        assert!(lanczos3(1.0).abs() < 1e-6);
        assert!(lanczos3(2.0).abs() < 1e-6);
        assert_eq!(lanczos3(3.0), 0.0);
        assert_eq!(lanczos3(3.5), 0.0);
    }

    #[test]
    fn box_blur_matches_a_naive_window() {
        let n = 9;
        let src: Vec<u8> = (0..n * n).map(|i| ((i * 37) % 251) as u8).collect();
        let got = box_blur(&src, n, 2);
        for y in 0..n {
            for x in 0..n {
                let mut s = 0u32;
                for dy in -2i32..=2 {
                    for dx in -2i32..=2 {
                        let sx = (x as i32 + dx).clamp(0, n as i32 - 1) as usize;
                        let sy = (y as i32 + dy).clamp(0, n as i32 - 1) as usize;
                        s += src[sy * n + sx] as u32;
                    }
                }
                assert_eq!(got[y * n + x], (s / 25) as u8, "at {x},{y}");
            }
        }
    }

    #[test]
    fn resample_keeps_a_solid_colour_and_alpha() {
        // Premultiplied white at half alpha.
        let src = solid(64, 64, 128, 128, 128, 128);
        let out = resample_premul(&src, 64, 64, 24, 24);
        assert_eq!(out.len(), 24 * 24 * 4);
        for p in out.as_chunks::<4>().0 {
            assert_eq!(p[3], 128);
            for c in &p[..3] {
                assert!((*c as i32 - 128).abs() <= 1, "got {:?}", p);
            }
        }
    }

    #[test]
    fn resample_keeps_transparent_pixels_transparent_and_never_exceeds_alpha() {
        // Left half opaque red, right half fully transparent.
        let mut src = vec![0u8; 16 * 16 * 4];
        for y in 0..16 {
            for x in 0..8 {
                let o = (y * 16 + x) * 4;
                src[o..o + 4].copy_from_slice(&[0, 0, 255, 255]);
            }
        }
        let out = resample_premul(&src, 16, 16, 8, 8);
        for p in out.as_chunks::<4>().0 {
            assert!(p[0] as u32 <= p[3] as u32);
            assert!(p[1] as u32 <= p[3] as u32);
            assert!(p[2] as u32 <= p[3] as u32);
        }
        // Far left stays fully opaque red; far right stays fully transparent.
        assert_eq!(&out[0..4], &[0, 0, 255, 255]);
        let last = out.len() - 4;
        assert_eq!(out[last + 3], 0);
        assert_eq!(out[last], 0);
        // The boundary column is a blend, not black.
        let edge = (4 * 8 + 4) * 4;
        assert!(
            out[edge + 3] > 0 && out[edge + 3] < 255,
            "{:?}",
            &out[edge..edge + 4]
        );
        assert!(out[edge + 2] > 0, "boundary must keep red");
    }

    #[test]
    fn resample_upscales_small_art() {
        let src = solid(1, 1, 255, 255, 255, 255);
        let out = resample_premul(&src, 1, 1, 5, 5);
        assert!(
            out.as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [255, 255, 255, 255])
        );
    }

    #[test]
    fn shadow_spreads_and_keeps_the_centre_strongest() {
        let (shadow, pad) = make_shadow(&solid(48, 48, 0, 0, 0, 255), 48);
        let dim = 48 + 2 * pad as usize;
        assert_eq!(shadow.len(), dim * dim);
        let centre = shadow[(dim / 2) * dim + dim / 2];
        let corner = shadow[0];
        assert!(centre > corner, "centre {centre} corner {corner}");
        // Shadow is weaker than the icon itself (150/255 of the icon alpha).
        assert_eq!(centre, 150);
        assert_eq!(corner, 0);
    }

    #[test]
    fn blit_composites_source_over_and_clips() {
        // 4x4 opaque blue surface.
        let mut surface = solid(4, 4, 200, 0, 0, 255);
        let icon = IconImage {
            size: 2,
            // 2x2 half-transparent red (premultiplied: 128 red, 128 alpha).
            px: solid(2, 2, 0, 0, 128, 128),
            shadow: vec![0; 1],
            pad: 0,
        };
        unsafe {
            blit(surface.as_mut_ptr(), 4, 4, &icon, 3, 3);
        }
        // Pixel (3,3) is covered by the icon: blue 200*127/255 = 100, red 128, alpha 255.
        let p = (3 * 4 + 3) * 4;
        assert_eq!(&surface[p..p + 4], &[100, 0, 128, 255]);
        // Pixels outside the icon are untouched.
        assert_eq!(&surface[0..4], &[200, 0, 0, 255]);
        assert_eq!(&surface[4..8], &[200, 0, 0, 255]);
    }

    #[test]
    fn premultiply_darkens_only_by_alpha() {
        let mut bits = vec![255u8, 0, 128, 128, 255, 255, 255, 0];
        premultiply(&mut bits);
        assert_eq!(&bits[0..4], &[128, 0, 64, 128]);
        assert_eq!(&bits[4..8], &[0, 0, 0, 0]);
    }
}

//! Gets an app's own picture from Windows, as plain pixels.

use crate::apps::key;
use crate::clean::split;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use windows::core::HSTRING;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;

#[derive(Debug, PartialEq)]
pub struct Icon {
    pub width: u32,
    pub height: u32,
    /// Four bytes per pixel: red, green, blue, and how solid it is.
    pub rgba: Vec<u8>,
}

/// The picture of a program, icon file, photo or Store app on this PC.
/// `source` is a file path. A Store app is named by its `AppxManifest.xml`,
/// and a folder stands for the program in it that is called `name` or shares
/// the folder's name.
pub fn icon(source: &str, name: &str, size: u32) -> Option<Icon> {
    // Network paths are refused: just asking could send the user's sign-in there.
    if source.get(1..3) != Some(":\\") {
        return None;
    }
    if std::fs::symlink_metadata(source).ok()?.is_dir() {
        return icon(program_of(source, name)?.to_str()?, "", size);
    }
    let low = source.to_lowercase();
    let photo = low.ends_with(".jpg") || low.ends_with(".png");
    let name = match low.strip_suffix("\\appxmanifest.xml") {
        Some(folder) => store_item(source, &source[..folder.len()])?,
        None => source.to_string(),
    };
    let look = if photo {
        SIIGBF_RESIZETOFIT
    } else {
        SIIGBF_ICONONLY
    };
    let size = size.clamp(16, 256) as i32;
    unsafe {
        let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let got = picture(&name, size, look);
        if started.is_ok() {
            CoUninitialize();
        }
        got.map(trim)
    }
}

/// The biggest program with the right name, not too far inside a folder.
fn program_of(folder: &str, name: &str) -> Option<PathBuf> {
    let list = |p: &Path| {
        let items = std::fs::read_dir(p).into_iter().flatten().flatten();
        items.take(300).collect::<Vec<_>>()
    };
    let want = [key(split(folder)?.1), key(name)];
    let mut near = VecDeque::from([(PathBuf::from(folder), 0)]);
    let mut best: Option<(u64, PathBuf)> = None;
    let mut looked = 0;
    while let Some((at, depth)) = near.pop_front() {
        looked += 1;
        if looked > 60 {
            break;
        }
        for e in list(&at) {
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() && depth < 4 {
                near.push_back((e.path(), depth + 1));
            }
            let name = e.file_name().to_string_lossy().to_lowercase();
            let Some(stem) = name.strip_suffix(".exe").map(key) else {
                continue;
            };
            let same = stem.len() >= 3
                && want
                    .iter()
                    .any(|w| w.len() >= 3 && (w.contains(&stem) || stem.starts_with(w)));
            let bytes = e.metadata().map_or(0, |m| m.len());
            if same && best.as_ref().is_none_or(|b| bytes > b.0) {
                best = Some((bytes, e.path()));
            }
        }
    }
    best.map(|b| b.1)
}

/// Windows lists Store apps by package family and the app's name inside it.
fn store_item(manifest: &str, folder: &str) -> Option<String> {
    let text = std::fs::read_to_string(manifest).ok()?;
    let app = &text[text.find("<Application ")?..];
    let id = app[app.find(" Id=\"")? + 5..].split('"').next()?;
    let (_, full) = split(folder)?;
    let family = format!("{}_{}", full.split('_').next()?, full.rsplit('_').next()?);
    Some(format!("shell:AppsFolder\\{family}!{id}"))
}

unsafe fn picture(name: &str, size: i32, look: SIIGBF) -> Option<Icon> {
    let item: IShellItemImageFactory =
        SHCreateItemFromParsingName(&HSTRING::from(name), None).ok()?;
    let bitmap = item.GetImage(SIZE { cx: size, cy: size }, look).ok()?;
    let got = pixels(bitmap);
    let _ = DeleteObject(bitmap.into());
    got
}

unsafe fn pixels(bitmap: HBITMAP) -> Option<Icon> {
    let mut b = BITMAP::default();
    let len = size_of::<BITMAP>() as i32;
    if GetObjectW(bitmap.into(), len, Some(&mut b as *mut _ as _)) == 0 {
        return None;
    }
    let (w, h) = (b.bmWidth, b.bmHeight.abs());
    if !(1..=1024).contains(&w) || !(1..=1024).contains(&h) {
        return None;
    }
    let mut info = BITMAPINFO::default();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = w;
    // Negative: the first row is the top one.
    info.bmiHeader.biHeight = -h;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    let mut data = vec![0u8; (w * h * 4) as usize];
    let dc = CreateCompatibleDC(None);
    let into = Some(data.as_mut_ptr() as *mut _);
    let rows = GetDIBits(dc, bitmap, 0, h as u32, into, &mut info, DIB_RGB_COLORS);
    let _ = DeleteDC(dc);
    if rows != h {
        return None;
    }
    from_windows(&mut data);
    Some(Icon {
        width: w as u32,
        height: h as u32,
        rgba: data,
    })
}

/// Windows hands out blue first, with colours usually already darkened where
/// they are see-through, and sometimes no see-through part at all.
fn from_windows(data: &mut [u8]) {
    let solid = data.chunks(4).all(|p| p[3] == 0);
    let darkened = data.chunks(4).all(|p| p[..3].iter().all(|&c| c <= p[3]));
    for p in data.chunks_mut(4) {
        p.swap(0, 2);
        if solid {
            p[3] = 255;
        } else if darkened && p[3] > 0 {
            let a = p[3] as u32;
            for c in &mut p[..3] {
                *c = (*c as u32 * 255 / a).min(255) as u8;
            }
        }
    }
}

/// Old, small icons come back in one corner of a big empty square.
fn trim(i: Icon) -> Icon {
    let (w, h) = (i.width as usize, i.height as usize);
    let (mut right, mut bottom) = (0, 0);
    let (mut left, mut top) = (w, h);
    for (n, p) in i.rgba.chunks(4).enumerate() {
        if p[3] > 8 {
            let (x, y) = (n % w, n / w);
            (left, right) = (left.min(x), right.max(x + 1));
            (top, bottom) = (top.min(y), bottom.max(y + 1));
        }
    }
    let side = right.saturating_sub(left).max(bottom.saturating_sub(top));
    if side < 8 || side * 10 > w.min(h) * 6 {
        return i;
    }
    let (x0, y0) = (left.min(w - side), top.min(h - side));
    let rgba = (y0..y0 + side)
        .flat_map(|y| &i.rgba[(y * w + x0) * 4..][..side * 4])
        .copied()
        .collect();
    Icon {
        width: side as u32,
        height: side as u32,
        rgba,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gets_a_real_icon_and_refuses_the_rest() {
        let windows = std::env::var("SystemRoot").unwrap();
        let i = icon(&format!("{windows}\\explorer.exe"), "", 48).unwrap();
        assert_eq!(i.rgba.len() as u32, i.width * i.height * 4);
        assert!(i.rgba.chunks(4).any(|p| p[3] == 255) && i.rgba.chunks(4).any(|p| p[3] == 0));
        // A folder gives the picture of the program named after it.
        let shell = format!("{windows}\\System32\\WindowsPowerShell");
        assert!(icon(&shell, "", 48).is_some());
        assert!(icon(&shell, "PowerShell ISE", 48).is_some());
        for bad in [
            "",
            "C:\\not here.exe",
            "\\\\server\\share\\a.exe",
            "explorer.exe",
        ] {
            assert_eq!(icon(bad, "x", 48), None);
        }
    }

    #[test]
    fn small_icons_lose_their_empty_surroundings() {
        let mut rgba = vec![0u8; 40 * 40 * 4];
        for (x, y) in (2..14).flat_map(|x| (1..11).map(move |y| (x, y))) {
            rgba[(y * 40 + x) * 4..][..4].copy_from_slice(&[9, 9, 9, 255]);
        }
        let big = Icon {
            width: 40,
            height: 40,
            rgba,
        };
        let small = trim(big);
        assert_eq!((small.width, small.height), (12, 12));
        assert_eq!(small.rgba[..4], [9, 9, 9, 255]);
    }

    #[test]
    fn colours_come_out_right() {
        let mut half = [0, 0, 100, 128, 0, 0, 0, 0];
        from_windows(&mut half);
        assert_eq!(half, [199, 0, 0, 128, 0, 0, 0, 0]);
        let mut photo = [1, 2, 3, 0, 4, 5, 6, 0];
        from_windows(&mut photo);
        assert_eq!(photo, [3, 2, 1, 255, 6, 5, 4, 255]);
    }
}

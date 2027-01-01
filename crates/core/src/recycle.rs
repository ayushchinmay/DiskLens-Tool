//! Moves things to the Recycle Bin, and empties it. This is the only module
//! that changes anything on a drive.
//!
//! Windows deletes an item for good, without asking, when it is too big for
//! the bin or the drive has none. [`Recycler`] watches for that moment and
//! refuses, so nothing leaves without a way back. It also leaves room: once a
//! bin is full, Windows clears out what was in there longest.

use crate::{installed, volume, win};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use windows::core::{implement, Ref, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::{MoveFileExW, FILE_ATTRIBUTE_DIRECTORY};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// Windows would have deleted it for good instead.
    WontFit,
    /// It would push out things that are in the bin already.
    BinFull,
    /// Windows takes this name for that of something else.
    OddName,
    InUse,
    NeedsAdmin,
    Gone,
    Other(i32),
}

impl std::fmt::Display for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Kept::WontFit => {
                f.write_str("It is too big for the Recycle Bin, or this drive has none, so it was left alone.")
            }
            Kept::BinFull => f.write_str(
                "The Recycle Bin is nearly full, and Windows would delete older things in it to make room. Empty the bin first.",
            ),
            Kept::OddName => {
                f.write_str("Windows can't handle its name safely, so it was left alone.")
            }
            Kept::InUse => f.write_str("Something is using it. Close the app and try again."),
            Kept::NeedsAdmin => f.write_str("Windows only lets an administrator remove it."),
            Kept::Gone => f.write_str("It is already gone."),
            Kept::Other(c) => write!(f, "Windows would not move it (error {c:#010x})."),
        }
    }
}

/// Use from one thread, and keep it for a whole batch.
pub struct Recycler {
    _com: Com,
    /// By drive, looked up once. `None` if the drive has no bin.
    room: RefCell<HashMap<String, Option<Room>>>,
}

/// How much a drive's Recycle Bin may hold, and how much still fits.
#[derive(Clone, Copy, Debug)]
struct Room {
    most: u64,
    left: u64,
}

impl Room {
    fn on(root: &str) -> Option<Room> {
        const BINS: &str =
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\BitBucket\\Volume";
        let name = volume::name_of(root)?;
        let id = name.split_once("Volume")?.1.trim_end_matches('\\');
        let most = match installed::user_number(&format!("{BINS}\\{id}"), "MaxCapacity") {
            Some(mb) => (mb as u64) << 20,
            // What Windows starts with: a tenth, and less of a big drive.
            None => {
                let (total, big) = (volume::volume(root)?.total, 40 << 30);
                total.min(big) / 10 + total.saturating_sub(big) / 20
            }
        };
        let (used, _) = bin(root)?;
        Some(Room {
            most,
            left: most.saturating_sub(used),
        })
    }

    fn fits(&self, bytes: u64) -> Result<(), Kept> {
        match bytes {
            b if b <= self.left => Ok(()),
            b if b <= self.most => Err(Kept::BinFull),
            _ => Err(Kept::WontFit),
        }
    }
}

/// What an item counts for in the bin.
fn weight(path: &str) -> u64 {
    let at = win::wide(path);
    let Ok(what) = win::look(&at) else { return 0 };
    if what.attributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0 || what.is_link() {
        return what.length;
    }
    let (mut stack, mut buf, mut sum) = (vec![at], win::ListBuffer::default(), 0);
    while let Some(at) = stack.pop() {
        let Ok(dir) = win::open_dir(&at) else {
            continue;
        };
        let _ = win::list(&dir, &mut buf, |e| {
            if !e.is_dir() {
                sum += e.length.max(e.allocated);
            } else if !e.is_link() {
                stack.push(win::join(&at, e.name));
            }
        });
    }
    sum
}

/// Lets this thread use the parts of Windows that are COM objects.
pub struct Com;
impl Com {
    pub fn start() -> windows::core::Result<Com> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        hr.ok().map(|_| Com)
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

impl Recycler {
    pub fn new() -> Result<Self, Kept> {
        let com = Com::start().map_err(|e| Kept::Other(e.code().0))?;
        Ok(Recycler {
            _com: com,
            room: RefCell::default(),
        })
    }

    /// Moves one file or folder to the Recycle Bin, whole or not at all.
    /// Returns where it is now, inside the bin.
    pub fn recycle(&self, path: &str) -> Result<String, Kept> {
        // Windows drops dots and spaces at the end of a name, and would take
        // something else by that shorter name.
        if path.split('\\').any(|part| part.ends_with(['.', ' '])) {
            return Err(Kept::OddName);
        }
        let root = path.get(..3).ok_or(Kept::Gone)?.to_uppercase();
        let mut rooms = self.room.borrow_mut();
        let room = rooms.entry(root).or_insert_with_key(|root| Room::on(root));
        let bytes = room.map_or(0, |_| weight(path));
        if let Some(room) = room {
            room.fits(bytes)?;
        }
        let seen = Rc::new(Seen::default());
        let result = unsafe { self.run(path, seen.clone()) };
        if seen.other.get() {
            return Err(Kept::OddName);
        }
        if seen.refused.get() {
            return Err(Kept::WontFit);
        }
        if let Some(code) = seen.failed.get() {
            return Err(reason(code));
        }
        result.map_err(|e| reason(e.code()))?;
        if let Some(room) = room {
            room.left = room.left.saturating_sub(bytes);
        }
        seen.moved_to.take().ok_or(Kept::Other(E_UNEXPECTED.0))
    }

    unsafe fn run(&self, path: &str, seen: Rc<Seen>) -> windows::core::Result<()> {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        op.SetOperationFlags(
            FOF_NO_UI
                | FOF_ALLOWUNDO
                | FOFX_RECYCLEONDELETE
                | FOFX_ADDUNDORECORD
                | FOFX_EARLYFAILURE,
        )?;
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        if !same(path, &path_of(&item)?) {
            seen.other.set(true);
            return Err(E_ABORT.into());
        }
        let watch: IFileOperationProgressSink = Watch { seen }.into();
        op.DeleteItem(&item, &watch)?;
        op.PerformOperations()?;
        if op.GetAnyOperationsAborted()?.as_bool() {
            return Err(E_ABORT.into());
        }
        Ok(())
    }
}

unsafe fn path_of(item: &IShellItem) -> windows::core::Result<String> {
    let raw = item.GetDisplayName(SIGDN_FILESYSPATH)?;
    let text = raw.to_string();
    CoTaskMemFree(Some(raw.0 as _));
    Ok(text.unwrap_or_default())
}

/// Whether two paths lead to one item, such as a short name and a long one.
fn same(a: &str, b: &str) -> bool {
    let id = |p: &str| win::look(&win::wide(p)).map(|l| (l.volume, l.id));
    a.eq_ignore_ascii_case(b) || matches!((id(a), id(b)), (Ok(a), Ok(b)) if a == b && a.1 != 0)
}

fn reason(code: HRESULT) -> Kept {
    let win32 = |e: WIN32_ERROR| e.to_hresult();
    if [
        COPYENGINE_E_SHARING_VIOLATION_SRC,
        COPYENGINE_E_SHARING_VIOLATION_DEST,
        win32(ERROR_SHARING_VIOLATION),
        win32(ERROR_LOCK_VIOLATION),
    ]
    .contains(&code)
    {
        Kept::InUse
    } else if [
        COPYENGINE_E_ACCESS_DENIED_SRC,
        COPYENGINE_E_ACCESS_DENIED_DEST,
        COPYENGINE_E_REQUIRES_ELEVATION,
        win32(ERROR_ACCESS_DENIED),
        win32(ERROR_ELEVATION_REQUIRED),
    ]
    .contains(&code)
    {
        Kept::NeedsAdmin
    } else if [
        COPYENGINE_E_RECYCLE_FORCE_NUKE,
        COPYENGINE_E_RECYCLE_SIZE_TOO_BIG,
        COPYENGINE_E_RECYCLE_PATH_TOO_LONG,
        COPYENGINE_E_RECYCLE_BIN_NOT_FOUND,
    ]
    .contains(&code)
    {
        Kept::WontFit
    } else if [
        COPYENGINE_E_PATH_NOT_FOUND_SRC,
        win32(ERROR_FILE_NOT_FOUND),
        win32(ERROR_PATH_NOT_FOUND),
    ]
    .contains(&code)
    {
        Kept::Gone
    } else {
        Kept::Other(code.0)
    }
}

#[derive(Default)]
struct Seen {
    refused: Cell<bool>,
    /// Windows was about to take something else.
    other: Cell<bool>,
    moved_to: Cell<Option<String>>,
    failed: Cell<Option<HRESULT>>,
}

#[implement(IFileOperationProgressSink)]
struct Watch {
    seen: Rc<Seen>,
}

#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for Watch_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> windows::core::Result<()> {
        // Without this flag Windows is about to delete for good. Stop it.
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            self.seen.refused.set(true);
            return Err(E_ABORT.into());
        }
        Ok(())
    }
    fn PostDeleteItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        result: HRESULT,
        now_at: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        if result.is_err() {
            self.seen.failed.set(Some(result));
        } else if let Some(item) = now_at.as_ref() {
            self.seen.moved_to.set(Some(unsafe { path_of(item)? }));
        }
        Ok(())
    }
    fn StartOperations(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

/// The folder an item in the bin is in, and its name there without the "$R".
fn bin_and_name(in_bin: &str) -> Option<(&str, &str)> {
    let (bin, name) = crate::clean::split(in_bin)?;
    // Drives like exFAT have one bin for everyone. Others have a folder for
    // each user inside it.
    let inside = format!("{}\\", bin.to_lowercase()).contains(":\\$recycle.bin\\");
    name.strip_prefix("$R").filter(|_| inside).map(|n| (bin, n))
}

/// Puts something [`Recycler::recycle`] moved back where it was. If there is
/// something new in its place, both stay as they are.
pub fn put_back(in_bin: &str, place: &str) -> Result<(), String> {
    let (bin, rest) = bin_and_name(in_bin).ok_or("It is not in the Recycle Bin.")?;
    let wide = |p: &str| {
        let mut w = crate::win::verbatim(&crate::win::wide(p));
        if w.last() != Some(&0) {
            w.push(0);
        }
        w
    };
    let (from, to) = (wide(in_bin), wide(place));
    // Without any flags this never replaces anything, nor copies.
    unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            Default::default(),
        )
    }
    .map_err(|e| match e.code() {
        c if c == ERROR_ALREADY_EXISTS.to_hresult()
            || c == ERROR_ACCESS_DENIED.to_hresult() && std::path::Path::new(place).exists() =>
        {
            "The app has already made a new one, so the old one stayed in the Recycle Bin."
                .to_string()
        }
        c if c == ERROR_FILE_NOT_FOUND.to_hresult() || c == ERROR_PATH_NOT_FOUND.to_hresult() => {
            "It is no longer in the Recycle Bin, or the folder it was in is gone.".to_string()
        }
        _ => format!("Windows would not move it back: {}", e.message()),
    })?;
    // The note Windows keeps about it, which now points at nothing.
    let _ = std::fs::remove_file(format!("{bin}\\$I{rest}"));
    Ok(())
}

/// Size and number of items in one drive's Recycle Bin.
pub fn bin(root: &str) -> Option<(u64, u64)> {
    let mut info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    unsafe { SHQueryRecycleBinW(&HSTRING::from(root), &mut info) }.ok()?;
    Some((info.i64Size.max(0) as u64, info.i64NumItems.max(0) as u64))
}

/// Deletes everything in one drive's Recycle Bin for good.
pub fn empty_bin(root: &str) -> Result<(), String> {
    if bin(root).is_some_and(|(_, items)| items == 0) {
        return Ok(());
    }
    let quiet = SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND;
    unsafe { SHEmptyRecycleBinW(None, &HSTRING::from(root), quiet) }.map_err(|e| {
        format!(
            "Windows could not empty the Recycle Bin on {}: {}",
            &root[..2],
            e.message()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_bin_is_never_made_to_drop_older_things() {
        let room = Room {
            most: 100,
            left: 30,
        };
        assert_eq!(room.fits(30), Ok(()));
        assert_eq!(room.fits(31), Err(Kept::BinFull));
        assert_eq!(room.fits(101), Err(Kept::WontFit));
        // This drive has a bin, and Windows says how big it may get.
        let here = std::env::current_dir().unwrap();
        let root = here.to_str().unwrap()[..3].to_uppercase();
        let real = Room::on(&root).unwrap();
        assert!(real.most >= real.left && real.most > 1 << 30, "{real:?}");
    }

    #[test]
    fn knows_what_is_in_a_bin_on_every_kind_of_drive() {
        let user = r"C:\$Recycle.Bin\S-1-5-21-1";
        for (path, want) in [
            (format!(r"{user}\$RAB12.txt"), Some((user, "AB12.txt"))),
            // exFAT
            (
                r"G:\$RECYCLE.BIN\$RAB12".into(),
                Some((r"G:\$RECYCLE.BIN", "AB12")),
            ),
            (format!(r"{user}\$IAB12.txt"), None),
            (r"G:\$RECYCLE.BIN\desktop.ini".into(), None),
            (r"G:\$RECYCLE.BIN".into(), None),
            (r"G:\$RECYCLE.BIN2\$RAB12".into(), None),
            (r"G:\mine\$RECYCLE.BIN\$RAB12".into(), None),
            (r"G:\$RAB12".into(), None),
        ] {
            assert_eq!(bin_and_name(&path), want, "{path}");
        }
    }
}

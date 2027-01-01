//! Thin, safe wrappers over the Windows calls the scanner needs.

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FileHardLinkInformation, NtCreateFile, NtQueryInformationFile, FILE_LINKS_INFORMATION,
    FILE_LINK_ENTRY_INFORMATION, FILE_OPEN, FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_NO_RECALL,
    FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT,
};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

/// Set on reparse tags that stand in for another place: junctions, symlinks
/// and mounted volumes. OneDrive and compressed items do not have this bit.
pub(crate) const NAME_SURROGATE: u32 = 0x2000_0000;

pub struct Handle(pub(crate) HANDLE);
// A directory handle may be used as a parent for opens from several threads.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Handle {
    pub fn raw(&self) -> HANDLE {
        self.0
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenError {
    /// Windows refused access.
    Denied,
    /// It was removed or renamed while the scan was running.
    Gone,
    Other(u32),
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn RtlGetLastNtStatus() -> i32;
}

impl OpenError {
    /// An app or Windows itself holds on to it.
    pub const IN_USE: OpenError = OpenError::Other(ERROR_SHARING_VIOLATION);

    fn from_win32(code: u32) -> Self {
        match code {
            // Windows says "access denied" for what is already being deleted.
            ERROR_ACCESS_DENIED if unsafe { RtlGetLastNtStatus() } == STATUS_DELETE_PENDING => {
                OpenError::Gone
            }
            ERROR_ACCESS_DENIED | ERROR_PRIVILEGE_NOT_HELD => OpenError::Denied,
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND | ERROR_DELETE_PENDING => OpenError::Gone,
            c => OpenError::Other(c),
        }
    }
}

/// NUL-terminated `\\?\` form of a path, so length limits and trailing dots
/// do not matter.
pub fn verbatim(path: &[u16]) -> Vec<u16> {
    const PREFIX: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    let mut out = Vec::with_capacity(path.len() + 5);
    if !path.starts_with(&PREFIX) {
        out.extend_from_slice(&PREFIX);
    }
    out.extend_from_slice(path);
    out.push(0);
    out
}

/// Opens a folder for listing. Links are opened as themselves, never followed,
/// and cloud folders are not downloaded.
pub fn open_dir(path: &[u16]) -> Result<Handle, OpenError> {
    let p = verbatim(path);
    let h = unsafe {
        CreateFileW(
            p.as_ptr(),
            FILE_LIST_DIRECTORY | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL,
            null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(OpenError::from_win32(unsafe { GetLastError() }));
    }
    Ok(Handle(h))
}

/// Opens a child folder relative to its already-open parent, which saves
/// Windows from resolving the whole path again.
pub fn open_child(parent: &Handle, name: &[u16]) -> Result<Handle, OpenError> {
    open_at(
        parent,
        name,
        FILE_LIST_DIRECTORY | SYNCHRONIZE,
        FILE_OPEN_REPARSE_POINT,
    )
}

fn open_at(parent: &Handle, name: &[u16], access: u32, extra: u32) -> Result<Handle, OpenError> {
    unsafe {
        let bytes = (name.len() * 2) as u16;
        let us = UNICODE_STRING {
            Length: bytes,
            MaximumLength: bytes,
            Buffer: name.as_ptr() as *mut u16,
        };
        let mut oa: OBJECT_ATTRIBUTES = zeroed();
        oa.Length = size_of::<OBJECT_ATTRIBUTES>() as u32;
        oa.RootDirectory = parent.0;
        oa.ObjectName = &us as *const _ as *mut _;
        let mut io: IO_STATUS_BLOCK = zeroed();
        let mut h: HANDLE = null_mut();
        let status = NtCreateFile(
            &mut h,
            access,
            &oa,
            &mut io,
            null(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_OPEN,
            // FILE_DIRECTORY_FILE can't be combined with FILE_OPEN_NO_RECALL.
            FILE_SYNCHRONOUS_IO_NONALERT
                | FILE_OPEN_FOR_BACKUP_INTENT
                | FILE_OPEN_NO_RECALL
                | extra,
            null(),
            0,
        );
        if status < 0 {
            return Err(OpenError::from_win32(RtlNtStatusToDosError(status)));
        }
        Ok(Handle(h))
    }
}

/// Opens a file or folder by its ID, wherever it now is. `drive` is any open
/// handle on the same drive. An ID that was given up is never mistaken for
/// the item that took its place, because Windows numbers each reuse.
pub fn open_id(drive: &Handle, id: u64, list: bool) -> Result<Handle, OpenError> {
    unsafe {
        let mut what: FILE_ID_DESCRIPTOR = zeroed();
        what.dwSize = size_of::<FILE_ID_DESCRIPTOR>() as u32;
        what.Type = FileIdType;
        what.Anonymous.FileId = id as i64;
        let h = OpenFileById(
            drive.0,
            &what,
            if list {
                FILE_LIST_DIRECTORY | SYNCHRONIZE
            } else {
                FILE_READ_ATTRIBUTES | SYNCHRONIZE
            },
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL,
        );
        if h == INVALID_HANDLE_VALUE {
            return Err(match GetLastError() {
                // How Windows answers for an ID nothing has any more.
                ERROR_INVALID_PARAMETER => OpenError::Gone,
                e => OpenError::from_win32(e),
            });
        }
        Ok(Handle(h))
    }
}

/// The ID of an open file or folder.
pub fn id_of(h: &Handle) -> Option<u64> {
    unsafe {
        let mut i: BY_HANDLE_FILE_INFORMATION = zeroed();
        (GetFileInformationByHandle(h.0, &mut i) != 0)
            .then_some((i.nFileIndexHigh as u64) << 32 | i.nFileIndexLow as u64)
    }
}

/// IDs of every folder that holds a name for this file.
pub fn folders_of(file: &Handle) -> Option<Vec<u64>> {
    // Room for a few names at first, then as much as Windows asks for.
    let mut buf = vec![0u64; 256];
    loop {
        let mut io: IO_STATUS_BLOCK = unsafe { zeroed() };
        let size = (buf.len() * 8) as u32;
        let status = unsafe {
            NtQueryInformationFile(
                file.0,
                &mut io,
                buf.as_mut_ptr() as *mut c_void,
                size,
                FileHardLinkInformation,
            )
        };
        // SAFETY: the buffer is at least this big and 8-byte aligned.
        let head = unsafe { &*(buf.as_ptr() as *const FILE_LINKS_INFORMATION) };
        if status == STATUS_BUFFER_OVERFLOW || status == STATUS_INFO_LENGTH_MISMATCH {
            let want = (head.BytesNeeded as usize).max(buf.len() * 16);
            if want > 64 << 20 {
                return None;
            }
            buf = vec![0; want.div_ceil(8)];
            continue;
        }
        if status < 0 {
            return None;
        }
        let mut out = Vec::new();
        let base = buf.as_ptr() as *const u8;
        let mut at = std::mem::offset_of!(FILE_LINKS_INFORMATION, Entry);
        for _ in 0..head.EntriesReturned {
            if at + size_of::<FILE_LINK_ENTRY_INFORMATION>() > size as usize {
                break;
            }
            // SAFETY: inside the buffer, and linked by NextEntryOffset.
            let e = unsafe { base.add(at).cast::<FILE_LINK_ENTRY_INFORMATION>() };
            let (next, parent) = unsafe { ((*e).NextEntryOffset, (*e).ParentFileId) };
            out.push(parent as u64);
            if next == 0 {
                break;
            }
            at += next as usize;
        }
        return Some(out);
    }
}

/// True space a file uses, asked of the file itself. Listings are out of date
/// for files still being written, and wrong for shrunken ones. For the former
/// it also gives the length of the contents.
pub fn child_size(parent: &Handle, name: &[u16], shrunken: bool) -> Option<(u64, Option<u64>)> {
    let h = open_at(parent, name, FILE_READ_ATTRIBUTES | SYNCHRONIZE, 0).ok()?;
    file_size(&h, shrunken)
}

/// The same for an open file.
pub fn file_size(h: &Handle, shrunken: bool) -> Option<(u64, Option<u64>)> {
    let size = |n: i64| n.max(0) as u64;
    unsafe {
        if shrunken {
            let mut i: FILE_COMPRESSION_INFO = zeroed();
            info(h, FileCompressionInfo, &mut i)?;
            Some((size(i.CompressedFileSize), None))
        } else {
            let mut i: FILE_STANDARD_INFO = zeroed();
            info(h, FileStandardInfo, &mut i)?;
            Some((size(i.AllocationSize), Some(size(i.EndOfFile))))
        }
    }
}

/// # Safety
/// `T` must be the plain structure Windows fills in for `class`.
unsafe fn info<T>(h: &Handle, class: FILE_INFO_BY_HANDLE_CLASS, out: &mut T) -> Option<()> {
    let size = size_of::<T>() as u32;
    (GetFileInformationByHandleEx(h.0, class, out as *mut T as *mut c_void, size) != 0)
        .then_some(())
}

/// One item from a folder listing. `name` borrows the listing buffer.
pub struct RawEntry<'a> {
    pub name: &'a [u16],
    pub attributes: u32,
    pub reparse_tag: u32,
    pub length: u64,
    pub allocated: u64,
    pub modified: i64,
    /// When it appeared on this drive, which for a copy is when it was copied.
    pub created: i64,
    /// Latest of created, written and otherwise changed.
    pub touched: i64,
    pub file_id: u64,
}

impl RawEntry<'_> {
    pub fn is_dir(&self) -> bool {
        self.attributes & FILE_ATTRIBUTE_DIRECTORY != 0
    }
    /// A junction, symlink or mounted volume. Its contents live elsewhere.
    pub fn is_link(&self) -> bool {
        self.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            && self.reparse_tag & NAME_SURROGATE != 0
    }
    /// Whether the listing may not carry the file's true size on disk: it is
    /// compressed or sparse, or has contents but claims to use no space, which
    /// is how files shrunk by Windows' newer compression show up.
    pub fn needs_exact_size(&self) -> bool {
        self.attributes & (FILE_ATTRIBUTE_COMPRESSED | FILE_ATTRIBUTE_SPARSE_FILE) != 0
            || (self.allocated == 0 && self.length > 0)
    }
}

/// 8-byte aligned buffer reused for every listing a worker makes.
pub struct ListBuffer(Vec<u64>);
impl Default for ListBuffer {
    fn default() -> Self {
        ListBuffer(vec![0; 8192])
    }
}

/// Calls `each` for every item in an open folder, excluding `.` and `..`.
pub fn list(
    dir: &Handle,
    buf: &mut ListBuffer,
    mut each: impl FnMut(RawEntry),
) -> Result<(), OpenError> {
    let size = (buf.0.len() * 8) as u32;
    let mut class = FileIdBothDirectoryRestartInfo;
    loop {
        let ok = unsafe {
            GetFileInformationByHandleEx(dir.0, class, buf.0.as_mut_ptr() as *mut c_void, size)
        };
        class = FileIdBothDirectoryInfo;
        if ok == 0 {
            return match unsafe { GetLastError() } {
                // ERROR_FILE_NOT_FOUND is how an empty drive root answers.
                ERROR_NO_MORE_FILES | ERROR_FILE_NOT_FOUND => Ok(()),
                e => Err(OpenError::from_win32(e)),
            };
        }
        let base = buf.0.as_ptr() as *const u8;
        let mut at = 0usize;
        loop {
            // SAFETY: Windows filled the buffer with a chain of these records,
            // each 8-byte aligned, linked by NextEntryOffset.
            let (info, name) = unsafe {
                let p = base.add(at) as *const FILE_ID_BOTH_DIR_INFO;
                let name = std::slice::from_raw_parts(
                    std::ptr::addr_of!((*p).FileName) as *const u16,
                    (*p).FileNameLength as usize / 2,
                );
                (&*p, name)
            };
            const DOT: u16 = b'.' as u16;
            if name != [DOT] && name != [DOT, DOT] {
                let reparse = info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0;
                each(RawEntry {
                    name,
                    attributes: info.FileAttributes,
                    // For reparse points Windows returns the tag in this field.
                    reparse_tag: if reparse { info.EaSize } else { 0 },
                    length: info.EndOfFile.max(0) as u64,
                    allocated: info.AllocationSize.max(0) as u64,
                    modified: info.LastWriteTime,
                    created: info.CreationTime,
                    touched: info
                        .CreationTime
                        .max(info.LastWriteTime)
                        .max(info.ChangeTime),
                    file_id: info.FileId as u64,
                });
            }
            if info.NextEntryOffset == 0 {
                break;
            }
            at += info.NextEntryOffset as usize;
        }
    }
}

/// True space used by a compressed or sparse file.
pub fn exact_size(path: &[u16]) -> Option<u64> {
    let p = verbatim(path);
    let mut high = 0u32;
    unsafe {
        SetLastError(0);
        let low = GetCompressedFileSizeW(p.as_ptr(), &mut high);
        if low == INVALID_FILE_SIZE && GetLastError() != 0 {
            return None;
        }
        Some((high as u64) << 32 | low as u64)
    }
}

/// Whether Windows would let this file or folder go right now. Asks for the
/// right to delete it and hands that back at once, so nothing changes.
pub fn may_delete(path: &[u16]) -> Result<(), OpenError> {
    let p = verbatim(path);
    let h = unsafe {
        CreateFileW(
            p.as_ptr(),
            DELETE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL,
            null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(OpenError::from_win32(unsafe { GetLastError() }));
    }
    drop(Handle(h));
    Ok(())
}

/// Whether a program or a library is running from this file. Windows lets go
/// of such a file when it is moved, so [`may_delete`] would not notice. Asks
/// for the right to change it and hands that back, so nothing changes.
pub fn is_running(path: &[u16]) -> bool {
    let p = verbatim(path);
    let h = unsafe {
        CreateFileW(
            p.as_ptr(),
            FILE_WRITE_DATA,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL,
            null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return unsafe { GetLastError() } == ERROR_SHARING_VIOLATION;
    }
    drop(Handle(h));
    false
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

pub fn join(parent: &[u16], name: &[u16]) -> Vec<u16> {
    let mut p = Vec::with_capacity(parent.len() + name.len() + 1);
    p.extend_from_slice(parent);
    if p.last() != Some(&(b'\\' as u16)) {
        p.push(b'\\' as u16);
    }
    p.extend_from_slice(name);
    p
}

/// Keeps scanning out of the way of whatever else the PC is doing.
pub fn lower_priority() {
    use windows_sys::Win32::System::Threading::*;
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
}

/// Whether a path is itself a junction, symlink or mounted volume. `None` if
/// it can't be checked.
pub fn is_link(path: &[u16]) -> Option<bool> {
    let p = verbatim(path);
    unsafe {
        let h = CreateFileW(
            p.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL,
            null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            return None;
        }
        let h = Handle(h);
        // Drives that can't hold links, such as exFAT, refuse to give a tag.
        let mut basic: FILE_BASIC_INFO = zeroed();
        info(&h, FileBasicInfo, &mut basic)?;
        if basic.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
            return Some(false);
        }
        let mut tag: FILE_ATTRIBUTE_TAG_INFO = zeroed();
        info(&h, FileAttributeTagInfo, &mut tag)?;
        Some(
            tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
                && tag.ReparseTag & NAME_SURROGATE != 0,
        )
    }
}

/// Puts this thread last in line for everything, the disk too. Only for threads
/// that end with their work.
pub fn stay_in_background() {
    use windows_sys::Win32::System::Threading::*;
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
}

/// Whether reading a file with these attributes would download it first.
pub fn is_online_only(attributes: u32) -> bool {
    const AWAY: u32 = FILE_ATTRIBUTE_OFFLINE
        | FILE_ATTRIBUTE_RECALL_ON_OPEN
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
    attributes & AWAY != 0
}

/// What one file says about itself, without reading what is in it.
#[derive(Clone, Copy, Debug)]
pub struct Looked {
    pub attributes: u32,
    reparse_tag: u32,
    /// Number of the drive it is on. With `id`, this tells files apart.
    pub volume: u32,
    pub id: u64,
    /// How many names it has. More than one means hard links.
    pub names: u32,
    pub length: u64,
    pub modified: i64,
    /// Where Windows' change log last mentions it, or zero without a log. Dates
    /// can be set to anything. This moves on with every change.
    pub logged: i64,
}

impl Looked {
    /// The same as [`RawEntry::is_link`].
    pub fn is_link(&self) -> bool {
        self.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            && self.reparse_tag & NAME_SURROGATE != 0
    }

    pub fn is_folder(&self) -> bool {
        self.attributes & FILE_ATTRIBUTE_DIRECTORY != 0 && !self.is_link()
    }
}

/// What a file, or a folder with all that is in it, comes to right now.
#[derive(Clone, Copy, Debug, Default)]
pub struct Weight {
    /// What it uses on the drive.
    pub bytes: u64,
    /// The same, or what the files hold if that is more. Files with gaps in
    /// them use less than they hold.
    pub most: u64,
    pub files: u64,
}

/// Adds everything up. Links are not followed.
pub fn weight(path: &[u16]) -> Weight {
    let Ok(what) = look(path) else {
        return Weight::default();
    };
    if !what.is_folder() {
        let bytes = exact_size(path).unwrap_or(what.length);
        return Weight {
            bytes,
            most: bytes.max(what.length),
            files: 1,
        };
    }
    let (mut stack, mut buf) = (vec![path.to_vec()], ListBuffer::default());
    let mut sum = Weight::default();
    while let Some(at) = stack.pop() {
        let Ok(dir) = open_dir(&at) else { continue };
        let _ = list(&dir, &mut buf, |e| {
            if !e.is_dir() {
                sum.bytes += e.allocated;
                sum.most += e.length.max(e.allocated);
                sum.files += 1;
            } else if !e.is_link() {
                stack.push(join(&at, e.name));
            }
        });
    }
    sum
}

/// Looks at a file itself, never at what it points to. Downloads nothing.
pub fn look(path: &[u16]) -> Result<Looked, OpenError> {
    let p = verbatim(path);
    unsafe {
        let h = CreateFileW(
            p.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL,
            null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            return Err(OpenError::from_win32(GetLastError()));
        }
        let h = Handle(h);
        look_at(h.0).ok_or_else(|| OpenError::from_win32(GetLastError()))
    }
}

/// The same for an open file.
pub(crate) fn look_at(file: HANDLE) -> Option<Looked> {
    unsafe {
        let mut i: BY_HANDLE_FILE_INFORMATION = zeroed();
        if GetFileInformationByHandle(file, &mut i) == 0 {
            return None;
        }
        // Not dropped, because the file is the caller's.
        let h = std::mem::ManuallyDrop::new(Handle(file));
        let mut basic: FILE_BASIC_INFO = zeroed();
        info(&h, FileBasicInfo, &mut basic)?;
        let mut tag: FILE_ATTRIBUTE_TAG_INFO = zeroed();
        if i.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            info(&h, FileAttributeTagInfo, &mut tag)?;
        }
        let join = |high: u32, low: u32| (high as u64) << 32 | low as u64;
        Some(Looked {
            attributes: i.dwFileAttributes,
            reparse_tag: tag.ReparseTag,
            volume: i.dwVolumeSerialNumber,
            id: join(i.nFileIndexHigh, i.nFileIndexLow),
            names: i.nNumberOfLinks,
            length: join(i.nFileSizeHigh, i.nFileSizeLow),
            modified: basic.LastWriteTime,
            logged: last_logged(&h).unwrap_or(0),
        })
    }
}

/// The place in the change log that the file itself notes. Needs no admin.
fn last_logged(h: &Handle) -> Option<i64> {
    use windows_sys::Win32::System::Ioctl::{FSCTL_READ_FILE_USN_DATA, USN_RECORD_V2};
    // Room for the record and the longest name.
    let mut buf = [0u64; 128];
    let mut got = 0;
    unsafe {
        let ok = windows_sys::Win32::System::IO::DeviceIoControl(
            h.0,
            FSCTL_READ_FILE_USN_DATA,
            null(),
            0,
            buf.as_mut_ptr() as *mut c_void,
            size_of_val(&buf) as u32,
            &mut got,
            null_mut(),
        );
        if ok == 0 || (got as usize) < size_of::<USN_RECORD_V2>() {
            return None;
        }
        // SAFETY: long enough, 8-byte aligned, and version 2 unless asked.
        let record = &*(buf.as_ptr() as *const USN_RECORD_V2);
        (record.MajorVersion == 2).then_some(record.Usn)
    }
}

/// When Windows last started, in Windows file time. No program can have held
/// a file open since before then.
pub fn started() -> i64 {
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;
    now() - unsafe { GetTickCount64() } as i64 * 10_000
}

/// Now, in Windows file time.
pub fn now() -> i64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |d| d.as_nanos() as i64 / 100) + 116_444_736_000_000_000
}

/// File names of every running program, in small letters.
pub fn running() -> Vec<String> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    let mut out = Vec::new();
    unsafe {
        let h = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if h == INVALID_HANDLE_VALUE {
            return out;
        }
        let h = Handle(h);
        let mut e: PROCESSENTRY32W = zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(h.0, &mut e);
        while more != 0 {
            let end = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            out.push(String::from_utf16_lossy(&e.szExeFile[..end]).to_lowercase());
            more = Process32NextW(h.0, &mut e);
        }
    }
    out
}

//! Which drives are connected, and what kind they are.

use crate::win::wide;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Diagnostics::Debug::{SetThreadErrorMode, SEM_FAILCRITICALERRORS};
use windows_sys::Win32::System::Ioctl::*;
use windows_sys::Win32::System::IO::DeviceIoControl;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    /// `C:\`
    pub root: String,
    /// Stays the same if Windows gives the drive another letter.
    pub id: String,
    pub label: String,
    pub file_system: String,
    pub total: u64,
    pub free: u64,
    /// Drives with the same number share one physical disk.
    pub disk: Option<u32>,
    /// A spinning disk, which slows down badly with many readers.
    pub spinning: bool,
}

impl Volume {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.free)
    }

    pub fn scan_options(&self) -> crate::ScanOptions {
        crate::ScanOptions {
            threads: if self.spinning {
                2
            } else {
                crate::scan::default_threads()
            },
            merge_hard_links: self.file_system == "NTFS",
        }
    }
}

const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;

/// Local drives that are ready to use, in letter order. Network drives, CDs
/// and empty card readers are left out.
pub fn list_volumes() -> Vec<Volume> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .filter_map(|i| volume(&format!("{}:\\", (b'A' + i) as char)))
        .collect()
}

pub fn volume(root: &str) -> Option<Volume> {
    let wroot: Vec<u16> = wide(root).into_iter().chain([0]).collect();
    unsafe {
        if !matches!(GetDriveTypeW(wroot.as_ptr()), DRIVE_FIXED | DRIVE_REMOVABLE)
            || stands_for_a_folder(&root[..2])
        {
            return None;
        }
        // No "insert a disk" pop-ups for empty readers.
        let mut old = 0;
        SetThreadErrorMode(SEM_FAILCRITICALERRORS, &mut old);
        let (mut label, mut fs, mut serial) = ([0u16; 261], [0u16; 261], 0u32);
        let ok = GetVolumeInformationW(
            wroot.as_ptr(),
            label.as_mut_ptr(),
            261,
            &mut serial,
            null_mut(),
            null_mut(),
            fs.as_mut_ptr(),
            261,
        );
        let (mut total, mut free) = (0u64, 0u64);
        let sized = GetDiskFreeSpaceExW(wroot.as_ptr(), null_mut(), &mut total, &mut free);
        SetThreadErrorMode(old, null_mut());
        if ok == 0 || sized == 0 {
            return None;
        }
        let id = match name_of(root) {
            Some(name) => name.chars().filter(|c| c.is_ascii_hexdigit()).collect(),
            None => format!("serial{serial:08x}"),
        };
        let (disk, spinning) = device(&root[..2]);
        Some(Volume {
            root: root.to_string(),
            id,
            label: text(&label),
            file_system: text(&fs),
            total,
            free,
            disk,
            spinning,
        })
    }
}

/// Windows' own name for a drive, such as `\\?\Volume{1234}\`.
pub(crate) fn name_of(root: &str) -> Option<String> {
    let root: Vec<u16> = wide(root).into_iter().chain([0]).collect();
    let mut name = [0u16; 64];
    let ok =
        unsafe { GetVolumeNameForVolumeMountPointW(root.as_ptr(), name.as_mut_ptr(), 64) } != 0;
    ok.then(|| text(&name))
}

/// A letter given to a folder with `subst`. What is on it already counts on
/// the drive that folder is on.
fn stands_for_a_folder(letter: &str) -> bool {
    let name: Vec<u16> = wide(letter).into_iter().chain([0]).collect();
    let mut target = [0u16; 1024];
    let n = unsafe { QueryDosDeviceW(name.as_ptr(), target.as_mut_ptr(), 1024) };
    n > 0 && text(&target).starts_with("\\??\\")
}

fn text(buf: &[u16]) -> String {
    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())])
}

/// Physical disk number, and whether moving around it is slow.
fn device(letter: &str) -> (Option<u32>, bool) {
    let path: Vec<u16> = wide(&format!("\\\\.\\{letter}"))
        .into_iter()
        .chain([0])
        .collect();
    unsafe {
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
        // Asking about a drive, rather than reading it, needs no rights.
        let h = CreateFileW(
            path.as_ptr(),
            0,
            share,
            null(),
            OPEN_EXISTING,
            0,
            null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            return (None, false);
        }
        let mut n = 0u32;
        let mut number: STORAGE_DEVICE_NUMBER = zeroed();
        let got_number = DeviceIoControl(
            h,
            IOCTL_STORAGE_GET_DEVICE_NUMBER,
            null(),
            0,
            &mut number as *mut _ as *mut _,
            size_of::<STORAGE_DEVICE_NUMBER>() as u32,
            &mut n,
            null_mut(),
        ) != 0;
        let mut query: STORAGE_PROPERTY_QUERY = zeroed();
        query.PropertyId = StorageDeviceSeekPenaltyProperty;
        query.QueryType = PropertyStandardQuery;
        let mut seek: DEVICE_SEEK_PENALTY_DESCRIPTOR = zeroed();
        let got_seek = DeviceIoControl(
            h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            &query as *const _ as *const _,
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            &mut seek as *mut _ as *mut _,
            size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32,
            &mut n,
            null_mut(),
        ) != 0;
        CloseHandle(h);
        (
            got_number.then_some(number.DeviceNumber),
            got_seek && seek.IncursSeekPenalty,
        )
    }
}

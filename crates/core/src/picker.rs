//! Windows' own window for choosing a folder.

use crate::recycle::Com;
use windows::core::HSTRING;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;

/// Waits until the user chose a folder, or returns `None` if they did not.
/// `owner` is the window it belongs to. Use a thread of its own.
pub fn pick_folder(owner: isize, title: &str) -> Option<String> {
    let _com = Com::start().ok()?;
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        let only_folders = FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
        d.SetOptions(d.GetOptions().ok()? | only_folders).ok()?;
        d.SetTitle(&HSTRING::from(title)).ok()?;
        d.Show(Some(HWND(owner as _))).ok()?;
        let name = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as _));
        path
    }
}

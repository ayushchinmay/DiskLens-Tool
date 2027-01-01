//! Reads where a shortcut leads, without following it.

use crate::recycle::Com;
use windows::core::{Interface, HSTRING};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_ALL, STGM_READ};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink, SLGP_RAWPATH};

pub struct Reader {
    link: IShellLinkW,
    _com: Com,
}

impl Reader {
    pub fn new() -> Option<Reader> {
        let com = Com::start().ok()?;
        let link = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_ALL) }.ok()?;
        Some(Reader { link, _com: com })
    }

    /// The program or folder a `.lnk` file opens. Nothing if it isn't a plain
    /// path, such as with Store apps.
    pub fn target(&self, file: &str) -> Option<String> {
        let mut path = [0u16; 1024];
        unsafe {
            let note: IPersistFile = self.link.cast().ok()?;
            note.Load(&HSTRING::from(file), STGM_READ).ok()?;
            let raw = SLGP_RAWPATH.0 as u32;
            self.link
                .GetPath(&mut path, std::ptr::null_mut(), raw)
                .ok()?;
        }
        let end = path.iter().position(|&c| c == 0)?;
        let text = String::from_utf16_lossy(&path[..end]);
        (text.get(1..3) == Some(":\\")).then_some(text)
    }
}

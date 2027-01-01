//! The registry, where Windows and apps keep their notes. Reading it, and taking
//! an app's notes out of it, always with a backup that can be put back.

use crate::win::wide;
use std::io::Write;
use std::path::Path;
use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows_sys::Win32::Storage::FileSystem::DELETE;
use windows_sys::Win32::System::Registry::*;

/// Whose notes: this user's, or everyone's. Those of old 32-bit programs are
/// kept apart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Hive {
    #[default]
    User,
    All,
    Old,
}

impl Hive {
    fn at(self) -> (HKEY, u32) {
        match self {
            Hive::User => (HKEY_CURRENT_USER, 0),
            Hive::All => (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY),
            Hive::Old => (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY),
        }
    }
}

/// A key with everything in it, or just one of its values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub hive: Hive,
    pub key: String,
    pub value: Option<String>,
}

impl std::fmt::Display for Note {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let short = self
            .key
            .get(..8)
            .filter(|s| s.eq_ignore_ascii_case(SOFTWARE));
        let rest = short.map_or(self.key.as_str(), |_| &self.key[8..]);
        match (self.hive, short) {
            (Hive::User, Some(_)) => write!(f, "HKCU\\Software{rest}")?,
            (Hive::All, Some(_)) => write!(f, "HKLM\\SOFTWARE{rest}")?,
            (Hive::Old, Some(_)) => write!(f, "HKLM\\SOFTWARE\\WOW6432Node{rest}")?,
            (Hive::User, None) => write!(f, "HKCU\\{rest}")?,
            (_, None) => write!(f, "HKLM\\{rest}")?,
        }
        match &self.value {
            Some(v) => write!(f, ", {v}"),
            None => Ok(()),
        }
    }
}

pub(crate) const SOFTWARE: &str = "Software";

pub(crate) struct Key(HKEY);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Value {
    pub name: String,
    pub kind: u32,
    pub data: Vec<u8>,
}

impl Value {
    /// What it says, if it is text.
    pub fn text(&self) -> Option<String> {
        matches!(self.kind, REG_SZ | REG_EXPAND_SZ | REG_MULTI_SZ).then(|| {
            let (pairs, _) = self.data.as_chunks::<2>();
            let text: Vec<u16> = pairs.iter().map(|p| u16::from_le_bytes(*p)).collect();
            String::from_utf16_lossy(&text).trim_matches('\0').into()
        })
    }
}

fn ended(text: &str) -> Vec<u16> {
    let mut text = wide(text);
    text.push(0);
    text
}

impl Key {
    pub fn open(hive: Hive, path: &str) -> Option<Key> {
        Key::open_for(hive, path, KEY_READ).ok()
    }

    fn open_for(hive: Hive, path: &str, rights: u32) -> Result<Key, u32> {
        let (top, view) = hive.at();
        Key::open_in(top, path, rights | view)
    }

    /// One of its children. The same view goes for those.
    pub fn child(&self, path: &str) -> Option<Key> {
        Key::open_in(self.0, path, KEY_READ).ok()
    }

    fn open_in(parent: HKEY, path: &str, rights: u32) -> Result<Key, u32> {
        let mut key: HKEY = std::ptr::null_mut();
        // A key can be a link to another one. That one is not meant then.
        let itself = REG_OPTION_OPEN_LINK * (rights & DELETE != 0) as u32;
        let r = unsafe { RegOpenKeyExW(parent, ended(path).as_ptr(), itself, rights, &mut key) };
        match r {
            ERROR_SUCCESS => Ok(Key(key)),
            r => Err(r),
        }
    }

    pub fn children(&self) -> Vec<String> {
        self.list_children().0
    }

    /// The names of its children, and whether those are all.
    fn list_children(&self) -> (Vec<String>, bool) {
        let mut out = Vec::new();
        loop {
            // 255 is the longest name Windows allows here.
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            let r = unsafe {
                RegEnumKeyExW(
                    self.0,
                    out.len() as u32,
                    name.as_mut_ptr(),
                    &mut len,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if r != ERROR_SUCCESS {
                return (out, r == ERROR_NO_MORE_ITEMS);
            }
            out.push(String::from_utf16_lossy(&name[..len as usize]));
        }
    }

    /// Every value exactly as it is, or nothing if one can't be read.
    pub fn values(&self) -> Option<Vec<Value>> {
        let mut out = Vec::new();
        // 16383 is the longest name Windows allows here.
        let (mut name, mut data) = (vec![0u16; 16_384], vec![0u8; 4096]);
        loop {
            let (mut len, mut bytes) = (name.len() as u32, data.len() as u32);
            let mut kind = 0;
            let r = unsafe {
                RegEnumValueW(
                    self.0,
                    out.len() as u32,
                    name.as_mut_ptr(),
                    &mut len,
                    std::ptr::null(),
                    &mut kind,
                    data.as_mut_ptr(),
                    &mut bytes,
                )
            };
            match r {
                ERROR_SUCCESS => out.push(Value {
                    name: String::from_utf16(&name[..len as usize]).ok()?,
                    kind,
                    data: data[..bytes as usize].to_vec(),
                }),
                ERROR_MORE_DATA if bytes as usize > data.len() => data.resize(bytes as usize, 0),
                ERROR_NO_MORE_ITEMS => return Some(out),
                _ => return None,
            }
        }
    }

    pub fn value(&self, name: &str) -> Option<Value> {
        let all = self.values()?;
        all.into_iter().find(|v| v.name.eq_ignore_ascii_case(name))
    }

    fn get(&self, name: &str, kinds: u32) -> Option<Vec<u16>> {
        let name = ended(name);
        let mut bytes = 0u32;
        let ask = |out: *mut u16, bytes: &mut u32| unsafe {
            RegGetValueW(
                self.0,
                std::ptr::null(),
                name.as_ptr(),
                kinds,
                std::ptr::null_mut(),
                out as _,
                bytes,
            )
        };
        if ask(std::ptr::null_mut(), &mut bytes) != ERROR_SUCCESS || bytes == 0 {
            return None;
        }
        let mut out = vec![0u16; (bytes as usize).div_ceil(2) + 1];
        bytes = out.len() as u32 * 2;
        (ask(out.as_mut_ptr(), &mut bytes) == ERROR_SUCCESS).then_some(out)
    }

    /// A text, with `%names%` in it filled in.
    pub fn text(&self, name: &str) -> String {
        self.get(name, RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ)
            .map_or(String::new(), |t| until_nul(&t).trim().to_string())
    }

    pub fn number(&self, name: &str) -> Option<u32> {
        let v = self.get(name, RRF_RT_REG_DWORD)?;
        Some(v[0] as u32 | (v[1] as u32) << 16)
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

pub(crate) fn until_nul(text: &[u16]) -> String {
    let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

// ---- a copy ----

/// Keys with their values. A parent always comes before its children.
type Keys = Vec<(String, Vec<Value>)>;

const DENIED: &str = "Windows doesn't allow changing it.";
const ODD: &str = "It can't be backed up, so it was left alone.";

/// Everything in `note`, if all of it can be read.
pub(crate) fn read(note: &Note) -> Result<Keys, String> {
    copy(note, KEY_READ)
}

fn copy(note: &Note, rights: u32) -> Result<Keys, String> {
    // Far more than any app's settings. It all has to fit into one file.
    const MOST: usize = 32 << 20;
    let mut out = Keys::new();
    let mut size = 0;
    let mut next = vec![note.key.clone()];
    while let Some(path) = next.pop() {
        let key = Key::open_for(note.hive, &path, rights).map_err(|_| DENIED)?;
        let mut values = key.values().ok_or(ODD)?;
        if let Some(name) = &note.value {
            values.retain(|v| v.name.eq_ignore_ascii_case(name));
            if values.is_empty() {
                return Err("It is already gone.".into());
            }
            return Ok(vec![(path, values)]);
        }
        let (children, all) = key.list_children();
        size += values.iter().map(|v| v.data.len() + 64).sum::<usize>() + 64;
        if !all || size > MOST || values.iter().any(|v| v.kind == REG_LINK) {
            return Err(ODD.into());
        }
        next.extend(children.iter().map(|c| format!("{path}\\{c}")));
        out.push((path, values));
    }
    Ok(out)
}

const HEAD: &str = "Windows Registry Editor Version 5.00";
const TOP: &str = "HKEY_CURRENT_USER\\";

/// The way Windows itself writes these, so that it can read the file too.
fn to_text(all: &Keys) -> Result<String, String> {
    use std::fmt::Write;
    let names = all
        .iter()
        .flat_map(|(k, v)| v.iter().map(|v| &v.name).chain([k]));
    if names.flat_map(|n| n.chars()).any(char::is_control) {
        return Err(ODD.into());
    }
    let mut out = format!("{HEAD}\r\n");
    for (key, values) in all {
        let _ = write!(out, "\r\n[{TOP}{key}]\r\n");
        for v in values {
            if v.name.is_empty() {
                out.push('@');
            } else {
                let name = v.name.replace('\\', "\\\\").replace('"', "\\\"");
                let _ = write!(out, "\"{name}\"");
            }
            let _ = write!(out, "=hex({:x}):", v.kind);
            for (n, b) in v.data.iter().enumerate() {
                let _ = write!(out, "{}{b:02x}", if n > 0 { "," } else { "" });
            }
            out.push_str("\r\n");
        }
    }
    Ok(out)
}

fn from_text(text: &str) -> Option<Keys> {
    let mut lines = text.lines().filter(|l| !l.is_empty());
    (lines.next()? == HEAD).then_some(())?;
    let mut out = Keys::new();
    for line in lines {
        if let Some(key) = line.strip_prefix('[') {
            let key = key.strip_suffix(']')?.strip_prefix(TOP)?;
            out.push((key.to_string(), Vec::new()));
            continue;
        }
        let (name, rest) = match line.strip_prefix('@') {
            Some(rest) => (String::new(), rest),
            None => {
                let (mut name, mut at) = (String::new(), line.strip_prefix('"')?.chars());
                loop {
                    match at.next()? {
                        '"' => break,
                        '\\' => name.push(at.next()?),
                        c => name.push(c),
                    }
                }
                (name, at.as_str())
            }
        };
        let (kind, data) = rest.strip_prefix("=hex(")?.split_once("):")?;
        let bytes = data.split(',').filter(|b| !b.is_empty());
        out.last_mut()?.1.push(Value {
            name,
            kind: u32::from_str_radix(kind, 16).ok()?,
            data: bytes
                .map(|b| u8::from_str_radix(b, 16).ok())
                .collect::<Option<_>>()?,
        });
    }
    Some(out)
}

fn save(all: &Keys, file: &Path) -> Result<(), String> {
    let text = to_text(all)?;
    let mut bytes = b"\xff\xfe".to_vec();
    bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    let write = || {
        let mut f = std::fs::File::create_new(file)?;
        f.write_all(&bytes)?;
        f.sync_all()
    };
    write().map_err(|e: std::io::Error| format!("The backup could not be saved: {e}"))?;
    // Only what can be read back is a backup.
    match load(file) {
        Ok(back) if back == *all => Ok(()),
        _ => Err("The backup could not be read back, so nothing was removed.".into()),
    }
}

fn load(file: &Path) -> Result<Keys, String> {
    let bytes = std::fs::read(file).map_err(|e| format!("The backup can't be read: {e}"))?;
    let (pairs, _) = bytes.as_chunks::<2>();
    let text: Vec<u16> = pairs.iter().map(|p| u16::from_le_bytes(*p)).collect();
    let text = String::from_utf16(&text).ok();
    let all = text.and_then(|t| from_text(t.strip_prefix('\u{feff}')?));
    all.ok_or("The backup is damaged.".into())
}

// ---- taking notes out, and putting them back ----

/// Removes these notes of this user after copying them all to a new `file`.
/// Returns how it went for each. On an error nothing was removed.
pub fn take_out(notes: &[Note], file: &Path) -> Result<Vec<Result<(), String>>, String> {
    let rights = KEY_READ | DELETE | KEY_SET_VALUE;
    let copies: Vec<Result<Keys, String>> = notes
        .iter()
        .map(|n| match n.hive {
            Hive::User => copy(n, rights),
            _ => Err("Only an administrator can remove it.".into()),
        })
        // One that can't be written down must not stop the others.
        .map(|c| c.and_then(|c| to_text(&c).map(|_| c)))
        .collect();
    let all: Keys = copies.iter().flatten().flatten().cloned().collect();
    if all.is_empty() {
        return Ok(copies.into_iter().map(|c| c.map(|_| ())).collect());
    }
    if let Err(why) = save(&all, file) {
        let _ = std::fs::remove_file(file);
        return Err(why);
    }
    let remove = |(note, copy): (&Note, Result<Keys, String>)| {
        let copy = copy?;
        let gone = match &note.value {
            Some(name) => unset(&note.key, name),
            // From the inside out. Anything new in there makes this fail.
            None => copy.iter().rev().try_for_each(|(key, _)| delete(key)),
        };
        gone.map_err(|code| {
            let why = std::io::Error::from_raw_os_error(code as i32);
            match restore(&copy) {
                Ok(_) => format!("Windows would not remove it, so it was left as it was: {why}"),
                Err(_) => format!("Windows would not remove all of it: {why}"),
            }
        })
    };
    let done: Vec<_> = notes.iter().zip(copies).map(remove).collect();
    if done.iter().all(Result::is_err) {
        let _ = std::fs::remove_file(file);
    }
    Ok(done)
}

fn unset(key: &str, name: &str) -> Result<(), u32> {
    let key = Key::open_for(Hive::User, key, KEY_SET_VALUE)?;
    match unsafe { RegDeleteValueW(key.0, ended(name).as_ptr()) } {
        ERROR_SUCCESS => Ok(()),
        r => Err(r),
    }
}

fn delete(key: &str) -> Result<(), u32> {
    match unsafe { RegDeleteKeyExW(HKEY_CURRENT_USER, ended(key).as_ptr(), 0, 0) } {
        ERROR_SUCCESS => Ok(()),
        r => Err(r),
    }
}

/// Puts back what [`take_out`] wrote to `file`. Never replaces anything: what
/// is there again with something else in it stays. Returns how many of those.
pub fn put_back(file: &Path) -> Result<usize, String> {
    let all = load(file)?;
    restore(&all).map_err(|code| {
        let why = std::io::Error::from_raw_os_error(code as i32);
        format!("Windows would not put all of it back: {why}")
    })
}

fn restore(all: &Keys) -> Result<usize, u32> {
    let mut newer = 0;
    for (path, values) in all {
        let mut raw: HKEY = std::ptr::null_mut();
        let r = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                ended(path).as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_SET_VALUE,
                std::ptr::null(),
                &mut raw,
                std::ptr::null_mut(),
            )
        };
        if r != ERROR_SUCCESS {
            return Err(r);
        }
        let key = Key(raw);
        let have = key.values().unwrap_or_default();
        for v in values {
            match have.iter().find(|h| h.name.eq_ignore_ascii_case(&v.name)) {
                Some(h) if h == v => {}
                Some(_) => newer += 1,
                None => {
                    let (name, len) = (ended(&v.name), v.data.len() as u32);
                    // Windows looks past the end of a text that has no zero
                    // there, and adds one if it finds one. So it finds none.
                    let data = [&v.data[..], &[1; 4]].concat();
                    let r = unsafe {
                        RegSetValueExW(key.0, name.as_ptr(), 0, v.kind, data.as_ptr(), len)
                    };
                    if r != ERROR_SUCCESS {
                        return Err(r);
                    }
                }
            }
        }
    }
    Ok(newer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A corner of the registry for one test, and a file for its backup.
    struct Corner(String, PathBuf);
    impl Corner {
        fn new(name: &str) -> Self {
            let name = format!("DiskLens test {name} {}", std::process::id());
            let file = std::env::temp_dir().join(format!("{name}.reg"));
            let _ = std::fs::remove_file(&file);
            Corner(format!("Software\\{name}"), file)
        }
        fn key(&self, rest: &str) -> Note {
            Note {
                hive: Hive::User,
                key: format!("{}{rest}", self.0),
                value: None,
            }
        }
        fn fill(&self) -> Keys {
            let v = |name: &str, kind, data: &[u8]| Value {
                name: name.into(),
                kind,
                data: data.into(),
            };
            let big: Vec<u8> = (0..200_000u32).map(|n| (n * 7) as u8).collect();
            let all = vec![
                (
                    self.0.clone(),
                    vec![v("", REG_SZ, b"a\0\0\0"), v("n", REG_DWORD, &[1, 2, 3, 4])],
                ),
                (
                    format!("{}\\In [side] é", self.0),
                    vec![
                        v("q\"uo\\te=x", REG_EXPAND_SZ, b"%\0T\0%\0\0\0"),
                        v("no end", REG_SZ, b"a\0b\0"),
                        v("odd", REG_SZ, b"a\0b"),
                        v("none", REG_NONE, b""),
                        v("big", REG_BINARY, &big),
                        v("many", REG_MULTI_SZ, b"a\0\0\0b\0\0\0\0\0"),
                        v("own kind", 0x1234_5678, b"x"),
                    ],
                ),
                (format!("{}\\In [side] é\\Empty", self.0), Vec::new()),
            ];
            assert_eq!(restore(&all), Ok(0));
            all
        }
    }
    impl Drop for Corner {
        fn drop(&mut self) {
            unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, ended(&self.0).as_ptr()) };
            let _ = std::fs::remove_file(&self.1);
        }
    }

    #[test]
    fn everything_comes_back_as_it_was() {
        let c = Corner::new("whole");
        let all = c.fill();
        let sorted = |note: &Note| {
            let mut all = read(note).unwrap();
            all.iter_mut()
                .for_each(|k| k.1.sort_by(|a, b| a.name.cmp(&b.name)));
            all
        };
        let before = sorted(&c.key(""));
        assert_eq!(before.len(), all.len());
        assert_eq!(take_out(&[c.key("")], &c.1).unwrap(), [Ok(())]);
        assert!(Key::open(Hive::User, &c.0).is_none());
        assert_eq!(put_back(&c.1), Ok(0));
        assert_eq!(sorted(&c.key("")), before);

        // Windows' own tool reads the same file.
        delete_all(&c.0);
        let mut tool = std::process::Command::new("reg.exe");
        assert!(tool
            .arg("import")
            .arg(&c.1)
            .output()
            .unwrap()
            .status
            .success());
        // It may end a text that had no end, which is all that can differ.
        let trimmed = |mut all: Keys| {
            let texts = all.iter_mut().flat_map(|k| &mut k.1);
            for v in texts.filter(|v| v.name == "no end" || v.name == "odd") {
                v.data.truncate(3);
            }
            all
        };
        assert_eq!(trimmed(sorted(&c.key(""))), trimmed(before));
    }

    fn delete_all(key: &str) {
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, ended(key).as_ptr()) };
        assert!(Key::open(Hive::User, key).is_none());
    }

    #[test]
    fn one_value_goes_and_the_rest_stays() {
        let c = Corner::new("value");
        c.fill();
        let one = Note {
            value: Some("N".into()),
            ..c.key("")
        };
        let missing = Note {
            value: Some("no such".into()),
            ..c.key("")
        };
        let done = take_out(&[missing, one.clone()], &c.1).unwrap();
        assert!(done[0].is_err() && done[1].is_ok());
        let key = Key::open(Hive::User, &c.0).unwrap();
        assert!(key.number("n").is_none() && key.text("") == "a" && key.children().len() == 1);
        // A new one that the app made since is not replaced.
        let newer = vec![(
            c.0.clone(),
            vec![Value {
                name: "n".into(),
                kind: REG_DWORD,
                data: vec![9, 0, 0, 0],
            }],
        )];
        assert_eq!(restore(&newer), Ok(0));
        assert_eq!(put_back(&c.1), Ok(1));
        assert_eq!(key.number("n"), Some(9));
    }

    #[test]
    fn nothing_goes_without_a_backup() {
        let c = Corner::new("backup");
        c.fill();
        std::fs::write(&c.1, "something else").unwrap();
        assert!(take_out(&[c.key("")], &c.1).is_err());
        assert_eq!(read(&c.key("")).unwrap().len(), 3);
        // Another user's or everyone's notes are not for this.
        let all = Note {
            hive: Hive::All,
            ..c.key("")
        };
        let nowhere = std::env::temp_dir().join("no such folder\\x.reg");
        assert!(take_out(&[all], &nowhere).unwrap()[0].is_err());
        assert!(take_out(&[c.key("")], &nowhere).is_err());
        assert_eq!(read(&c.key("")).unwrap().len(), 3);
    }

    #[test]
    fn a_damaged_backup_is_refused() {
        let c = Corner::new("damaged");
        let all = c.fill();
        let text = to_text(&all).unwrap();
        assert_eq!(from_text(&text).unwrap(), all);
        for bad in [
            text.replace("Version 5.00", "Version 9"),
            text.replace("HKEY_CURRENT_USER", "HKEY_LOCAL_MACHINE"),
            text.replace("hex(4):01", "hex(4):zz"),
            text.replace("\"n\"=", "n="),
        ] {
            assert!(from_text(&bad).is_none());
        }
        let control = vec![("Software\\a\nb".to_string(), Vec::new())];
        assert!(to_text(&control).is_err());
    }

    #[test]
    fn says_where_a_note_is() {
        let note = |hive, key: &str, value: Option<&str>| {
            Note {
                hive,
                key: key.into(),
                value: value.map(Into::into),
            }
            .to_string()
        };
        assert_eq!(note(Hive::User, "Software\\A", None), "HKCU\\Software\\A");
        assert_eq!(
            note(Hive::Old, "SOFTWARE\\A", Some("b")),
            "HKLM\\SOFTWARE\\WOW6432Node\\A, b"
        );
    }
}

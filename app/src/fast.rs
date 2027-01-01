//! The faster scan. Windows lets only an administrator read a drive's file
//! table, and the window should never be one. So this starts a second DiskLens
//! that Windows asks the user about. It has no window, reads the tables of the
//! drives it is asked for, hands back what it found, and ends. It never writes
//! to a drive.
//!
//! The two talk through a pipe with a name nobody can guess, which only this
//! user and administrators may open.

use disklens_core::index::{self, ScanInfo};
use disklens_core::table::{self, TableError};
use disklens_core::{volume, win, Progress, Tree, Volume};
use std::cell::Cell;
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::Authorization::*;
use windows_sys::Win32::Security::Cryptography::*;
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Pipes::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::System::IO::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Tells a second DiskLens what it is for.
const FLAG: &str = "--read-file-tables";
const PIPE: &str = r"\\.\pipe\disklens-";

/// In place of a drive letter: stop reading the one you are at.
const STOP: u8 = 0;

const PROGRESS: u8 = 1;
const TREE: u8 = 2;
const PROBLEM: u8 = 3;
/// More than any drive's folders could take up.
const MOST: u32 = 2 << 30;
/// How long the helper gets to stop when asked.
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq, Eq)]
pub enum Fault {
    /// The user said no when Windows asked.
    Refused,
    Cancelled,
    /// Try the normal scan instead.
    Failed(String),
}

fn failed(what: &str) -> Fault {
    let code = unsafe { GetLastError() };
    Fault::Failed(format!("{what} (error {code})"))
}

pub struct Owned(HANDLE);
// Only ever used by one thread at a time.
unsafe impl Send for Owned {}
impl Owned {
    /// For a program: whether it is still open.
    pub fn is_running(&self) -> bool {
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_TIMEOUT }
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// The window's end: a helper that Windows has made an administrator.
pub struct Helper {
    pipe: Owned,
    process: Owned,
    /// Signalled when a read or write on the pipe is done.
    event: Owned,
    /// It did not stop when asked, so its next words could be about anything.
    lost: Cell<bool>,
}

impl Helper {
    /// Asks Windows to ask the user. Waits for their answer.
    pub fn start(owner: isize) -> Result<Helper, Fault> {
        let mut secret = [0u8; 16];
        let flags = BCRYPT_USE_SYSTEM_PREFERRED_RNG;
        if unsafe { BCryptGenRandom(null_mut(), secret.as_mut_ptr(), 16, flags) } != 0 {
            return Err(failed("No random name"));
        }
        let secret: String = secret.iter().map(|b| format!("{b:02x}")).collect();
        let pipe = make_pipe(&format!("{PIPE}{secret}"))?;
        let event = Owned(unsafe { CreateEventW(null(), 1, 0, null()) });
        if event.0.is_null() {
            return Err(failed("No event"));
        }
        let process = run_as_admin(owner, &format!("{FLAG} {secret}"))?;
        let h = Helper {
            pipe,
            process,
            event,
            lost: Cell::new(false),
        };
        h.meet()?;
        Ok(h)
    }

    /// Waits for the helper to call, and makes sure that it is the helper.
    fn meet(&self) -> Result<(), Fault> {
        self.wait(&|| false, |o| unsafe { ConnectNamedPipe(self.pipe.0, o) })?;
        let mut who = 0;
        let known = unsafe { GetNamedPipeClientProcessId(self.pipe.0, &mut who) } != 0;
        if !known || who != unsafe { GetProcessId(self.process.0) } {
            return Err(Fault::Failed("Something else answered.".into()));
        }
        Ok(())
    }

    /// Starts something on the pipe and waits until it is done, or until
    /// `give_up`. Returns how many bytes went through.
    fn wait(
        &self,
        give_up: &dyn Fn() -> bool,
        start: impl FnOnce(*mut OVERLAPPED) -> i32,
    ) -> Result<u32, Fault> {
        // Here as well, since news can come in faster than the wait below ends.
        if give_up() {
            return Err(Fault::Cancelled);
        }
        unsafe {
            let mut o: OVERLAPPED = std::mem::zeroed();
            o.hEvent = self.event.0;
            ResetEvent(self.event.0);
            if start(&mut o) == 0 {
                match GetLastError() {
                    ERROR_IO_PENDING => {}
                    ERROR_PIPE_CONNECTED => return Ok(0),
                    _ => return Err(failed("The scan stopped early")),
                }
            }
            let both = [self.event.0, self.process.0];
            let stop = loop {
                match WaitForMultipleObjects(2, both.as_ptr(), 0, 150) {
                    WAIT_OBJECT_0 => break None,
                    WAIT_TIMEOUT if give_up() => break Some(Fault::Cancelled),
                    WAIT_TIMEOUT => {}
                    // It ended, maybe with its last words still in the pipe.
                    _ if WaitForSingleObject(self.event.0, 300) == WAIT_OBJECT_0 => break None,
                    _ => break Some(Fault::Failed("The scan stopped early.".into())),
                }
            };
            // `o` must outlive whatever Windows is still doing with it.
            if stop.is_some() {
                CancelIoEx(self.pipe.0, &o);
            }
            let mut n = 0;
            let ok = GetOverlappedResult(self.pipe.0, &o, &mut n, 1);
            match stop {
                Some(s) => Err(s),
                None if ok == 0 => Err(failed("The scan stopped early")),
                None => Ok(n),
            }
        }
    }

    fn take(&self, give_up: &dyn Fn() -> bool, out: &mut [u8]) -> Result<(), Fault> {
        let mut done = 0;
        while done < out.len() {
            let rest = &mut out[done..];
            let most = rest.len().min(1 << 20) as u32;
            let n = self.wait(give_up, |o| unsafe {
                ReadFile(self.pipe.0, rest.as_mut_ptr(), most, null_mut(), o)
            })?;
            if n == 0 {
                return Err(Fault::Failed("The scan stopped early.".into()));
            }
            done += n as usize;
        }
        Ok(())
    }

    fn say(&self, word: u8) -> Result<(), Fault> {
        self.wait(&|| false, |o| unsafe {
            WriteFile(self.pipe.0, &word, 1, null_mut(), o)
        })
        .map(|_| ())
    }

    /// Reads one drive's table. If the user stops it, the helper is told and
    /// heard out, so that it can go on with the next drive.
    pub fn read(&self, root: &str, progress: &Progress) -> Result<Tree, Fault> {
        if self.lost.get() {
            return Err(Fault::Failed("The scan stopped early.".into()));
        }
        let told: Cell<Option<Instant>> = Cell::new(None);
        let give_up = || told.get().is_some_and(|at| at.elapsed() > PATIENCE);
        self.say(root.as_bytes().first().copied().unwrap_or(b'?'))?;
        let got = self.listen(root, progress, &told, &give_up);
        match got {
            Err(Fault::Cancelled) => {
                self.lost.set(true);
                got
            }
            _ if told.get().is_some() => Err(Fault::Cancelled),
            _ => got,
        }
    }

    fn listen(
        &self,
        root: &str,
        progress: &Progress,
        told: &Cell<Option<Instant>>,
        give_up: &dyn Fn() -> bool,
    ) -> Result<Tree, Fault> {
        loop {
            if progress.cancel.load(Relaxed) && told.get().is_none() {
                told.set(Some(Instant::now()));
                self.say(STOP)?;
            }
            let mut head = [0u8; 5];
            self.take(give_up, &mut head)?;
            let len = u32::from_le_bytes(head[1..].try_into().unwrap());
            if len > MOST {
                return Err(Fault::Failed("The answer made no sense.".into()));
            }
            let mut body = vec![0u8; len as usize];
            self.take(give_up, &mut body)?;
            match head[0] {
                PROGRESS if len == 24 => {
                    let n = |i: usize| u64::from_le_bytes(body[i..i + 8].try_into().unwrap());
                    progress.files.store(n(0), Relaxed);
                    progress.dirs.store(n(8), Relaxed);
                    progress.bytes.store(n(16), Relaxed);
                }
                TREE => {
                    let tree = index::from_bytes(&body).map(|t| t.1);
                    let fits = |t: &Tree| t.root == win::wide(root);
                    return tree
                        .filter(fits)
                        .ok_or(Fault::Failed("The answer was damaged.".into()));
                }
                PROBLEM => return Err(Fault::Failed(String::from_utf8_lossy(&body).into())),
                _ => return Err(Fault::Failed("The answer made no sense.".into())),
            }
        }
    }
}

fn make_pipe(name: &str) -> Result<Owned, Fault> {
    let name: Vec<u16> = win::wide(name).into_iter().chain([0]).collect();
    // Its maker and administrators, and nobody else.
    let who: Vec<u16> = win::wide("D:P(A;;GA;;;OW)(A;;GA;;;BA)\0");
    unsafe {
        let mut rights = null_mut();
        let made = ConvertStringSecurityDescriptorToSecurityDescriptorW(
            who.as_ptr(),
            SDDL_REVISION_1,
            &mut rights,
            null_mut(),
        );
        if made == 0 {
            return Err(failed("No pipe rights"));
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: rights,
            bInheritHandle: 0,
        };
        let pipe = CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            64,
            1 << 20,
            0,
            &attributes,
        );
        let result = match pipe {
            INVALID_HANDLE_VALUE => Err(failed("No pipe")),
            p => Ok(Owned(p)),
        };
        LocalFree(rights as _);
        result
    }
}

/// Starts this same program again, after Windows has asked the user.
fn run_as_admin(owner: isize, words: &str) -> Result<Owned, Fault> {
    let me = std::env::current_exe().map_err(|e| Fault::Failed(e.to_string()))?;
    let started = launch(owner, "runas", &me.to_string_lossy(), words, "")?;
    started.ok_or_else(|| Fault::Failed("Windows would not start it.".into()))
}

/// Starts a program the way File Explorer does, so that Windows can ask for
/// permission in front of the window `owner`. Returns nothing if there is no
/// program to wait for.
pub fn launch(
    owner: isize,
    verb: &str,
    file: &str,
    words: &str,
    folder: &str,
) -> Result<Option<Owned>, Fault> {
    // Windows may use COM for the question it asks.
    let _com = disklens_core::recycle::Com::start();
    let text = |s: &str| -> Vec<u16> { win::wide(s).into_iter().chain([0]).collect() };
    let [verb, file, words, folder] = [verb, file, words, folder].map(text);
    let given = |t: &[u16]| if t.len() > 1 { t.as_ptr() } else { null() };
    unsafe {
        let mut e: SHELLEXECUTEINFOW = std::mem::zeroed();
        e.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        e.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
        e.hwnd = owner as _;
        e.lpVerb = given(&verb);
        e.lpFile = given(&file);
        e.lpParameters = given(&words);
        e.lpDirectory = given(&folder);
        // Zero would start it without a window.
        e.nShow = SW_SHOWNORMAL;
        if ShellExecuteExW(&mut e) == 0 {
            return Err(match GetLastError() {
                ERROR_CANCELLED => Fault::Refused,
                _ => failed("Windows would not start it"),
            });
        }
        Ok((!e.hProcess.is_null()).then(|| Owned(e.hProcess)))
    }
}

// ---- the helper's end ----

/// If this program was started as the helper, does its work and returns true.
pub fn serve() -> bool {
    let words: Vec<String> = std::env::args().skip(1).collect();
    if words.first().is_none_or(|w| w != FLAG) {
        return false;
    }
    let plain = |s: &&String| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit());
    if let Some(secret) = words.get(1).filter(plain) {
        // Whoever made the pipe may see who called, but not act as them.
        let pipe = std::fs::File::options()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(format!("{PIPE}{secret}"));
        if let Ok(pipe) = pipe {
            let _ = answer(pipe, |v, threads, p| table::read_drive(&v.root, threads, p));
        }
    }
    true
}

type Reader = fn(&Volume, usize, &Progress) -> Result<Tree, TableError>;

/// Reads the drives asked for, one letter at a time, until the window hangs up.
fn answer(mut pipe: std::fs::File, read: Reader) -> std::io::Result<()> {
    let mut letter = [0u8];
    while pipe.read_exact(&mut letter).is_ok() {
        // Asked to stop just after it was done.
        if letter[0] == STOP {
            continue;
        }
        let root = format!("{}:\\", letter[0] as char);
        let progress = Arc::new(Progress::default());
        let got = match volume::volume(&root).filter(|_| letter[0].is_ascii_uppercase()) {
            Some(v) => {
                let (p, threads) = (progress.clone(), v.scan_options().threads);
                // One reader suits a spinning disk, which has to seek.
                let threads = if v.spinning { 1 } else { threads };
                let work = std::thread::spawn(move || read(&v, threads, &p));
                while !work.is_finished() {
                    std::thread::sleep(Duration::from_millis(60));
                    let now = [&progress.files, &progress.dirs, &progress.bytes];
                    let now: Vec<u8> = now
                        .iter()
                        .flat_map(|n| n.load(Relaxed).to_le_bytes())
                        .collect();
                    if asked_to_stop(&mut pipe) {
                        progress.cancel.store(true, Relaxed);
                    }
                    if let Err(e) = say(&mut pipe, PROGRESS, &now) {
                        // The window is gone.
                        progress.cancel.store(true, Relaxed);
                        let _ = work.join();
                        return Err(e);
                    }
                }
                let broken = Err(TableError::Damaged("an unexpected error"));
                work.join().unwrap_or(broken).map_err(|e| e.to_string())
            }
            None => Err("That drive is not connected.".into()),
        };
        match got {
            Ok(tree) => say(
                &mut pipe,
                TREE,
                &index::to_bytes(&ScanInfo::default(), &tree),
            )?,
            Err(why) => say(&mut pipe, PROBLEM, why.as_bytes())?,
        }
    }
    Ok(())
}

/// The only thing the window says while the helper is at work.
fn asked_to_stop(pipe: &mut std::fs::File) -> bool {
    let mut waiting = 0;
    let handle = pipe.as_raw_handle() as HANDLE;
    let none = null_mut();
    let ok = unsafe { PeekNamedPipe(handle, none, 0, null_mut(), &mut waiting, null_mut()) };
    ok != 0 && waiting > 0 && pipe.read_exact(&mut [0u8]).is_ok()
}

fn say(pipe: &mut std::fs::File, kind: u8, body: &[u8]) -> std::io::Result<()> {
    let mut head = [kind, 0, 0, 0, 0];
    head[1..].copy_from_slice(&(body.len() as u32).to_le_bytes());
    pipe.write_all(&head)?;
    pipe.write_all(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use disklens_core::{scan, ScanOptions};

    /// The window's end, joined to a thread that plays the helper.
    fn pair(name: &str, read: Reader) -> Helper {
        let name = format!("{PIPE}test-{}-{name}", std::process::id());
        let helper = Helper {
            pipe: make_pipe(&name).unwrap(),
            process: Owned(unsafe { OpenProcess(PROCESS_ALL_ACCESS, 0, GetCurrentProcessId()) }),
            event: Owned(unsafe { CreateEventW(null(), 1, 0, null()) }),
            lost: Cell::new(false),
        };
        std::thread::spawn(move || {
            let pipe = std::fs::File::options().read(true).write(true).open(name);
            let _ = answer(pipe.unwrap(), read);
        });
        helper.meet().unwrap();
        helper
    }

    /// Any folder will do, as long as it has a few things in it.
    fn some_tree(v: &Volume, _: usize, p: &Progress) -> Result<Tree, TableError> {
        let mut t = scan(env!("CARGO_MANIFEST_DIR"), &ScanOptions::default(), p).unwrap();
        t.root = win::wide(&v.root);
        std::thread::sleep(Duration::from_millis(300));
        Ok(t)
    }

    #[test]
    fn a_tree_comes_through_whole_more_than_once() {
        let h = pair("whole", some_tree);
        for _ in 0..2 {
            let p = Progress::default();
            let t = h.read("C:\\", &p).unwrap();
            let want = scan(env!("CARGO_MANIFEST_DIR"), &ScanOptions::default(), &p).unwrap();
            assert_eq!(t.dirs[0].total_files, want.dirs[0].total_files);
            assert_eq!(t.dirs.len(), want.dirs.len());
            assert!(p.files.load(Relaxed) >= t.dirs[0].total_files);
        }
    }

    #[test]
    fn problems_are_passed_on() {
        let h = pair("problem", |_, _, _| Err(TableError::NeedsAdmin));
        let p = Progress::default();
        let why = Fault::Failed("Only an administrator can read it this way.".into());
        assert_eq!(h.read("C:\\", &p).unwrap_err(), why);
        assert!(matches!(h.read("1:\\", &p).unwrap_err(), Fault::Failed(_)));
        // A crash in there must not leave the window waiting.
        let h = pair("crash", |_, _, _| panic!("on purpose"));
        assert!(matches!(h.read("C:\\", &p).unwrap_err(), Fault::Failed(_)));
    }

    fn cancel_soon(p: &Arc<Progress>) {
        let q = p.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            q.cancel.store(true, Relaxed);
        });
    }

    #[test]
    fn stopping_one_drive_leaves_the_others_alone() {
        static ENDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let h = pair("stop", |v, n, p| {
            if ENDED.load(Relaxed) {
                return some_tree(v, n, p);
            }
            while !p.cancel.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(5));
            }
            ENDED.store(true, Relaxed);
            Err(TableError::Cancelled)
        });
        let p = Arc::new(Progress::default());
        cancel_soon(&p);
        assert_eq!(h.read("C:\\", &p).unwrap_err(), Fault::Cancelled);
        assert!(ENDED.load(Relaxed));
        // The same helper, asked for another drive.
        let t = h.read("C:\\", &Progress::default()).unwrap();
        assert!(t.dirs.len() > 1);
    }

    #[test]
    fn a_helper_that_will_not_stop_is_given_up() {
        let h = pair("stuck", |_, _, _| loop {
            std::thread::sleep(Duration::from_secs(1));
        });
        let p = Arc::new(Progress::default());
        cancel_soon(&p);
        assert_eq!(h.read("C:\\", &p).unwrap_err(), Fault::Cancelled);
        let next = h.read("C:\\", &Progress::default());
        assert!(matches!(next.unwrap_err(), Fault::Failed(_)));
    }

    #[test]
    fn only_the_helper_may_answer() {
        let name = format!("{PIPE}test-{}-other", std::process::id());
        let mut other = std::process::Command::new("cmd");
        let mut other = other
            .args(["/c", "ping -n 3 127.0.0.1 >nul"])
            .spawn()
            .unwrap();
        let h = Helper {
            pipe: make_pipe(&name).unwrap(),
            process: Owned(unsafe { OpenProcess(PROCESS_ALL_ACCESS, 0, other.id()) }),
            event: Owned(unsafe { CreateEventW(null(), 1, 0, null()) }),
            lost: Cell::new(false),
        };
        // This test is not the program that was started.
        let _pipe = std::fs::File::options()
            .read(true)
            .write(true)
            .open(&name)
            .unwrap();
        assert!(matches!(h.meet(), Err(Fault::Failed(_))));
        let _ = other.wait();
        assert!(!serve());
    }
}

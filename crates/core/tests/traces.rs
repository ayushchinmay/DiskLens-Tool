//! Takes apps off a pretend PC and checks what they left in the registry. All
//! of it is in a corner that only these tests use.

mod pc;

use disklens_core::installed::{Installed, Source};
use disklens_core::traces::{find_in, What};
use pc::Pc;
use std::fs;
use windows_sys::Win32::System::Registry::*;

struct Corner(String);
impl Corner {
    fn new(name: &str) -> Self {
        Corner(format!(
            "Software\\DiskLens test {name} {}",
            std::process::id()
        ))
    }
    fn set(&self, key: &str, name: &str, text: &str) {
        let wide = |t: &str| -> Vec<u16> { t.encode_utf16().chain([0]).collect() };
        let data = wide(text);
        let r = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                wide(&format!("{}\\{key}", self.0)).as_ptr(),
                wide(name).as_ptr(),
                REG_SZ,
                data.as_ptr() as _,
                data.len() as u32 * 2,
            )
        };
        assert_eq!(r, 0);
    }
    fn find(&self, pc: &Pc, gone: &Installed) -> (Vec<String>, Vec<String>) {
        let all = find_in(&self.0, gone, &pc.installed, &pc.places);
        let get = |what| {
            let some = all.iter().filter(|t| t.what == what);
            let mut out: Vec<String> = some
                .flat_map(|t| &t.notes)
                .map(|n| {
                    let rest = n.key[self.0.len() + 1..].to_string();
                    n.value.iter().fold(rest, |a, v| format!("{a} > {v}"))
                })
                .collect();
            out.sort();
            out
        };
        (get(What::Settings), get(What::Links))
    }
}
impl Drop for Corner {
    fn drop(&mut self) {
        let path: Vec<u16> = self.0.encode_utf16().chain([0]).collect();
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, path.as_ptr()) };
    }
}

fn take(pc: &mut Pc, name: &str) -> Installed {
    let at = pc.installed.iter().position(|i| i.name == name).unwrap();
    pc.installed.remove(at)
}

const RUN: &str = "Microsoft\\Windows\\CurrentVersion\\Run";
const APPROVED: &str = "Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";

#[test]
fn finds_settings_and_dead_links() {
    let mut pc = Pc::new("reg-all");
    let c = Corner::new("all");
    pc.install(
        "Cool Notes 2.1 (x64)",
        "Striped Works Ltd",
        "Program Files\\Cool Notes",
    );
    pc.install("Other", "Someone", "Program Files\\Other");
    let was = pc.path("Program Files\\Cool Notes");
    fs::create_dir_all(pc.path("Program Files\\Other")).unwrap();
    fs::write(pc.path("Program Files\\Other\\other.exe"), "x").unwrap();
    let cmd = format!("\"{was}\\notes.exe\" \"%1\"");
    let other = format!("\"{}\\other.exe\" \"%1\"", pc.path("Program Files\\Other"));

    c.set("Cool Notes", "Key", "ABC");
    c.set("Cool Notes\\Capabilities", "Name", "Cool Notes");
    c.set(
        "RegisteredApplications",
        "Cool Notes",
        "Software\\Cool Notes\\Capabilities",
    );
    c.set(
        "RegisteredApplications",
        "Other",
        "Software\\Other\\Capabilities",
    );
    c.set("Striped Works\\Cool Notes", "Size", "3");
    c.set("Striped Works\\Cool Paint", "Size", "3");
    c.set("Other", "Size", "3");
    c.set(RUN, "CoolNotes", &format!("{was}\\notes.exe --hidden"));
    c.set(RUN, "Other", &other);
    c.set(APPROVED, "CoolNotes", "x");
    c.set(APPROVED, "Other", "x");
    c.set("Classes\\coolnotes\\shell\\open\\command", "", &cmd);
    c.set("Classes\\other\\shell\\open\\command", "", &other);
    c.set("Classes\\.cool\\shell\\open\\command", "", &cmd);
    c.set(
        "Classes\\Applications\\notes.exe\\shell\\open\\command",
        "",
        &cmd,
    );
    c.set(
        "Classes\\CLSID\\{1}\\InprocServer32",
        "",
        &format!("{was}\\x.dll"),
    );
    c.set("Classes\\CLSID\\{2}\\LocalServer32", "", &other);
    c.set(
        "Microsoft\\Windows\\CurrentVersion\\App Paths\\notes.exe",
        "",
        &cmd,
    );
    c.set("3f2a", "InstallLocation", &was);
    // Windows' own, whatever it is called.
    c.set("Microsoft\\Cool Notes", "x", "y");

    let gone = take(&mut pc, "Cool Notes 2.1 (x64)");
    let (settings, links) = c.find(&pc, &gone);
    assert_eq!(settings, ["Cool Notes", "Striped Works\\Cool Notes"]);
    let run = format!("{RUN} > CoolNotes");
    let approved = format!("{APPROVED} > CoolNotes");
    let want = [
        "3f2a",
        "Classes\\Applications\\notes.exe",
        "Classes\\CLSID\\{1}",
        "Classes\\coolnotes",
        "Microsoft\\Windows\\CurrentVersion\\App Paths\\notes.exe",
        &approved,
        &run,
        "RegisteredApplications > Cool Notes",
    ];
    assert_eq!(links, want);

    // While its program is there, nothing that starts it is a dead link.
    fs::create_dir_all(&was).unwrap();
    fs::write(format!("{was}\\notes.exe"), "x").unwrap();
    let (_, links) = c.find(&pc, &gone);
    let rest = [
        "3f2a",
        "Classes\\CLSID\\{1}",
        "RegisteredApplications > Cool Notes",
    ];
    assert_eq!(links, rest);
}

#[test]
fn whatever_others_may_need_is_not_listed() {
    let mut pc = Pc::new("reg-others");
    let c = Corner::new("others");
    pc.install("Cool Notes", "Cool", "Program Files\\Cool\\Notes");
    pc.install("Cool Paint", "Cool", "Program Files\\Cool\\Paint");
    pc.install("Sketch 7", "", "Program Files\\Sketch 7");
    pc.install("Sketch 8", "", "Program Files\\Sketch 8");
    pc.install("Helper", "", "Program Files\\Helper");
    c.set("Cool", "Shared", "1");
    c.set("Cool\\Notes", "Path", "x");
    c.set("Cool\\Paint", "Path", "x");
    c.set("Sketch", "Recent", "x");
    // Another app is set up in here.
    c.set(
        "Helper\\Plugins",
        "For",
        &pc.path("Program Files\\Cool\\Paint\\plug.dll"),
    );
    let gone = take(&mut pc, "Cool Notes");
    assert_eq!(c.find(&pc, &gone).0, ["Cool\\Notes"]);
    let gone = take(&mut pc, "Sketch 7");
    assert!(c.find(&pc, &gone).0.is_empty(), "the other version uses it");
    let gone = take(&mut pc, "Helper");
    assert!(c.find(&pc, &gone).0.is_empty());

    // A copy of the app that was never installed still uses its settings.
    pc.install("Solo", "", "Program Files\\Solo");
    pc.folder("Portable", 4);
    fs::write(pc.path("Portable\\solo.exe"), "x").unwrap();
    c.set("Solo", "Path", &pc.path("Portable\\solo.exe"));
    let gone = take(&mut pc, "Solo");
    assert!(c.find(&pc, &gone).0.is_empty());
}

#[test]
fn the_last_of_a_maker_takes_its_shelf_along() {
    let mut pc = Pc::new("reg-last");
    let c = Corner::new("last");
    pc.install("Cool Notes", "Striped Works", "Program Files\\Cool Notes");
    c.set("Striped Works\\Cool Notes", "a", "b");
    let gone = take(&mut pc, "Cool Notes");
    assert_eq!(c.find(&pc, &gone).0, ["Striped Works"]);
    c.set("Striped Works", "Licence", "b");
    assert_eq!(c.find(&pc, &gone).0, ["Striped Works\\Cool Notes"]);
}

#[test]
fn a_game_is_found_under_its_studio() {
    let mut pc = Pc::new("reg-game");
    let c = Corner::new("game");
    pc.install("Snail Racer", "", "Games\\common\\Snail Racer");
    pc.installed[0].source = Source::Steam;
    c.set("Tiny Studio\\Snail Racer", "level", "9");
    c.set("Tiny Studio\\Snail Racer 3D", "level", "9");
    c.set("Microsoft\\Snail Racer", "level", "9");
    let gone = take(&mut pc, "Snail Racer");
    let (settings, links) = c.find(&pc, &gone);
    assert_eq!(settings, ["Tiny Studio\\Snail Racer"]);
    assert!(links.is_empty());
}

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! The DiskLens window. It can change a drive in two ways only, both started
//! and confirmed by the user: moving offered items to the Recycle Bin, and
//! emptying the bin. The window names an offer by number, never by path. That
//! goes for files with a copy and for what an app left behind too.
//!
//! It can also start an app's own uninstaller, which Windows has on its list,
//! and take out what that app left in the registry, with a backup.

mod copies;
mod facts;
mod fast;
mod files;
mod past;
mod settings;
mod store;
mod uninstall;
mod view;

use settings::Settings;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use store::{How, Store};
use tauri::{Manager, State, Theme, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use view::{AppsView, ChangesView, DriveView, FolderView, Found, FreshView, Item, SpaceView};

type Shared<'a> = State<'a, Arc<Store>>;

#[tauri::command(async)]
fn drives(store: Shared) -> Vec<DriveView> {
    store.inner().load_new();
    view::drives(&store)
}

#[tauri::command(async)]
fn scan(store: Shared, roots: Vec<String>, full: bool) {
    let how = if full { How::Full } else { How::Best };
    store.inner().scan(&roots, how);
}

/// A full scan by a helper that Windows makes an administrator. The window
/// itself stays as it is.
#[tauri::command(async)]
fn scan_fast(window: WebviewWindow, store: Shared, roots: Vec<String>) {
    let owner = window.hwnd().map_or(0, |h| h.0 as isize);
    store.inner().scan_fast(&roots, owner);
}

#[tauri::command(async)]
fn stop(store: Shared, root: String) {
    store.stop(&root);
}

#[tauri::command(async)]
fn folder(store: Shared, path: String) -> Result<FolderView, String> {
    view::folder(&store, &path)
}

#[tauri::command(async)]
fn live(store: Shared, root: String) -> Vec<Item> {
    view::live(&store, &root)
}

#[tauri::command(async)]
fn search(store: Shared, text: String) -> Found {
    view::search(&store, &text)
}

#[tauri::command(async)]
fn space(store: Shared) -> SpaceView {
    view::space(&store)
}

#[tauri::command(async)]
fn clean(store: Shared, list: u64, chosen: Vec<usize>) -> Result<(), String> {
    store.inner().clean(list, &chosen)
}

#[tauri::command(async)]
fn cleaning(store: Shared) -> store::Cleaning {
    store.progress()
}

#[tauri::command(async)]
fn put_back(
    store: Shared,
    roots: Vec<String>,
    copies: bool,
) -> Result<(usize, Vec<store::Left>), String> {
    store.inner().put_back(&roots, copies)
}

#[tauri::command]
fn stop_cleaning(store: Shared) {
    store.stop_cleaning();
}

/// Deletes the contents of these drives' Recycle Bins for good.
#[tauri::command(async)]
fn empty_bins(store: Shared, seen: Vec<(String, u64, u64)>) -> Result<(), String> {
    store.empty_bins(&seen)
}

#[tauri::command(async)]
fn apps(store: Shared) -> AppsView {
    view::apps(&store)
}

#[tauri::command(async)]
fn changes(store: Shared) -> Vec<ChangesView> {
    view::changes(&store)
}

/// New files between two moments, in seconds since 1970, drive by drive.
#[tauri::command(async)]
fn arrived(store: Shared, from: i64, to: i64) -> Vec<(String, FreshView)> {
    view::arrived(&store, from, to)
}

#[tauri::command(async)]
fn past(store: Shared, edges: Vec<i64>) -> Vec<past::PastView> {
    past::past(&store, &edges)
}

#[tauri::command(async)]
fn files(store: Shared, root: &str, text: &str, only: &str) -> files::FilesView {
    files::files(&store, root, text, only)
}

/// Starts comparing files, which takes a while. [`copies`] says how it goes.
/// `root` and `only` are as in [`files`].
#[tauri::command(async)]
fn find_copies(store: Shared, root: &str, only: &str) -> Result<(), String> {
    copies::find(store.inner(), copies::Scope::new(root, only))
}

#[tauri::command]
fn stop_copies(store: Shared, check: u64) {
    copies::stop(&store, check);
}

#[tauri::command(async)]
fn copies(store: Shared, root: &str, text: &str, only: &str, most: usize) -> copies::CopiesView {
    copies::view(&store, root, text, only, most)
}

/// Moves copies to the Recycle Bin. Each is a set and a file in it, by number.
#[tauri::command(async)]
fn clear_copies(store: Shared, check: u64, chosen: Vec<(usize, usize)>) -> Result<(), String> {
    copies::clear(store.inner(), check, &chosen)
}

/// What one folder or file is, and which app it belongs to.
#[tauri::command(async)]
fn about(store: Shared, path: &str) -> Option<facts::About> {
    facts::about(&store, path)
}

/// Corrects which app a folder belongs to. Only changes DiskLens' own notes.
#[tauri::command(async)]
fn answer(store: Shared, path: String, app: Option<String>) -> Result<(), String> {
    store.answer(&path, app.as_deref())
}

#[tauri::command(async)]
fn settings(store: Shared) -> Settings {
    store.settings()
}

/// Changes only how DiskLens looks and what it counts.
#[tauri::command(async)]
fn set_settings(window: WebviewWindow, store: Shared, new: Settings) -> Result<(), String> {
    store.set_settings(new)?;
    // The page and the title bar follow by themselves.
    window
        .set_theme(theme_of(&store.settings()))
        .map_err(|e| format!("Windows would not change the theme: {e}"))
}

fn theme_of(s: &Settings) -> Option<Theme> {
    match s.theme.as_str() {
        "light" => Some(Theme::Light),
        "dark" => Some(Theme::Dark),
        _ => None,
    }
}

/// Lets the user choose a folder in Windows' own window.
#[tauri::command(async)]
fn pick_folder(window: WebviewWindow) -> Option<String> {
    let owner = window.hwnd().map_or(0, |h| h.0 as isize);
    let ask = move || disklens_core::picker::pick_folder(owner, "Choose a folder to ignore");
    std::thread::spawn(ask).join().ok().flatten()
}

/// An app's picture from the first place that has one: its width and height,
/// then four bytes per pixel. Empty if there is none.
#[tauri::command(async)]
fn icon(sources: Vec<String>, name: String, size: u32) -> tauri::ipc::Response {
    let mut out = Vec::new();
    let find = |s: &String| disklens_core::icon::icon(s, &name, size);
    if let Some(i) = sources.iter().find_map(find) {
        out.extend(i.width.to_le_bytes());
        out.extend(i.height.to_le_bytes());
        out.extend(i.rgba);
    }
    tauri::ipc::Response::new(out)
}

/// Starts whatever uninstalls an app, after the user confirmed it. `item` is a
/// token from the Apps page. [`uninstalling`] says how it goes.
#[tauri::command(async)]
fn uninstall(window: WebviewWindow, store: Shared, item: &str) -> Result<u64, String> {
    let owner = window.hwnd().map_or(0, |h| h.0 as isize);
    uninstall::start(&store, item, owner)
}

#[tauri::command(async)]
fn uninstalling(store: Shared, number: u64) -> Result<uninstall::State, String> {
    uninstall::state(&store, number)
}

#[tauri::command(async)]
fn left_behind(store: Shared, number: u64) -> Result<uninstall::LeftBehind, String> {
    uninstall::left_behind(store.inner(), number)
}

/// Moves what an app left behind to the Recycle Bin, and takes what it noted in
/// the registry out of there, with a backup. Each is named by its place in the
/// lists from [`left_behind`].
#[tauri::command(async)]
fn clear_left(
    store: Shared,
    number: u64,
    files: Vec<usize>,
    registry: Vec<usize>,
) -> Result<(), String> {
    uninstall::clear(store.inner(), number, &files, &registry)
}

/// Opens one of Windows' own pages.
#[tauri::command(async)]
fn open_windows(page: &str) -> Result<(), String> {
    let place = match page {
        // Can remove old updates, which DiskLens leaves to Windows.
        "storage" => "ms-settings:storagesense",
        "bin" => "shell:RecycleBinFolder",
        // Shows how much restore points use. Windows asks for admin itself.
        "restore" => "SystemPropertiesProtection.exe",
        _ => return Err("Unknown page.".into()),
    };
    start(place)
}

/// Saves a list as a spreadsheet file in Downloads and shows it there.
/// Returns the file's name.
#[tauri::command(async)]
fn save_table(app: tauri::AppHandle, name: String, text: String) -> Result<String, String> {
    let folder = app.path().download_dir();
    let folder = folder.map_err(|_| "Windows did not say where your Downloads folder is.")?;
    let path = write_table(&folder, &name, &text)?;
    let _ = reveal(path.to_string_lossy().into_owned());
    let file = path.file_name().unwrap_or_default().to_string_lossy();
    Ok(format!("{file} in Downloads"))
}

/// Writes a list under a name that is still free.
fn write_table(folder: &Path, name: &str, text: &str) -> Result<PathBuf, String> {
    use std::io::Write;
    let path = free_name(folder, &format!("DiskLens Tool {}", plain(name)), "csv");
    // Never replaces a file that is already there.
    std::fs::File::create_new(&path)
        // The mark at the start tells Excel that this is UTF-8.
        .and_then(|mut f| f.write_all(format!("\u{feff}{text}").as_bytes()))
        .map(|_| path)
        .map_err(|e| format!("The list could not be saved: {e}"))
}

/// A name without anything that a file can't have in its name.
fn plain(name: &str) -> String {
    let plain = |c: &char| c.is_alphanumeric() || " -_.".contains(*c);
    let name: String = name.chars().filter(plain).take(60).collect();
    name.trim().into()
}

/// The first of `name.end`, `name (2).end` and so on that isn't there yet.
fn free_name(folder: &Path, name: &str, end: &str) -> PathBuf {
    let name = plain(name);
    let mut n = 1;
    loop {
        let path = match n {
            1 => folder.join(format!("{name}.{end}")),
            n => folder.join(format!("{name} ({n}).{end}")),
        };
        if std::fs::symlink_metadata(&path).is_err() {
            return path;
        }
        n += 1;
    }
}

fn start(place: &str) -> Result<(), String> {
    std::process::Command::new("explorer.exe")
        .arg(place)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Windows would not open it: {e}"))
}

/// Opens File Explorer with the item selected.
#[tauri::command(async)]
fn reveal(path: String) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    if path.contains('"') || std::fs::symlink_metadata(&path).is_err() {
        return Err("That item is no longer there.".into());
    }
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{path}\""))
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("File Explorer would not open: {e}"))
}

/// Same colours as `--page` and `--ink` in the style sheet.
fn page_colours(theme: Theme) -> ([u8; 3], [u8; 3]) {
    match theme {
        Theme::Dark => ([0x11, 0x11, 0x14], [0xf2, 0xf2, 0xf4]),
        _ => ([0xf3, 0xf3, 0xf1], [0x17, 0x17, 0x1a]),
    }
}

/// Blends the title bar into the window. Windows 10 ignores this.
fn colour_title_bar(window: &WebviewWindow, theme: Theme) {
    use windows_sys::Win32::Graphics::Dwm::*;
    let Ok(hwnd) = window.hwnd() else { return };
    let (page, ink) = page_colours(theme);
    for (what, [r, g, b]) in [(DWMWA_CAPTION_COLOR, page), (DWMWA_TEXT_COLOR, ink)] {
        let colour = u32::from_le_bytes([r, g, b, 0]);
        unsafe { DwmSetWindowAttribute(hwnd.0 as _, what as u32, &colour as *const u32 as _, 4) };
    }
}

/// Says why there is no window, where a program without one can't print it.
fn complain(why: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION};
    let text = |s: &str| -> Vec<u16> { s.encode_utf16().chain([0]).collect() };
    let (why, title) = (text(why), text("DiskLens Tool"));
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            why.as_ptr(),
            title.as_ptr(),
            MB_ICONINFORMATION,
        )
    };
}

fn could_not_start(why: &dyn std::fmt::Display) -> ! {
    complain(&format!(
        "DiskLens Tool could not start.\n\n{why}\n\nIt needs Microsoft Edge WebView2, which comes with Windows 11 and is a free download from Microsoft for Windows 10."
    ));
    std::process::exit(1)
}

/// Makes sure that only one copy uses these notes, since two would overwrite
/// each other's. `None` if there is another one already.
fn only_one(data: &Path) -> std::io::Result<Option<std::fs::File>> {
    use std::os::windows::fs::OpenOptionsExt;
    const IN_USE: i32 = 32;
    let mut how = std::fs::File::options();
    how.write(true).create(true).truncate(false).share_mode(0);
    // The last one may still be putting away what it was doing.
    let start = std::time::Instant::now();
    loop {
        match how.open(data.join("open.lock")) {
            Ok(f) => return Ok(Some(f)),
            Err(e) if e.raw_os_error() != Some(IN_USE) => return Err(e),
            Err(_) if start.elapsed().as_secs() >= 4 => return Ok(None),
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
        }
    }
}

fn main() {
    if fast::serve() {
        return;
    }
    let mut app = tauri::Builder::default();
    // A copy with its own data folder is for testing, and may run beside the
    // real one.
    if std::env::var_os("DISKLENS_DATA").is_none() {
        app = app.plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }));
    }
    app.invoke_handler(tauri::generate_handler![
        drives,
        scan,
        scan_fast,
        stop,
        folder,
        live,
        search,
        space,
        clean,
        cleaning,
        put_back,
        stop_cleaning,
        empty_bins,
        apps,
        changes,
        arrived,
        past,
        files,
        find_copies,
        stop_copies,
        copies,
        clear_copies,
        about,
        answer,
        settings,
        set_settings,
        pick_folder,
        icon,
        uninstall,
        uninstalling,
        left_behind,
        clear_left,
        open_windows,
        save_table,
        reveal
    ])
    .setup(|app| {
        if let Err(e) = set_up(app) {
            could_not_start(&e);
        }
        Ok(())
    })
    .build(tauri::generate_context!())
    .unwrap_or_else(|e| could_not_start(&e))
    .run(|app, event| {
        if let tauri::RunEvent::Exit = event {
            app.state::<Arc<Store>>().close();
        }
    });
}

fn set_up(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let data = match std::env::var_os("DISKLENS_DATA") {
        Some(d) => d.into(),
        None => app.path().local_data_dir()?.join("DiskLens"),
    };
    std::fs::create_dir_all(&data)?;
    let Some(lock) = only_one(&data)? else {
        complain("DiskLens Tool is already open. Look for it on the taskbar.");
        std::process::exit(0);
    };
    app.manage(lock);
    let store = Arc::new(Store::new(data.clone()));
    store.load_saved();
    let chosen = theme_of(&store.settings());
    app.manage(store);
    // Most of the screen, because the map says more the bigger it is.
    let (w, h) = app.primary_monitor()?.map_or((1240.0, 800.0), |m| {
        let s = m.size().to_logical::<f64>(m.scale_factor());
        (
            (s.width * 0.88).clamp(820.0, 1560.0),
            (s.height * 0.86).clamp(520.0, 980.0),
        )
    });
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
        .title("DiskLens Tool")
        .inner_size(w, h)
        .center()
        .min_inner_size(820.0, 520.0)
        .data_directory(data.join("window"))
        .theme(chosen)
        // Ctrl+R would load the page again and hide a clean-up in progress.
        .browser_accelerator_keys(false)
        .visible(false)
        .build()?;
    let theme = window.theme().unwrap_or(Theme::Light);
    let ([r, g, b], _) = page_colours(theme);
    // Avoids a white flash before the page has drawn.
    let _ = window.set_background_color(Some(tauri::window::Color(r, g, b, 255)));
    colour_title_bar(&window, theme);
    let titled = window.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::ThemeChanged(theme) = event {
            colour_title_bar(&titled, *theme);
        }
    });
    window.show()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_copy_uses_the_same_notes() {
        let data = std::env::temp_dir().join(format!("disklens-one-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        let first = only_one(&data).unwrap();
        assert!(first.is_some() && only_one(&data).unwrap().is_none());
        drop(first);
        assert!(only_one(&data).unwrap().is_some(), "also after a crash");
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn saved_lists_never_replace_a_file() {
        let folder = std::env::temp_dir().join(format!("disklens-lists-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let first = write_table(&folder, "a\\..\\b: *?", "one,\"two\"").unwrap();
        let second = write_table(&folder, "a\\..\\b: *?", "x").unwrap();
        assert_eq!(first, folder.join("DiskLens Tool a..b.csv"));
        assert_eq!(second, folder.join("DiskLens Tool a..b (2).csv"));
        assert_eq!(std::fs::read(&first).unwrap(), b"\xef\xbb\xbfone,\"two\"");
        std::fs::remove_dir_all(folder).unwrap();
    }
}

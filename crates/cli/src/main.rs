//! `disklens-cli drives` lists drives.
//! `disklens-cli scan <folder> [threads]` prints totals for a folder or drive.
//! `disklens-cli advise <drive>` shows what is big and what could go. It only looks.
//! `disklens-cli table <drive or image> [list]` reads the file table instead, which
//! needs an administrator for a real drive.
//! `disklens-cli apps [data folder]` sorts the app's saved scans into apps.

use disklens_core::{list_volumes, scan, Progress, ScanOptions};
use std::sync::{atomic::Ordering::Relaxed, Arc};
use std::time::Instant;

fn gb(b: u64) -> f64 {
    b as f64 / (1u64 << 30) as f64
}

/// A full path in Windows' own form. `C:` means the drive, and not the folder
/// that was last used on it.
fn full(path: &str) -> String {
    let path = path.replace('/', "\\");
    if path.len() == 2 && path.ends_with(':') {
        return format!("{}\\", path.to_uppercase());
    }
    std::path::absolute(&path).map_or(path, |p| p.to_string_lossy().into_owned())
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if let [what, path, ..] = args.as_mut_slice() {
        if ["scan", "advise"].contains(&what.as_str()) {
            *path = full(path);
        }
    }
    match args.first().map(String::as_str) {
        Some("drives") => {
            for v in list_volumes() {
                println!(
                    "{} {:6} {:7.1} GB used of {:7.1}  disk {}  {}",
                    v.root,
                    v.file_system,
                    gb(v.used()),
                    gb(v.total),
                    v.disk.map_or("?".into(), |d| d.to_string()),
                    if v.spinning {
                        "spinning"
                    } else {
                        "solid state"
                    }
                );
            }
        }
        Some("scan") if args.len() > 1 => run_scan(&args),
        Some("table") if args.len() > 1 => table(&args[1], args.len() > 2),
        Some("advise") if args.len() > 1 => advise(&args[1]),
        Some("apps") => apps(args.get(1)),
        _ => {
            eprintln!("usage: disklens-cli drives | scan <folder> [threads] | table <drive or image> [list] | advise <drive> | apps [data folder]");
            std::process::exit(2);
        }
    }
}

fn table(what: &str, list: bool) {
    use disklens_core::table;
    let (start, progress) = (Instant::now(), Progress::default());
    let threads = ScanOptions::default().threads;
    let got = if what.len() <= 3 {
        table::read_drive(what, threads, &progress)
    } else {
        table::read("X:\\", &|| std::fs::File::open(what), threads, &progress)
    };
    let t = got.unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1)
    });
    if list {
        for (i, d) in t.dirs.iter().enumerate() {
            let (own, shared, files) = (d.own_bytes, d.shared_bytes, d.own_files);
            let path = t.path_text(i as u32);
            println!(
                "{own}\t{shared}\t{files}\t{}\t{}\t{path}",
                d.own_waste, d.flags
            );
        }
        for f in &t.files {
            let (path, name) = (t.path_text(f.parent), t.name_text(f.name));
            println!(
                "file\t{}\t{}\t{path}\\{name}",
                f.bytes,
                f.id & 0xFFFF_FFFF_FFFF
            );
        }
    }
    let root = &t.dirs[0];
    eprintln!(
        "{:.2}s  {} files, {} folders, {} big files, {} bytes",
        start.elapsed().as_secs_f64(),
        root.total_files,
        t.dirs.len(),
        t.files.len(),
        root.total_bytes
    );
}

fn run_scan(args: &[String]) {
    let mut options = ScanOptions::default();
    let drive: String = args[1].chars().take(2).chain(['\\']).collect();
    let volume = disklens_core::volume::volume(&drive);
    if let Some(v) = &volume {
        options = v.scan_options();
    }
    if let Some(n) = args.get(2).and_then(|t| t.parse().ok()) {
        options.threads = n;
    }
    let start = Instant::now();
    let progress = Arc::new(Progress::default());
    let watch = progress.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(10));
        eprintln!(
            "  {:3.0}s  {} folders, {} files, {:.1} GB",
            start.elapsed().as_secs_f64(),
            watch.dirs.load(Relaxed),
            watch.files.load(Relaxed),
            gb(watch.bytes.load(Relaxed))
        );
    });
    match scan(&args[1], &options, &progress) {
        Ok(t) => {
            let root = &t.dirs[0];
            let shared: u64 = t.dirs.iter().map(|d| d.shared_bytes).sum();
            println!(
                "{:.2}s  threads={}  files={}  folders={}  big files={}",
                start.elapsed().as_secs_f64(),
                options.threads,
                root.total_files,
                t.dirs.len(),
                t.files.len()
            );
            println!(
                "{:.2} GB on disk, {:.2} GB more under extra names, {} folders unreadable",
                gb(root.total_bytes),
                gb(shared),
                t.unreadable()
            );
            if let Some(v) = volume.filter(|v| v.root.eq_ignore_ascii_case(&args[1])) {
                println!("Windows reports {:.2} GB used", gb(v.used()));
            }
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}

fn advise(root: &str) {
    use disklens_core::{clean, explain, places::Places, recycle};
    let Some(v) = disklens_core::volume::volume(root) else {
        eprintln!("{root} is not a local drive. Use a form like C:\\");
        std::process::exit(1);
    };
    let places = Places::of_this_pc();
    let tree = match scan(&v.root, &v.scan_options(), &Progress::default()) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    println!("Biggest things on {}", v.root);
    for t in explain::explain(&tree, &v.root, &places).iter().take(25) {
        let inside: Vec<_> = t
            .inside
            .iter()
            .map(|i| format!("{} {:.1}", i.0, gb(i.1)))
            .collect();
        println!(
            "{:8.1} GB  {}  {} [{}]",
            gb(t.bytes),
            t.path,
            t.what,
            inside.join(", ")
        );
    }
    let start = Instant::now();
    let found = clean::find(&tree, &v.root, &places);
    println!(
        "Could go ({:.1}s to work out)",
        start.elapsed().as_secs_f64()
    );
    for c in &found {
        println!(
            "{:8.2} GB  [{}] {:?} {}{}  {}",
            gb(c.bytes),
            if c.admin {
                "admin"
            } else if c.safety == clean::Safety::Safe {
                "x"
            } else {
                " "
            },
            c.safety,
            c.title,
            c.idle_days
                .map_or(String::new(), |d| format!(", idle {d} days")),
            c.path
        );
    }
    let sum = |on: bool| {
        gb(found
            .iter()
            .filter(|c| !c.admin && (c.safety == clean::Safety::Safe || !on))
            .map(|c| c.bytes)
            .sum())
    };
    println!(
        "Total {:.1} GB, of which {:.1} GB without any work",
        sum(false),
        sum(true)
    );
    if let Some((bytes, items)) = recycle::bin(&v.root) {
        println!("Recycle Bin: {:.2} GB in {items} items", gb(bytes));
    }
}

fn apps(data: Option<&String>) {
    use disklens_core::{apps, index, installed, places::Places};
    let places = Places::of_this_pc();
    let data = data
        .cloned()
        .unwrap_or(format!("{}\\DiskLens", places.local));
    let scans: Vec<_> = list_volumes()
        .into_iter()
        .filter_map(|v| {
            let file = std::path::Path::new(&data).join(format!("{}.dlx", v.id));
            Some((v.root, index::load(&file).ok()?.1))
        })
        .collect();
    let scans: Vec<_> = scans.iter().map(|(r, t)| (r.as_str(), t)).collect();
    let start = Instant::now();
    let installed = installed::installed(&places.program_data);
    let read = start.elapsed();
    let all = apps::apps(&scans, &places, &installed, &Default::default());
    println!(
        "{} drives, {} installed (read in {:.2?}), {} rows (sorted in {:.2?})",
        scans.len(),
        installed.len(),
        read,
        all.len(),
        start.elapsed() - read
    );
    for a in &all {
        println!(
            "{:9.2} GB  {:?}  {}  <{}>",
            gb(a.bytes),
            a.kind,
            a.name,
            a.maker
        );
        for s in &a.spots {
            println!("{:14.3}  {:?} {:?}  {}", gb(s.bytes), s.role, s.how, s.path);
        }
    }
}

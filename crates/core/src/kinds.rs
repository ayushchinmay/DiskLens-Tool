//! Sorts files into types by the end of their name, and matches names against
//! what the user typed.

/// Each type with the file endings that belong to it. The order is fixed, so a
/// type keeps its colour. Anything else is [`OTHER`].
pub const KINDS: &[(&str, &str)] = &[
    ("Videos", "mp4 mkv mov avi webm m4v wmv mpg mpeg m2ts mts flv 3gp r3d braw mxf"),
    ("Pictures", "jpg jpeg png heic heif webp bmp gif tif tiff psd psb svg avif jxl raf orf rw2 cr2 cr3 nef arw dng exr hdr kra xcf"),
    ("Games", "pak ucas utoc vpk bundle assets resource ress forge rpf big wad bsa ba2 pck unity3d upk uasset rpkg archive bnk pkg psarc"),
    (MODELS, "safetensors gguf ckpt pt pth onnx ggml tflite"),
    ("Archives and installers", "zip rar 7z gz tar xz bz2 zst cab iso msi msix appx msixbundle apk jar whl nupkg vsix dmg deb rpm"),
    ("Programs", "exe dll sys pyd so lib a pdb node ocx dylib rlib rmeta obj o winmd mui"),
    ("Virtual disks", "vhdx vhd avhdx vmdk vdi qcow2 img vmem"),
    ("Music and sound", "mp3 wav flac m4a ogg opus aac aif aiff wma mid wem fsb"),
    ("Documents", "pdf doc docx xls xlsx ppt pptx epub mobi azw3 txt md csv odt rtf one"),
    ("Logs and databases", "log db sqlite sqlite3 mdf ldf etl evtx json jsonl parquet ldb db-wal dmp mdb edb"),
];
pub const MODELS: &str = "AI models";
pub const OTHER: &str = "Everything else";

/// A file's ending in lower case, or nothing if it has no usable one.
pub fn ending(name: &str) -> String {
    name.rsplit_once('.')
        .map(|n| n.1)
        .filter(|e| (1..=12).contains(&e.len()) && !e.contains(' '))
        .map_or_else(String::new, str::to_lowercase)
}

/// Which type an [`ending`] belongs to.
pub fn kind(ending: &str) -> &'static str {
    let has = |k: &&(&str, &str)| k.1.split(' ').any(|e| e == ending);
    KINDS.iter().find(has).map_or(OTHER, |k| k.0)
}

/// Whether an [`ending`] is what the user picked: a type, one ending such as
/// `.mp4`, or nothing in particular.
pub fn is_picked(ending: &str, only: &str) -> bool {
    match only.strip_prefix('.') {
        Some(one) => one == ending,
        None => only.is_empty() || kind(ending) == only,
    }
}

/// Matches names the way a person types them. With `*` or `?` the whole name
/// has to fit, as in `*.mp4`. Without them, any part of it will do.
pub struct Pattern {
    want: Vec<char>,
    wild: bool,
}

impl Pattern {
    pub fn new(text: &str) -> Self {
        let want = text.trim().to_lowercase();
        Pattern {
            wild: want.contains(['*', '?']),
            want: want.chars().collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.want.is_empty()
    }

    pub fn fits(&self, name: &str) -> bool {
        let name: Vec<char> = name.to_lowercase().chars().collect();
        if !self.wild {
            return self.want.is_empty() || name.windows(self.want.len()).any(|w| w == self.want);
        }
        let (mut n, mut w) = (0, 0);
        // Where to pick up again if what follows the last `*` does not fit.
        let mut star = None;
        while n < name.len() {
            match self.want.get(w) {
                Some('*') => {
                    star = Some((w, n));
                    w += 1;
                }
                Some(&c) if c == '?' || c == name[n] => {
                    n += 1;
                    w += 1;
                }
                _ => match star {
                    Some((at, from)) => {
                        star = Some((at, from + 1));
                        (w, n) = (at + 1, from + 1);
                    }
                    None => return false,
                },
            }
        }
        self.want[w..].iter().all(|&c| c == '*')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_fit_what_was_typed() {
        let fits = |text: &str, name: &str| Pattern::new(text).fits(name);
        assert!(fits("*.MP4", "Holiday.mp4") && !fits("*.mp4", "Holiday.mp4.part"));
        assert!(fits("hol", "My Holiday.mp4") && fits("", "anything"));
        assert!(fits("*ab*ab", "xabxabab") && !fits("*ab*abc", "xabxabab"));
        assert!(fits("IMG_????.*", "img_0042.jpg") && !fits("IMG_????.*", "img_42.jpg"));
        assert!(fits("*", "") && fits("a*", "a") && !fits("?", ""));
        assert!(fits("*.log", "übung.LOG") && fits("?bung*", "Übung.log"));
    }

    #[test]
    fn types_come_from_the_ending() {
        assert_eq!(kind(&ending("a.b.MKV")), "Videos");
        assert_eq!(kind(&ending("no ending")), OTHER);
        assert_eq!(ending("Mr. Smith goes"), "");
        assert!(is_picked("mkv", "") && is_picked("mkv", "Videos") && is_picked("mkv", ".mkv"));
        assert!(!is_picked("mkv", "Pictures") && !is_picked("mkv", ".mp4"));
        assert!(is_picked("", ".") && is_picked("", OTHER) && !is_picked("mkv", "."));
        let mut all: Vec<&str> = KINDS.iter().flat_map(|k| k.1.split(' ')).collect();
        let count = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), count, "an ending is listed twice");
    }
}

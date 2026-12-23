use crate::rules::Rules;
use crate::tree::{Kind, Node};
use rayon::prelude::*;
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// Files smaller than this are added up into one row per folder. Keeping every
/// file would take hundreds of MB of memory on a normal disk.
const LISTED: u64 = 1_000_000;

#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub denied: AtomicU64,
    pub cancel: AtomicBool,
    pub now: Mutex<PathBuf>,
    /// Running size of each folder directly inside the root.
    pub top: OnceLock<Vec<(String, AtomicU64)>>,
}

struct Scan<'a> {
    rules: &'a Rules,
    progress: &'a Progress,
    devices: Vec<u64>,
    skip: Vec<PathBuf>,
    /// Files with several hard links, so each one counts once.
    linked: [Mutex<HashSet<(u64, u64)>>; 16],
}

pub fn scan(root: &Path, rules: &Rules, progress: &Progress) -> std::io::Result<Node> {
    let meta = fs::metadata(root)?;
    // Fail here if the root itself can't be read, instead of showing 0 bytes.
    fs::read_dir(root)?;
    dont_download_cloud_files();

    let mut scan = Scan {
        rules,
        progress,
        devices: vec![meta.dev()],
        skip: Vec::new(),
        linked: Default::default(),
    };
    // macOS splits the disk into a system and a data volume that look like one.
    // The data volume is also visible at /System/Volumes/Data, which would
    // count everything twice.
    let volumes = Path::new("/System/Volumes");
    if !root.starts_with(volumes) {
        scan.skip.push(volumes.into());
        if let (Ok(system), Ok(data)) = (fs::metadata("/"), fs::metadata(volumes.join("Data")))
            && system.dev() == meta.dev()
        {
            scan.devices.push(data.dev());
        }
    }

    let pool = rayon::ThreadPoolBuilder::new()
        .stack_size(32 << 20)
        .build()
        .map_err(std::io::Error::other)?;
    let name = root.file_name().unwrap_or(root.as_os_str());
    let mut tree = pool.install(|| scan.folder(root, name, None));
    rules.annotate(&mut tree, root);
    Ok(tree)
}

/// Without this, opening a folder that only exists in iCloud downloads it.
fn dont_download_cloud_files() {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn setiopolicy_np(kind: i32, scope: i32, policy: i32) -> i32;
        }
        // IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES, IOPOL_SCOPE_PROCESS, ..._OFF
        unsafe { setiopolicy_np(3, 0, 1) };
    }
}

impl Scan<'_> {
    fn folder(&self, path: &Path, name: &OsStr, top: Option<usize>) -> Node {
        let mut node = Node::new(name, Kind::Dir);
        if self.progress.cancel.load(Relaxed) {
            return node;
        }
        let entries = match fs::read_dir(path) {
            Ok(entries) => entries,
            Err(e) => {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    node.unreadable = true;
                    self.progress.denied.fetch_add(1, Relaxed);
                }
                return node;
            }
        };
        if let Ok(mut now) = self.progress.now.try_lock() {
            now.clear();
            now.push(path);
        }

        let mut folders = Vec::new();
        let mut small = Node::new("", Kind::Rest);
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            // Never followed: the target is either counted already or outside.
            if kind.is_symlink() {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if kind.is_dir() {
                let path = entry.path();
                if self.devices.contains(&meta.dev()) && !self.skip.contains(&path) {
                    folders.push((path, entry.file_name()));
                }
                continue;
            }
            let name = entry.file_name();
            node.markers |= self.rules.marker_bit(&name);
            // Space used on disk, not the length: sparse files such as VM
            // disks can claim to be much bigger than they are.
            let size = if meta.nlink() > 1 && !self.first_link(&meta) { 0 } else { meta.blocks() * 512 };
            node.size += size;
            node.files += 1;
            if size >= LISTED {
                node.children.push(Node::file(name, size));
            } else {
                small.size += size;
                small.files += 1;
            }
        }
        if small.files > 0 {
            node.children.push(small);
        }

        self.progress.files.fetch_add(node.files, Relaxed);
        self.progress.bytes.fetch_add(node.size, Relaxed);
        if let (Some(i), Some(list)) = (top, self.progress.top.get()) {
            list[i].1.fetch_add(node.size, Relaxed);
        }

        let is_root = self.progress.top.get().is_none();
        if is_root {
            let names = folders.iter().map(|(_, n)| (n.to_string_lossy().into_owned(), AtomicU64::new(0)));
            let _ = self.progress.top.set(names.collect());
        }
        let scan = |(i, (path, name)): (usize, &(PathBuf, OsString))| {
            self.folder(path, name, if is_root { Some(i) } else { top })
        };
        let found: Vec<Node> = folders.par_iter().enumerate().map(scan).collect();
        for child in &found {
            node.size += child.size;
            node.files += child.files;
        }
        node.children.extend(found);
        node.sort();
        node
    }

    fn first_link(&self, meta: &fs::Metadata) -> bool {
        let shard = &self.linked[meta.ino() as usize % self.linked.len()];
        shard.lock().unwrap().insert((meta.dev(), meta.ino()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn links_and_sparse_files() {
        let dir = std::env::temp_dir().join(format!("whybig-test-{}", std::process::id()));
        fs::create_dir_all(dir.join("a")).unwrap();
        fs::create_dir_all(dir.join("b")).unwrap();
        fs::write(dir.join("a/big"), vec![1u8; 3_000_000]).unwrap();
        fs::hard_link(dir.join("a/big"), dir.join("b/same")).unwrap();
        symlink(dir.join("a"), dir.join("b/loop")).unwrap();
        fs::File::create(dir.join("b/sparse")).unwrap().set_len(1 << 32).unwrap();

        let rules = Rules::load(Path::new("/Users/sam"));
        let tree = scan(&dir, &rules, &Progress::default()).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        assert_eq!(tree.files, 3);
        assert!((3_000_000..3_200_000).contains(&tree.size), "{}", tree.size);
    }
}

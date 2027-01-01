use crate::rules::Rules;
use crate::tree::{Kind, Node};
use crate::list::{Entry, list};
use rayon::prelude::*;
use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

const LISTED: u64 = 1_000_000;

#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub denied: AtomicU64,
    pub cancel: AtomicBool,
    pub now: Mutex<PathBuf>,
    pub top: OnceLock<Vec<(String, AtomicU64)>>,
}

struct Scan<'a> {
    rules: &'a Rules,
    progress: &'a Progress,
    devices: Vec<u64>,
    linked: [Mutex<HashSet<(u64, u64)>>; 16],
}

pub fn scan(root: &Path, rules: &Rules, progress: &Progress) -> std::io::Result<Node> {
    let meta = fs::metadata(root)?;
    fs::read_dir(root)?;
    dont_download_cloud_files();

    let mut scan = Scan {
        rules,
        progress,
        devices: vec![meta.dev()],
        linked: Default::default(),
    };
    if !root.starts_with("/System/Volumes")
        && let (Ok(system), Ok(data)) = (fs::metadata("/"), fs::metadata("/System/Volumes/Data"))
        && system.dev() == meta.dev()
    {
        scan.devices.push(data.dev());
    }

    // APFS gets slower with more than 8.
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(if cfg!(target_os = "macos") { cores.min(8) } else { cores })
        .stack_size(32 << 20)
        .build()
        .map_err(std::io::Error::other)?;
    let name = root.file_name().unwrap_or(root.as_os_str());
    let mut tree = Node::new(name, Kind::Dir);
    pool.install(|| scan.folder(root, &mut tree, None));
    rules.annotate(&mut tree, root);
    Ok(tree)
}

fn dont_download_cloud_files() {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn setiopolicy_np(kind: i32, scope: i32, policy: i32) -> i32;
        }
        // IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES, off for this process
        unsafe { setiopolicy_np(3, 0, 1) };
    }
}

impl Scan<'_> {
    fn folder(&self, path: &Path, node: &mut Node, top: Option<usize>) {
        if self.progress.cancel.load(Relaxed) {
            return;
        }
        if let Ok(mut now) = self.progress.now.try_lock() {
            now.clear();
            now.push(path);
        }

        let mut small = Node::new("", Kind::Rest);
        let listed = list(path, |entry| {
            if entry.dir {
                if self.devices.contains(&entry.dev) {
                    node.children.push(Node::new(entry.name, Kind::Dir));
                }
                return;
            }
            node.markers |= self.rules.marker_bit(entry.name);
            let size = if entry.links > 1 && !self.first_link(&entry) { 0 } else { entry.size };
            node.size += size;
            node.files += 1;
            if size >= LISTED {
                node.children.push(Node::file(entry.name, size));
            } else {
                small.size += size;
                small.files += 1;
            }
        });
        if listed.is_err_and(|e| e.kind() == ErrorKind::PermissionDenied) {
            node.unreadable = true;
            self.progress.denied.fetch_add(1, Relaxed);
        }
        // /System/Volumes/Data is the same disk again.
        if path == Path::new("/System") {
            node.children.retain(|c| *c.name != *"Volumes");
        }
        if small.files > 0 {
            node.children.push(small);
        }
        node.children.shrink_to_fit();

        self.progress.files.fetch_add(node.files, Relaxed);
        self.progress.bytes.fetch_add(node.size, Relaxed);
        if let (Some(i), Some(list)) = (top, self.progress.top.get()) {
            list[i].1.fetch_add(node.size, Relaxed);
        }

        let is_root = top.is_none();
        if is_root {
            let names = node.children.iter().map(|c| (c.name.to_string_lossy().into_owned(), AtomicU64::new(0)));
            let _ = self.progress.top.set(names.collect());
        }
        node.children.par_iter_mut().enumerate().filter(|(_, c)| c.kind == Kind::Dir).for_each(|(i, child)| {
            self.folder(&path.join(&*child.name), child, top.or(Some(i)));
        });
        for child in node.children.iter().filter(|c| c.kind == Kind::Dir) {
            node.size += child.size;
            node.files += child.files;
        }
        node.sort();
    }

    fn first_link(&self, entry: &Entry) -> bool {
        let shard = &self.linked[entry.ino as usize % self.linked.len()];
        shard.lock().unwrap().insert((entry.dev, entry.ino))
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

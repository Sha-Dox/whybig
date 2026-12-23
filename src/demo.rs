//! A made-up disk for --demo. Nothing here touches real files.

use crate::rules::Rules;
use crate::scan::Progress;
use crate::tree::{Kind, Node};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

pub const HOME: &str = "/Users/sam";

pub fn scan(rules: &Rules, progress: &Progress, pause: Duration) -> Node {
    let lines: Vec<(u64, u64, &str)> = include_str!("demo.txt")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let mut parts = l.splitn(3, ' ');
            let mut next = || parts.next().expect("size, files, path");
            let mb: f64 = next().parse().expect("size");
            ((mb * 1e6) as u64, next().parse().expect("files"), next().trim_start_matches("~/"))
        })
        .collect();

    let mut top: Vec<(String, AtomicU64)> = Vec::new();
    for (_, _, path) in &lines {
        let name = path.split('/').next().unwrap();
        if !top.iter().any(|(n, _)| n == name) {
            top.push((name.into(), AtomicU64::new(0)));
        }
    }
    let _ = progress.top.set(top);

    let mut root = Node::new("sam", Kind::Dir);
    for (size, files, path) in lines {
        if progress.cancel.load(Relaxed) {
            break;
        }
        let name = path.split('/').next().unwrap();
        if let Some((_, sum)) = progress.top.get().unwrap().iter().find(|(n, _)| n == name) {
            sum.fetch_add(size, Relaxed);
        }
        progress.files.fetch_add(files, Relaxed);
        progress.bytes.fetch_add(size, Relaxed);
        *progress.now.lock().unwrap() = Path::new(HOME).join(path);
        std::thread::sleep(pause);

        let (folder, file) = path.rsplit_once('/').unwrap();
        insert(&mut root, folder, file, size, files, rules);
    }
    sort(&mut root);
    rules.annotate(&mut root, Path::new(HOME));
    root
}

fn insert(node: &mut Node, folder: &str, file: &str, size: u64, files: u64, rules: &Rules) {
    node.size += size;
    node.files += files;
    if folder.is_empty() {
        node.markers |= rules.marker_bit(file.as_ref());
        node.children.push(if size >= 1_000_000 && !file.is_empty() {
            Node::file(file, size)
        } else {
            Node { size, files, ..Node::new("", Kind::Rest) }
        });
        return;
    }
    let (name, rest) = folder.split_once('/').unwrap_or((folder, ""));
    let i = node.children.iter().position(|c| c.name == name).unwrap_or_else(|| {
        node.children.push(Node::new(name, Kind::Dir));
        node.children.len() - 1
    });
    insert(&mut node.children[i], rest, file, size, files, rules);
}

fn sort(node: &mut Node) {
    node.children.iter_mut().for_each(sort);
    node.sort();
}

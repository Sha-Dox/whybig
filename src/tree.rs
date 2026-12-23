use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Dir,
    File,
    /// Files too small to list one by one.
    Rest,
}

#[derive(Debug)]
pub struct Node {
    pub name: OsString,
    pub kind: Kind,
    pub size: u64,
    pub files: u64,
    pub unreadable: bool,
    /// Bitmask of the marker files (Cargo.toml, package.json...) in this folder.
    pub markers: u64,
    pub rule: Option<u16>,
    /// The rule matched a parent folder, not this one.
    pub inherited: bool,
    /// Sorted, biggest first.
    pub children: Vec<Node>,
}

impl Node {
    pub fn new(name: impl AsRef<OsStr>, kind: Kind) -> Self {
        Node {
            name: name.as_ref().to_owned(),
            kind,
            size: 0,
            files: 0,
            unreadable: false,
            markers: 0,
            rule: None,
            inherited: false,
            children: Vec::new(),
        }
    }

    pub fn file(name: impl AsRef<OsStr>, size: u64) -> Self {
        Node { size, files: 1, ..Node::new(name, Kind::File) }
    }

    pub fn sort(&mut self) {
        self.children.sort_unstable_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
    }

    pub fn at(&self, index: &[usize]) -> &Node {
        index.iter().fold(self, |node, &i| &node.children[i])
    }

    pub fn path(&self, root: &Path, index: &[usize]) -> PathBuf {
        let mut path = root.to_path_buf();
        let mut node = self;
        for &i in index {
            node = &node.children[i];
            path.push(&node.name);
        }
        path
    }

    /// Takes a node out and subtracts it from every folder above it.
    pub fn remove(&mut self, index: &[usize]) -> Node {
        let (&i, rest) = index.split_first().expect("the root can't be removed");
        let gone = if rest.is_empty() {
            self.children.remove(i)
        } else {
            self.children[i].remove(rest)
        };
        self.size -= gone.size;
        self.files -= gone.files;
        gone
    }

    /// Position after re-sorting a folder, so the cursor can follow it.
    pub fn resort(&mut self, index: &[usize]) -> Vec<usize> {
        let Some((&i, rest)) = index.split_first() else { return Vec::new() };
        let mut out = vec![0];
        out.extend(self.children[i].resort(rest));
        let name = self.children[i].name.clone();
        self.sort();
        out[0] = self.children.iter().position(|c| c.name == name).unwrap_or(0);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str, children: Vec<Node>) -> Node {
        let mut n = Node::new(name, Kind::Dir);
        n.size = children.iter().map(|c| c.size).sum();
        n.files = children.iter().map(|c| c.files).sum();
        n.children = children;
        n.sort();
        n
    }

    #[test]
    fn removing_updates_parents_and_order() {
        let mut root = dir("r", vec![
            dir("a", vec![Node::file("big", 80), Node::file("small", 5)]),
            dir("b", vec![Node::file("mid", 40)]),
        ]);
        assert_eq!(root.remove(&[0, 0]).size, 80);
        assert_eq!((root.size, root.files), (45, 2));
        let moved = root.resort(&[0]);
        assert_eq!(moved, [1]);
        assert_eq!(root.at(&moved).name, "a");
    }
}

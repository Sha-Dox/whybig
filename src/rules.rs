use crate::tree::{Kind, Node};
use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Safety {
    Safe,
    Careful,
    Keep,
    Unknown,
}

impl Safety {
    pub fn label(self) -> &'static str {
        match self {
            Safety::Safe => "SAFE",
            Safety::Careful => "CAREFUL",
            Safety::Keep => "KEEP",
            Safety::Unknown => "UNKNOWN",
        }
    }
}

struct Pattern {
    anchored: bool,
    parts: Vec<String>,
}

impl Pattern {
    fn matches(&self, path: &[String]) -> bool {
        if path.len() < self.parts.len() || (self.anchored && path.len() != self.parts.len()) {
            return false;
        }
        let tail = &path[path.len() - self.parts.len()..];
        self.parts.iter().zip(tail).all(|(p, name)| glob(p, name))
    }

    /// When several rules match, the most exact one wins.
    fn weight(&self) -> usize {
        let exact = self.parts.iter().filter(|p| !p.contains('*')).count();
        self.anchored as usize * 1000 + self.parts.len() * 10 + exact
    }
}

fn glob(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == name,
        Some((start, end)) => {
            name.len() >= start.len() + end.len() && name.starts_with(start) && name.ends_with(end)
        }
    }
}

pub struct Rule {
    pub title: String,
    pub safety: Safety,
    pub what: String,
    pub lose: String,
    pub hint: Option<String>,
    folder_only: bool,
    beside: u64,
    contains: u64,
    patterns: Vec<Pattern>,
}

pub struct Rules {
    list: Vec<Rule>,
    markers: Vec<String>,
    /// Rules by the last part of their path, so most folders need one lookup.
    by_name: HashMap<String, Vec<(usize, usize)>>,
    wildcards: Vec<(usize, usize)>,
    home: Vec<String>,
}

/// What we know about the folders above the one being looked at.
#[derive(Clone, Copy, Default)]
struct Above {
    rule: Option<u16>,
    markers: u64,
    /// Inside an app, a hidden folder or the system. A node_modules in there
    /// belongs to a program, and deleting it would break that program.
    managed: bool,
}

fn split(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

impl Rules {
    pub fn load(home: &Path) -> Rules {
        Self::parse(include_str!("../rules.txt"), home).expect("rules.txt is checked by the tests")
    }

    fn parse(text: &str, home: &Path) -> Result<Rules, String> {
        let mut rules = Rules {
            list: Vec::new(),
            markers: Vec::new(),
            by_name: HashMap::new(),
            wildcards: Vec::new(),
            home: split(home),
        };
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            let fail = |why: &str| Err(format!("rules.txt line {}: {why}", n + 1));
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(title) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                rules.list.push(Rule {
                    title: title.into(),
                    safety: Safety::Unknown,
                    what: String::new(),
                    lose: String::new(),
                    hint: None,
                    folder_only: false,
                    beside: 0,
                    contains: 0,
                    patterns: Vec::new(),
                });
                continue;
            }
            let Some((key, value)) = line.split_once(':') else { return fail("expected \"key: value\"") };
            let value = value.trim();
            let marker = match key {
                "beside" | "contains" => rules.marker(value),
                _ => 0,
            };
            let pattern = (key == "path").then(|| rules.pattern(value));
            let Some(rule) = rules.list.last_mut() else { return fail("this is not under a [name]") };
            match key {
                "path" => rule.patterns.extend(pattern),
                "beside" => rule.beside |= marker,
                "contains" => rule.contains |= marker,
                "what" => rule.what = value.into(),
                "lose" => rule.lose = value.into(),
                "hint" => rule.hint = Some(value.into()),
                "only" if value == "folder" => rule.folder_only = true,
                "safety" => {
                    rule.safety = match value {
                        "safe" => Safety::Safe,
                        "careful" => Safety::Careful,
                        "keep" => Safety::Keep,
                        _ => return fail("safety must be safe, careful or keep"),
                    }
                }
                _ => return fail("unknown setting"),
            }
        }
        for (r, rule) in rules.list.iter().enumerate() {
            if rule.safety == Safety::Unknown || rule.what.is_empty() || rule.lose.is_empty() || rule.patterns.is_empty() {
                return Err(format!("[{}] needs path, safety, what and lose", rule.title));
            }
            for (p, pattern) in rule.patterns.iter().enumerate() {
                match pattern.parts.last() {
                    Some(last) if !last.contains('*') => {
                        rules.by_name.entry(last.clone()).or_default().push((r, p))
                    }
                    _ => rules.wildcards.push((r, p)),
                }
            }
        }
        Ok(rules)
    }

    fn pattern(&self, text: &str) -> Pattern {
        let own = |s: &str| s.split('/').filter(|p| !p.is_empty()).map(String::from).collect::<Vec<_>>();
        match text.strip_prefix('~') {
            Some(rest) => Pattern { anchored: true, parts: [self.home.clone(), own(rest)].concat() },
            None => Pattern { anchored: text.starts_with('/'), parts: own(text) },
        }
    }

    fn marker(&mut self, name: &str) -> u64 {
        let i = self.markers.iter().position(|m| m == name).unwrap_or_else(|| {
            self.markers.push(name.into());
            self.markers.len() - 1
        });
        assert!(i < 64, "too many marker files");
        1 << i
    }

    /// The bit for a file name, or 0 if no rule cares about it.
    pub fn marker_bit(&self, name: &std::ffi::OsStr) -> u64 {
        self.markers.iter().position(|m| name == m.as_str()).map_or(0, |i| 1 << i)
    }

    pub fn get(&self, node: &Node) -> Option<&Rule> {
        node.rule.map(|i| &self.list[i as usize])
    }

    pub fn safety(&self, node: &Node) -> Safety {
        self.get(node).map_or(Safety::Unknown, |r| r.safety)
    }

    /// Labels the whole tree. `root` is where the tree was scanned from.
    pub fn annotate(&self, tree: &mut Node, root: &Path) {
        // Walk down to the root first: scanning a folder inside DerivedData
        // should still say it's DerivedData.
        let mut above = Above::default();
        let mut path = Vec::new();
        let mut on_disk = std::path::PathBuf::from("/");
        let parts = split(root);
        for part in &parts[..parts.len().saturating_sub(1)] {
            path.push(part.clone());
            on_disk.push(part);
            let markers = (self.markers.iter().enumerate())
                .filter(|(_, m)| on_disk.join(m).exists())
                .fold(0, |bits, (i, _)| bits | 1 << i);
            let (rule, _) = self.find(&path, markers, above);
            above = self.descend(&path, rule, markers, above);
        }
        path.extend(parts.last().cloned());
        self.label(tree, &mut path, above);
    }

    fn label(&self, node: &mut Node, path: &mut Vec<String>, above: Above) {
        (node.rule, node.inherited) = match node.kind {
            Kind::Dir => self.find(path, node.markers, above),
            _ => (above.rule, true),
        };
        if node.children.is_empty() {
            return;
        }
        let here = self.descend(path, node.rule, node.markers, above);
        for child in &mut node.children {
            path.push(child.name.to_string_lossy().into_owned());
            self.label(child, path, here);
            path.pop();
        }
    }

    fn descend(&self, path: &[String], rule: Option<u16>, markers: u64, above: Above) -> Above {
        Above {
            rule: rule.filter(|&r| !self.list[r as usize].folder_only),
            markers,
            managed: above.managed || self.is_managed(path),
        }
    }

    fn is_managed(&self, path: &[String]) -> bool {
        let Some(name) = path.last() else { return false };
        const SYSTEM: [&str; 9] =
            ["System", "Library", "Applications", "usr", "opt", "private", "bin", "sbin", "nix"];
        name.starts_with('.')
            || [".app", ".photoslibrary", ".framework"].iter().any(|ext| name.ends_with(ext))
            || (path.len() == 1 && SYSTEM.contains(&name.as_str()))
            || (path.len() == self.home.len() + 1 && path.starts_with(&self.home) && name == "Library")
    }

    fn find(&self, path: &[String], markers: u64, above: Above) -> (Option<u16>, bool) {
        let disposable = above.rule.is_some_and(|r| self.list[r as usize].safety != Safety::Keep);
        let named = path.last().and_then(|n| self.by_name.get(n)).into_iter().flatten();
        let best = named
            .chain(&self.wildcards)
            .filter(|&&(r, p)| {
                let (rule, pattern) = (&self.list[r], &self.list[r].patterns[p]);
                (pattern.anchored || !(above.managed || disposable))
                    && above.markers & rule.beside == rule.beside
                    && markers & rule.contains == rule.contains
                    && pattern.matches(path)
            })
            .max_by_key(|&&(r, p)| self.list[r].patterns[p].weight());
        match best {
            Some(&(r, _)) => (Some(r as u16), false),
            None => (above.rule, true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Rules {
        Rules::parse(include_str!("../rules.txt"), Path::new("/Users/sam")).unwrap()
    }

    /// Builds a chain of folders. "name+file" puts a marker file in that folder.
    fn check(path: &str) -> (Option<String>, Safety) {
        let rules = rules();
        let mut parts = path.split('/').filter(|p| !p.is_empty()).rev();
        let make = |part: &str| {
            let (name, marker) = part.split_once('+').unwrap_or((part, ""));
            let mut n = Node::new(name, Kind::Dir);
            n.markers = rules.marker_bit(marker.as_ref());
            n
        };
        let mut tree = make(parts.next().unwrap());
        for part in parts {
            let mut up = make(part);
            up.children.push(tree);
            tree = up;
        }
        let mut root = Node::new("/", Kind::Dir);
        root.children.push(tree);
        rules.annotate(&mut root, Path::new("/"));
        let mut n = &root;
        while let Some(c) = n.children.first() {
            n = c;
        }
        (rules.get(n).map(|r| r.title.clone()), rules.safety(n))
    }

    fn title(path: &str) -> String {
        check(path).0.unwrap_or_default()
    }

    #[test]
    fn known_folders() {
        assert_eq!(title("/Users/sam/Library/Developer/Xcode/DerivedData"), "Xcode DerivedData");
        assert_eq!(title("/Users/sam/Library/Developer/Xcode/DerivedData/App-x/Build"), "Xcode DerivedData");
        assert_eq!(title("/Users/sam/code/site+package.json/node_modules"), "node_modules");
        assert_eq!(title("/Users/sam/Documents/site+package.json/node_modules"), "node_modules");
        assert_eq!(title("/Users/sam/code/x/env+pyvenv.cfg"), "Python environment");
        assert_eq!(title("/Users/sam/Library/Caches/Homebrew"), "Homebrew downloads");
        assert_eq!(title("/Users/sam/Library/Caches/com.foo"), "App cache");
        assert_eq!(title("/Applications/Foo.app"), "App");
        assert_eq!(title("/Users/sam/Library/Mobile Documents/.Trash/x"), "Trash");
    }

    #[test]
    fn unsure_means_unknown() {
        assert_eq!(check("/Users/sam/code/target").1, Safety::Unknown);
        assert_eq!(check("/Users/sam/code/node_modules").1, Safety::Unknown);
        assert_eq!(check("/Users/sam/stuff").1, Safety::Unknown);
        assert_eq!(check("/Users/sam/Library/Application Support/Foo").1, Safety::Unknown);
        // someone else's home folder
        assert_eq!(check("/Users/kim/Library/Developer/Xcode/DerivedData").1, Safety::Unknown);
    }

    #[test]
    fn never_safe_inside_programs() {
        for path in [
            "/Applications/Foo.app/Contents/app+package.json/node_modules",
            "/Users/sam/.vscode/extensions/foo+package.json/node_modules",
            "/Users/sam/.foo/plugin+package.json/node_modules",
            "/Users/sam/Library/Application Support/Foo/app+package.json/node_modules",
            "/usr/local/lib/npm+package.json/node_modules",
            "/Users/sam/Downloads/Foo.app/Contents/app+package.json/node_modules",
        ] {
            assert_ne!(check(path).1, Safety::Safe, "{path}");
        }
    }

    #[test]
    fn scanning_from_inside_a_known_folder() {
        let mut tree = Node::new("App-x", Kind::Dir);
        let rules = rules();
        rules.annotate(&mut tree, Path::new("/Users/sam/Library/Developer/Xcode/DerivedData/App-x"));
        assert_eq!(rules.safety(&tree), Safety::Safe);
        assert!(tree.inherited);
    }
}

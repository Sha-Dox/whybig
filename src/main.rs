mod demo;
mod remove;
mod rules;
mod scan;
mod tree;
mod treemap;
mod ui;

use rules::{Rules, Safety};
use scan::Progress;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;
use tree::Node;

const HELP: &str = "\
whybig shows what's filling your disk, and whether you can delete it.

Usage: whybig [folder]     look at a folder (default: your home folder)
       whybig --demo       try it on a made-up disk

  --plain      print the result instead of opening the interface
  --version    print the version
  --help       print this";

fn main() -> ExitCode {
    let (mut demo, mut plain, mut folder) = (false, false, None);
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("--demo") => demo = true,
            Some("--plain") => plain = true,
            Some("-h" | "--help") => {
                println!("{HELP}");
                return ExitCode::SUCCESS;
            }
            Some("-V" | "--version") => {
                println!("whybig {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            Some(flag) if flag.starts_with('-') => return fail(&format!("unknown option {flag}\n\n{HELP}")),
            _ if folder.is_some() => return fail("only one folder at a time"),
            _ => folder = Some(PathBuf::from(arg)),
        }
    }

    let home = if demo { Some(PathBuf::from(demo::HOME)) } else { std::env::home_dir() };
    let Some(home) = home else { return fail("can't find your home folder") };
    let root = if demo {
        home.clone()
    } else {
        let folder = folder.unwrap_or_else(|| home.clone());
        match folder.canonicalize() {
            Ok(path) if path.is_dir() => path,
            Ok(_) => return fail(&format!("{} is a file, not a folder", folder.display())),
            Err(e) => return fail(&format!("{}: {e}", folder.display())),
        }
    };
    let home = home.canonicalize().unwrap_or(home);
    let rules = Rules::load(&home);

    if plain || !std::io::stdout().is_terminal() {
        let progress = Progress::default();
        let tree = if demo {
            Ok(demo::scan(&rules, &progress, Duration::ZERO))
        } else {
            scan::scan(&root, &rules, &progress)
        };
        return match tree {
            // A closed pipe (whybig --plain | head) is not worth reporting.
            Ok(tree) => print(&tree, &root, &home, &rules).map_or(ExitCode::SUCCESS, |_| ExitCode::SUCCESS),
            Err(e) => fail(&format!("{}: {e}", root.display())),
        };
    }
    match ui::run(root, home, rules, demo) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(&e.to_string()),
    }
}

fn fail(message: &str) -> ExitCode {
    eprintln!("whybig: {message}");
    ExitCode::FAILURE
}

fn print(tree: &Node, root: &Path, home: &Path, rules: &Rules) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}  {}, {} files\n", tilde(root, home), size(tree.size), commas(tree.files))?;
    for node in tree.children.iter().take(20) {
        writeln!(out, "{:>8}  {:<8} {}", size(node.size), rules.safety(node).label(), ui::name(node))?;
    }
    let found = find_known(tree, rules);
    if !found.is_empty() {
        writeln!(out, "\nCan be cleaned up:\n")?;
    }
    for index in found.iter().take(20) {
        let node = tree.at(index);
        let title = rules.get(node).map_or("", |r| &r.title);
        let path = tilde(&tree.path(root, index), home);
        writeln!(out, "{:>8}  {:<8} {title}  {path}", size(node.size), rules.safety(node).label())?;
    }
    Ok(())
}

/// Every folder marked SAFE or CAREFUL, biggest first. Doesn't look inside the
/// ones it finds, so the sizes can be added up.
pub fn find_known(tree: &Node, rules: &Rules) -> Vec<Vec<usize>> {
    fn walk(node: &Node, rules: &Rules, index: &mut Vec<usize>, out: &mut Vec<(u64, Vec<usize>)>) {
        for (i, child) in node.children.iter().enumerate() {
            // Sorted by size, so the rest is even smaller.
            if child.size < 1_000_000 {
                break;
            }
            index.push(i);
            match rules.safety(child) {
                Safety::Safe | Safety::Careful if !child.inherited => out.push((child.size, index.clone())),
                _ => walk(child, rules, index, out),
            }
            index.pop();
        }
    }
    let mut out = Vec::new();
    walk(tree, rules, &mut Vec::new(), &mut out);
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out.into_iter().map(|(_, index)| index).collect()
}

/// Decimal units, the same as Finder.
pub fn size(bytes: u64) -> String {
    let mut n = bytes as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if n < 999.5 {
            return if n < 9.95 && unit != "B" { format!("{n:.1} {unit}") } else { format!("{n:.0} {unit}") };
        }
        n /= 1000.0;
    }
    format!("{n:.1} TB")
}

pub fn commas(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn tilde(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatting() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1500), "1.5 KB");
        assert_eq!(size(999_600), "1.0 MB");
        assert_eq!(size(38_050_000_000), "38 GB");
        assert_eq!(size(2_340_000_000_000), "2.3 TB");
        assert_eq!(commas(1234567), "1,234,567");
        assert_eq!(commas(999), "999");
    }

    #[test]
    fn demo_adds_up() {
        let rules = Rules::load(Path::new(demo::HOME));
        let tree = demo::scan(&rules, &Progress::default(), Duration::ZERO);
        assert_eq!(tree.size, tree.children.iter().map(|c| c.size).sum::<u64>());
        let titles: Vec<_> = find_known(&tree, &rules)
            .iter()
            .map(|i| rules.get(tree.at(i)).unwrap().title.clone())
            .collect();
        assert_eq!(titles[0], "Xcode DerivedData");
        for title in ["Docker", "node_modules", "Rust build files", "Python environment", "Next.js build"] {
            assert!(titles.iter().any(|t| t == title), "{title}");
        }
    }
}

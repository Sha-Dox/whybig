use crate::rules::{Rules, Safety};
use crate::scan::{self, Progress};
use crate::tree::{Kind, Node};
use crate::{commas, demo, find_known, remove, size, tilde, treemap};
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
    MouseButton, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};
use ratatui::{DefaultTerminal, Frame};
use std::io::{self, stdout};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const DIM: Color = Color::Indexed(244);

struct Shade {
    text: Color,
    tile: Color,
    picked: Color,
}

fn shade(safety: Safety) -> Shade {
    let [text, tile, picked] = match safety {
        Safety::Safe => [71, 22, 77],
        Safety::Careful => [172, 94, 214],
        Safety::Keep => [68, 24, 74],
        Safety::Unknown => [245, 238, 250],
    };
    Shade { text: Color::Indexed(text), tile: Color::Indexed(tile), picked: Color::Indexed(picked) }
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    Both,
    List,
    Map,
}

#[derive(Clone, Copy, PartialEq)]
enum Popup {
    None,
    Details,
    Trash,
}

struct App {
    root: PathBuf,
    home: PathBuf,
    rules: Rules,
    demo: bool,
    tree: Node,
    /// The open folder, as positions in the tree.
    here: Vec<usize>,
    /// Showing everything recognized on the disk instead of one folder.
    known: bool,
    rows: Vec<Vec<usize>>,
    picked: usize,
    scroll: usize,
    view: View,
    popup: Popup,
    status: Option<String>,
    safe_total: u64,
    unreadable: u64,
    // Where things were drawn last, for the mouse.
    list_area: Rect,
    tiles: Vec<Rect>,
}

pub fn run(root: PathBuf, home: PathBuf, rules: Rules, demo: bool) -> io::Result<()> {
    let mut terminal = ratatui::try_init()?;
    let _ = execute!(stdout(), EnableMouseCapture);
    let result = session(&mut terminal, root, home, rules, demo);
    let _ = execute!(stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}

fn session(terminal: &mut DefaultTerminal, root: PathBuf, home: PathBuf, rules: Rules, demo: bool) -> io::Result<()> {
    let progress = Progress::default();
    let title = tilde(&root, &home);
    let Some(tree) = watch_scan(terminal, &title, &progress, || {
        if demo {
            Ok(demo::scan(&rules, &progress, Duration::from_millis(30)))
        } else {
            scan::scan(&root, &rules, &progress)
        }
    })?
    else {
        return Ok(());
    };

    let mut app = App {
        root,
        home,
        rules,
        demo,
        tree,
        here: Vec::new(),
        known: false,
        rows: Vec::new(),
        picked: 0,
        scroll: 0,
        view: View::Both,
        popup: Popup::None,
        status: None,
        safe_total: 0,
        unreadable: progress.denied.load(Relaxed),
        list_area: Rect::default(),
        tiles: Vec::new(),
    };
    app.count_safe();
    app.fill();
    if app.unreadable > 0 {
        app.status = Some(format!(
            "{} folders couldn't be read, so their sizes are missing. To include them, turn on Full Disk Access for your terminal in System Settings.",
            commas(app.unreadable)
        ));
    }
    loop {
        terminal.draw(|frame| app.draw(frame))?;
        match event::read()? {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                let ctrl_c = key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
                if ctrl_c || !app.key(key.code) {
                    break;
                }
            }
            Event::Mouse(mouse) if app.popup == Popup::None => match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => app.click(Position::new(mouse.column, mouse.row)),
                MouseEventKind::ScrollDown => app.step(1),
                MouseEventKind::ScrollUp => app.step(-1),
                _ => {}
            },
            _ => {}
        }
    }
    // Freeing a few million nodes takes a noticeable moment. The process is
    // about to end anyway.
    std::mem::forget(app.tree);
    Ok(())
}

/// Runs the scan on another thread and shows how it's going. None if cancelled.
fn watch_scan(
    terminal: &mut DefaultTerminal,
    title: &str,
    progress: &Progress,
    scan: impl FnOnce() -> io::Result<Node> + Send,
) -> io::Result<Option<Node>> {
    let started = Instant::now();
    std::thread::scope(|threads| {
        let (send, done) = mpsc::channel();
        threads.spawn(move || send.send(scan()));
        loop {
            match done.recv_timeout(Duration::from_millis(60)) {
                Ok(tree) => return tree.map(Some),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return Err(io::Error::other("the scan stopped unexpectedly")),
            }
            let drawn = terminal.draw(|frame| draw_scan(frame, title, progress, started));
            let mut stop = drawn.is_err();
            while event::poll(Duration::ZERO)? {
                if let Event::Key(key) = event::read()? {
                    stop |= matches!(key.code, KeyCode::Esc | KeyCode::Char('q' | 'c'));
                }
            }
            if stop {
                progress.cancel.store(true, Relaxed);
                return drawn.map(|_| None);
            }
        }
    })
}

fn draw_scan(frame: &mut Frame, title: &str, progress: &Progress, started: Instant) {
    let [head, _, body, foot] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(2),
    ])
    .horizontal_margin(1)
    .areas(frame.area());
    let total = progress.bytes.load(Relaxed);
    let counts = format!(
        "{}  {} files  {}s",
        size(total),
        commas(progress.files.load(Relaxed)),
        started.elapsed().as_secs()
    );
    split_line(frame, head, vec!["Scanning ".into(), title.to_owned().bold()], counts.into());

    let mut top: Vec<(u64, &str)> = progress.top.get().map_or(Vec::new(), |list| {
        list.iter().map(|(name, sum)| (sum.load(Relaxed), name.as_str())).filter(|t| t.0 > 0).collect()
    });
    top.sort_unstable_by(|a, b| b.cmp(a));
    let biggest = top.first().map_or(1, |t| t.0);
    let lines: Vec<Line> = top
        .iter()
        .take(body.height as usize)
        .map(|&(bytes, name)| {
            let bar = bar(bytes, biggest, 20);
            Line::from(vec![format!("{:>8}  ", size(bytes)).into(), bar.fg(DIM), format!("  {name}").into()])
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), body);

    let now = progress.now.lock().unwrap().display().to_string();
    let now = Line::from(cut(&now, foot.width as usize)).fg(DIM);
    frame.render_widget(Text::from(vec![now, keys(&[("esc", "cancel")])]), foot);
}

impl App {
    fn node(&self) -> Option<&Node> {
        self.rows.get(self.picked).map(|index| self.tree.at(index))
    }

    fn fill(&mut self) {
        self.rows = if self.known {
            find_known(&self.tree, &self.rules)
        } else {
            let count = self.tree.at(&self.here).children.len();
            (0..count).map(|i| [&self.here[..], &[i]].concat()).collect()
        };
        self.picked = self.picked.min(self.rows.len().saturating_sub(1));
    }

    fn count_safe(&mut self) {
        self.safe_total = find_known(&self.tree, &self.rules)
            .iter()
            .map(|index| self.tree.at(index))
            .filter(|node| self.rules.safety(node) == Safety::Safe)
            .map(|node| node.size)
            .sum();
    }

    fn show(&mut self, folder: Vec<usize>, picked: usize) {
        self.known = false;
        self.here = folder;
        self.picked = picked;
        self.scroll = 0;
        self.fill();
    }

    fn step(&mut self, by: isize) {
        let last = self.rows.len().saturating_sub(1);
        self.picked = self.picked.saturating_add_signed(by).min(last);
    }

    fn enter(&mut self) {
        let Some(node) = self.node() else { return };
        match node.kind {
            Kind::Dir if node.unreadable => self.status = Some("macOS didn't allow reading this folder.".into()),
            Kind::Dir if node.children.is_empty() => self.status = Some("This folder is empty.".into()),
            Kind::Dir => self.show(self.rows[self.picked].clone(), 0),
            Kind::File => self.status = Some("This is a file. Press o to show it in Finder.".into()),
            Kind::Rest => self.status = Some("These files are each smaller than 1 MB, so they're counted together.".into()),
        }
    }

    fn back(&mut self) {
        if self.known {
            self.show(self.here.clone(), 0);
        } else if let Some(last) = self.here.pop() {
            self.show(self.here.clone(), last);
        }
    }

    fn click(&mut self, at: Position) {
        self.status = None;
        let hit = if self.list_area.contains(at) {
            Some(self.scroll + (at.y - self.list_area.y) as usize).filter(|&i| i < self.rows.len())
        } else {
            self.tiles.iter().position(|tile| tile.contains(at))
        };
        match hit {
            Some(i) if i == self.picked => self.enter(),
            Some(i) => self.picked = i,
            None => {}
        }
    }

    /// Returns false to quit.
    fn key(&mut self, key: KeyCode) -> bool {
        self.status = None;
        if self.popup != Popup::None {
            let trash = self.popup == Popup::Trash;
            self.popup = Popup::None;
            if trash {
                match key {
                    KeyCode::Char('y') => self.trash(),
                    _ => self.status = Some("Nothing was moved.".into()),
                }
            }
            return true;
        }
        let page = self.list_area.height.max(2) as isize - 1;
        match key {
            KeyCode::Char('q') => return false,
            KeyCode::Down | KeyCode::Char('j') => self.step(1),
            KeyCode::Up | KeyCode::Char('k') => self.step(-1),
            KeyCode::PageDown => self.step(page),
            KeyCode::PageUp => self.step(-page),
            KeyCode::Home | KeyCode::Char('g') => self.picked = 0,
            KeyCode::End | KeyCode::Char('G') => self.step(isize::MAX),
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => self.enter(),
            KeyCode::Backspace | KeyCode::Left | KeyCode::Esc | KeyCode::Char('h') => self.back(),
            KeyCode::Tab => {
                self.view = match self.view {
                    View::Both => View::Map,
                    View::Map => View::List,
                    View::List => View::Both,
                }
            }
            KeyCode::Char('f') => {
                self.known = !self.known;
                self.picked = 0;
                self.scroll = 0;
                self.fill();
            }
            KeyCode::Char('?') if self.node().is_some() => self.popup = Popup::Details,
            KeyCode::Char('o') => self.reveal(),
            KeyCode::Char('d') => match self.why_not_trash() {
                Some(reason) => self.status = Some(reason),
                None => self.popup = Popup::Trash,
            },
            _ => {}
        }
        true
    }

    fn path(&self) -> PathBuf {
        self.tree.path(&self.root, &self.rows[self.picked])
    }

    fn reveal(&mut self) {
        let Some(node) = self.node() else { return };
        if self.demo {
            self.status = Some("This would show it in Finder, but the demo disk isn't real.".into());
            return;
        }
        let mut path = self.path();
        if node.kind == Kind::Rest {
            path.pop();
        }
        let opened = if cfg!(target_os = "macos") {
            std::process::Command::new("open").arg("-R").arg(&path).output()
        } else {
            let folder = if path.is_dir() { &path } else { path.parent().unwrap_or(&path) };
            std::process::Command::new("xdg-open").arg(folder).output()
        };
        if !opened.is_ok_and(|o| o.status.success()) {
            self.status = Some("Couldn't show it. It may have been moved or deleted since the scan.".into());
        }
    }

    fn why_not_trash(&self) -> Option<String> {
        let Some(node) = self.node() else { return Some("Nothing is selected.".into()) };
        let reason = if node.kind == Kind::Rest {
            "This row is many small files. Press o to see them in Finder."
        } else if self.path().iter().any(|part| part == ".Trash") {
            "This is already in the Trash. Empty the Trash to free the space."
        } else if self.rules.safety(node) == Safety::Keep {
            "This is marked KEEP, so whybig won't delete it. Press o to open it in Finder."
        } else {
            return None;
        };
        Some(reason.into())
    }

    fn trash(&mut self) {
        if !self.demo
            && let Err(e) = remove::to_trash(&self.path())
        {
            self.status = Some(format!("Couldn't move it to the Trash. {e}"));
            return;
        }
        let gone = self.tree.remove(&self.rows[self.picked]);
        // Stay in the same folder, even if it's now smaller than its neighbours.
        self.here = if self.known { Vec::new() } else { self.tree.resort(&self.here) };
        self.count_safe();
        self.fill();
        self.status = Some(format!("Moved to the Trash. Empty the Trash to get {} back.", size(gone.size)));
    }

    fn draw(&mut self, frame: &mut Frame) {
        let [head, _, body, _, about, foot] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(1),
            Constraint::Length(4),
            Constraint::Length(1),
        ])
        .horizontal_margin(1)
        .areas(frame.area());

        let open = self.tree.at(&self.here);
        let title = if self.known {
            "Can be cleaned up".into()
        } else {
            tilde(&self.tree.path(&self.root, &self.here), &self.home)
        };
        let mut left = vec![cut(&title, head.width.saturating_sub(34) as usize).bold()];
        if !self.known {
            left.push(format!("  {}", size(open.size)).into());
        }
        let right = if self.safe_total > 0 {
            Span::from(format!("{} is safe to delete", size(self.safe_total))).fg(shade(Safety::Safe).text)
        } else {
            Span::default()
        };
        split_line(frame, head, left, right);

        // Too narrow for two panes: show the list, and tab still gets the map.
        let view = if self.view == View::Both && body.width < 90 { View::List } else { self.view };
        let (list, map) = match view {
            View::List => (body, Rect::default()),
            View::Map => (Rect::default(), body),
            View::Both => {
                let [list, _, map] =
                    Layout::horizontal([Constraint::Percentage(46), Constraint::Length(2), Constraint::Min(0)])
                        .areas(body);
                (list, map)
            }
        };
        self.list_area = list;
        self.draw_list(frame, list);
        self.draw_map(frame, map);
        self.draw_about(frame, about);

        let foot_line = match &self.status {
            Some(status) => Line::from(status.as_str()).bold(),
            None => keys(&[
                ("enter", "open"),
                ("←", "back"),
                ("d", "move to trash"),
                ("f", if self.known { "all folders" } else { "what can go" }),
                ("tab", "view"),
                ("?", "details"),
                ("q", "quit"),
            ]),
        };
        // Long messages use the empty line above too.
        let mut area = foot;
        if self.status.is_some() && foot_line.width() > foot.width as usize {
            area = Rect { y: foot.y - 1, height: 2, ..foot };
        }
        frame.render_widget(Clear, area);
        frame.render_widget(Paragraph::new(foot_line).wrap(Wrap { trim: true }), area);

        match self.popup {
            Popup::None => {}
            Popup::Details => self.draw_details(frame),
            Popup::Trash => self.draw_confirm(frame),
        }
    }

    fn draw_list(&mut self, frame: &mut Frame, area: Rect) {
        let height = area.height as usize;
        if height == 0 {
            return;
        }
        if self.rows.is_empty() {
            let text = if self.known { "Nothing here that whybig recognizes." } else { "This folder is empty." };
            frame.render_widget(Line::from(text).fg(DIM), area);
            return;
        }
        self.scroll = self.scroll.clamp((self.picked + 1).saturating_sub(height), self.picked);
        let biggest = self.tree.at(&self.rows[0]).size;
        let end = self.rows.len().min(self.scroll + height);
        for (y, i) in (self.scroll..end).enumerate() {
            let node = self.tree.at(&self.rows[i]);
            let safety = self.rules.safety(node);
            let mut line = Line::from(vec![
                (if i == self.picked { "›" } else { " " }).into(),
                format!("{:>7} ", size(node.size)).into(),
                bar(node.size, biggest, 8).fg(shade(safety).text),
                format!(" {:<8}", safety.label()).fg(shade(safety).text),
            ]);
            if self.known {
                let title = self.rules.get(node).map_or("", |r| &r.title);
                line.push_span(title.to_owned());
                let path = self.tree.path(&self.root, &self.rows[i]);
                let place = path.parent().map_or(String::new(), |p| tilde(p, &self.home));
                line.push_span(format!("  {place}").fg(DIM));
            } else {
                line.push_span(name(node));
                match self.rules.get(node) {
                    Some(rule) if !node.inherited && node.name.to_str() != Some(&rule.title) => {
                        line.push_span(format!("  {}", rule.title).fg(DIM));
                    }
                    _ => {}
                }
            }
            if i == self.picked {
                // Everything after the bar, which would look wrong inverted.
                for span in &mut line.spans[3..] {
                    span.style = span.style.add_modifier(Modifier::REVERSED);
                }
            }
            frame.render_widget(line, Rect { y: area.y + y as u16, height: 1, ..area });
        }
    }

    fn draw_map(&mut self, frame: &mut Frame, area: Rect) {
        let sizes: Vec<u64> = self.rows.iter().map(|index| self.tree.at(index).size).collect();
        self.tiles = treemap::layout(area, &sizes);
        for (i, &tile) in self.tiles.iter().enumerate() {
            if tile.is_empty() {
                continue;
            }
            let node = self.tree.at(&self.rows[i]);
            let colors = shade(self.rules.safety(node));
            let (back, front) =
                if i == self.picked { (colors.picked, Color::Indexed(16)) } else { (colors.tile, Color::Indexed(255)) };

            // A one-column gap on the right and half a row at the bottom, which
            // look about the same size.
            let wide = if tile.width > 1 { tile.width - 1 } else { 1 };
            let gap = tile.height > 1;
            let buf = frame.buffer_mut();
            for y in tile.top()..tile.bottom() {
                for x in tile.left()..tile.left() + wide {
                    let cell = &mut buf[(x, y)];
                    if gap && y == tile.bottom() - 1 {
                        cell.set_symbol("▀").set_fg(back);
                    } else {
                        cell.set_bg(back);
                    }
                }
            }
            if wide < 5 {
                continue;
            }
            let room = wide as usize - 2;
            let title = match self.rules.get(node) {
                Some(rule) if !node.inherited => rule.title.clone(),
                _ => name(node),
            };
            let style = Style::new().fg(front).bg(back);
            buf.set_string(tile.x + 1, tile.y, cut(&title, room), style.add_modifier(Modifier::BOLD));
            if tile.height > 2 {
                buf.set_string(tile.x + 1, tile.y + 1, cut(&size(node.size), room), style);
            }
        }
    }

    /// What the selected thing is, and what happens if it's deleted.
    fn explain(&self, node: &Node) -> (String, String) {
        if node.unreadable {
            return ("macOS didn't allow reading this folder, so its real size isn't known.".into(), String::new());
        }
        if let Some(rule) = self.rules.get(node) {
            let what = if node.inherited { format!("Inside {}: {}", rule.title, rule.what) } else { rule.what.clone() };
            return (what, rule.lose.clone());
        }
        let mut what = match node.kind {
            Kind::Dir => "whybig doesn't recognize this folder.",
            Kind::File => "whybig doesn't recognize this file.",
            Kind::Rest => "Files smaller than 1 MB each.",
        }
        .to_string();
        if let Some(most) = node.children.first().filter(|c| c.kind != Kind::Rest && c.size > node.size / 2) {
            what += &format!(" Most of it is {} ({}).", name(most), size(most.size));
        }
        (what, "Check what's in it before you delete anything.".into())
    }

    fn draw_about(&self, frame: &mut Frame, area: Rect) {
        let Some(node) = self.node() else { return };
        let safety = self.rules.safety(node);
        let title = match self.rules.get(node) {
            Some(rule) if !node.inherited => rule.title.clone(),
            _ => name(node),
        };
        let [top, text] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
        split_line(
            frame,
            top,
            vec![cut(&title, area.width.saturating_sub(10) as usize).bold()],
            Span::from(safety.label()).bold().fg(shade(safety).text),
        );
        let (what, lose) = self.explain(node);
        frame.render_widget(Paragraph::new(format!("{what} {lose}")).wrap(Wrap { trim: true }), text);
    }

    fn draw_details(&self, frame: &mut Frame) {
        let Some(node) = self.node() else { return };
        let safety = self.rules.safety(node);
        let (what, lose) = self.explain(node);
        let meaning = match safety {
            Safety::Safe => "gets recreated by the tool that made it",
            Safety::Careful => "can be deleted, but you lose something",
            Safety::Keep => "personal files, or something your computer needs",
            Safety::Unknown => "not recognized, so whybig won't guess",
        };
        let mut lines = vec![
            Line::from(tilde(&self.path(), &self.home)),
            Line::from(amount(node)),
            Line::default(),
            Line::from(vec![safety.label().bold().fg(shade(safety).text), format!(": {meaning}").into()]),
            Line::default(),
            Line::from(what),
        ];
        if !lose.is_empty() {
            lines.extend([Line::default(), Line::from(lose)]);
        }
        if let Some(hint) = self.rules.get(node).and_then(|r| r.hint.as_deref()) {
            lines.extend([Line::default(), Line::from(vec!["Better way: ".bold(), hint.into()])]);
        }
        popup(frame, " Details ", lines, " any key to close ");
    }

    fn draw_confirm(&self, frame: &mut Frame) {
        let Some(node) = self.node() else { return };
        let safety = self.rules.safety(node);
        let mut lines = vec![
            Line::from(tilde(&self.path(), &self.home)).bold(),
            Line::from(amount(node)),
            Line::default(),
            Line::from(self.explain(node).1),
        ];
        if let Some(rule) = self.kept_inside(node) {
            let warning = format!("There is something marked KEEP inside: {}.", rule);
            lines.extend([Line::default(), Line::from(warning).fg(shade(Safety::Careful).text)]);
        }
        if let Some(hint) = self.rules.get(node).and_then(|r| r.hint.as_deref()) {
            lines.extend([Line::default(), Line::from(vec!["Better way: ".bold(), hint.into()])]);
        }
        let title = format!(" Move to Trash? {} ", safety.label());
        popup(frame, &title, lines, " y move it   any other key cancel ");
    }

    fn kept_inside(&self, node: &Node) -> Option<&str> {
        node.children.iter().filter(|c| c.kind == Kind::Dir).find_map(|child| {
            if !child.inherited && self.rules.safety(child) == Safety::Keep {
                self.rules.get(child).map(|r| r.title.as_str())
            } else {
                self.kept_inside(child)
            }
        })
    }
}

fn popup(frame: &mut Frame, title: &str, lines: Vec<Line>, bottom: &str) {
    let screen = frame.area();
    let width = screen.width.saturating_sub(4).min(72);
    let inside = width.saturating_sub(4).max(1) as usize;
    // Wrapping at words can need one more line than the plain division says.
    let rows: usize = lines.iter().map(|l| if l.width() > inside { l.width() / inside + 2 } else { 1 }).sum();
    let height = (rows as u16 + 2).min(screen.height);
    let area = Rect::new((screen.width - width) / 2, (screen.height - height) / 2, width, height);
    let block = Block::bordered()
        .title(title.to_owned().bold())
        .title_bottom(bottom.to_owned())
        .padding(ratatui::widgets::Padding::horizontal(1));
    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }).block(block), area);
}

fn split_line(frame: &mut Frame, area: Rect, left: Vec<Span>, right: Span) {
    let width = right.width() as u16;
    let [a, b] = Layout::horizontal([Constraint::Min(0), Constraint::Length(width)]).areas(area);
    frame.render_widget(Line::from(left), a);
    frame.render_widget(right, b);
}

fn keys(list: &[(&'static str, &'static str)]) -> Line<'static> {
    let mut line = Line::default();
    for (key, does) in list {
        line.push_span(key.bold());
        line.push_span(format!(" {does}   ").fg(DIM));
    }
    line
}

/// A bar `width` cells wide, drawn in eighths of a cell.
fn bar(value: u64, max: u64, width: usize) -> String {
    const PARTS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    let eighths = (value as f64 / max.max(1) as f64 * (width * 8) as f64).round() as usize;
    let text = "█".repeat(eighths / 8) + PARTS[eighths % 8];
    format!("{text:<width$}")
}

fn amount(node: &Node) -> String {
    let s = if node.files == 1 { "" } else { "s" };
    format!("{} in {} file{s}", size(node.size), commas(node.files))
}

pub fn name(node: &Node) -> String {
    match node.kind {
        Kind::Dir => format!("{}/", node.name.to_string_lossy()),
        Kind::File => node.name.to_string_lossy().into_owned(),
        Kind::Rest if node.files == 1 => "1 small file".into(),
        Kind::Rest => format!("{} small files", commas(node.files)),
    }
}

/// Shortens text to fit, keeping the end of paths and the start of names.
fn cut(text: &str, width: usize) -> String {
    if Span::raw(text).width() <= width {
        return text.into();
    }
    let keep = width.saturating_sub(1);
    let mut used = 0;
    let mut fits = |c: &char| {
        used += Span::raw(c.to_string()).width();
        used <= keep
    };
    if text.starts_with(['/', '~']) {
        let end: Vec<char> = text.chars().rev().take_while(&mut fits).collect();
        std::iter::once('…').chain(end.into_iter().rev()).collect()
    } else {
        text.chars().take_while(&mut fits).chain(['…']).collect()
    }
}

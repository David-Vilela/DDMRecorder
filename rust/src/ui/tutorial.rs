//! The Tutorial window: tabs TL;DR / 1 / 2 / 3 / 4 with the content of docs\tutorial.html (English)
//! or docs\tutorial.pt.html (Portuguese), the sections of the open tab on the left.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, RichText, Sense, Stroke, StrokeKind, text::LayoutJob, vec2};

use super::{APP_NAME, APP_VERSION, COPYRIGHT, hex};
use crate::i18n::{Lang, lang, tr};
use crate::paths::base_dir;

const READ_W: f32 = 720.0;
const RAIL_W: f32 = 236.0;
const NAVY: &str = "#2E529E";

// ------------------------------------------------------------------ palette

struct TutPal {
    ink: Color32,
    muted: Color32,
    row: Color32,
    bg: Color32,
    code: Color32,
    kbd_bg: Color32,
    kbd_ink: Color32,
    fig_line: Color32,
    /// per tab: (fill, light tint, text on the fill, text colour on the background)
    colors: [(Color32, Color32, Color32, Color32); 5],
    note: Color32,
    tip: Color32,
    warn: Color32,
}

fn tut_pal(dark: bool) -> TutPal {
    let c = |a, b, c2, d| (hex(a), hex(b), hex(c2), hex(d));
    if dark {
        TutPal {
            ink: hex("#E6EAF1"),
            muted: hex("#A3ACBC"),
            row: hex("#222733"),
            bg: hex("#1B1F27"),
            code: hex("#2A303C"),
            kbd_bg: hex("#2A3346"),
            kbd_ink: hex("#DCE4F5"),
            fig_line: hex("#333A48"),
            colors: [
                c("#ffc93c", "#3A3220", "#13233f", "#FFC93C"),
                c("#0f766e", "#173430", "#ffffff", "#5FC9B8"),
                c("#b45309", "#3A2A1C", "#ffffff", "#F0A35E"),
                c("#6d28d9", "#2B2340", "#ffffff", "#B9A2F7"),
                c("#be185d", "#3A1E2C", "#ffffff", "#F28CB5"),
            ],
            note: hex("#1E2A40"),
            tip: hex("#1B2E24"),
            warn: hex("#33291A"),
        }
    } else {
        TutPal {
            ink: hex("#1c2433"),
            muted: hex("#4f5868"),
            row: hex("#f4f6f9"),
            bg: hex("#ffffff"),
            code: hex("#eef0f4"),
            kbd_bg: hex("#e4e8ef"),
            kbd_ink: hex("#2E529E"),
            fig_line: hex("#d3d8e0"),
            colors: [
                c("#ffc93c", "#fff4d6", "#13233f", "#13233f"),
                c("#0f766e", "#e2f1ee", "#ffffff", "#0f766e"),
                c("#b45309", "#fbede0", "#ffffff", "#b45309"),
                c("#6d28d9", "#eee7fb", "#ffffff", "#6d28d9"),
                c("#be185d", "#fbe6ee", "#ffffff", "#be185d"),
            ],
            note: hex("#e8eef8"),
            tip: hex("#e5f3ea"),
            warn: hex("#fcefd9"),
        }
    }
}

// ------------------------------------------------------------------ HTML

#[derive(Debug, Clone)]
pub enum Item {
    Text(String),
    El(Node),
}

#[derive(Debug, Clone, Default)]
pub struct Node {
    pub tag: String,
    pub attrs: HashMap<String, String>,
    pub kids: Vec<Item>,
}

const VOID: [&str; 7] = ["img", "br", "meta", "link", "hr", "input", "source"];

impl Node {
    fn new(tag: &str) -> Node {
        Node { tag: tag.into(), ..Node::default() }
    }

    fn has_class(&self, c: &str) -> bool {
        self.attrs.get("class").is_some_and(|v| v.split_whitespace().any(|x| x == c))
    }

    fn attr(&self, k: &str) -> Option<&str> {
        self.attrs.get(k).map(String::as_str)
    }

    pub fn text(&self) -> String {
        self.kids.iter().map(|k| match k {
            Item::Text(t) => t.clone(),
            Item::El(n) => n.text(),
        }).collect()
    }

    fn elements(&self) -> impl Iterator<Item = &Node> {
        self.kids.iter().filter_map(|k| if let Item::El(n) = k { Some(n) } else { None })
    }

    /// This node and every node inside it, in document order.
    fn walk<'a>(&'a self, out: &mut Vec<&'a Node>) {
        for n in self.elements() {
            out.push(n);
            n.walk(out);
        }
    }

    fn all(&self) -> Vec<&Node> {
        let mut v = vec![self];
        self.walk(&mut v);
        v
    }
}

fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|&e| e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..end];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            "mdash" => Some('—'),
            "ndash" => Some('–'),
            _ if ent.starts_with("#x") => u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32),
            _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn parse_attrs(s: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < c.len() {
        while i < c.len() && (c[i].is_whitespace() || c[i] == '/') {
            i += 1;
        }
        let st = i;
        while i < c.len() && !c[i].is_whitespace() && c[i] != '=' && c[i] != '/' {
            i += 1;
        }
        if st == i {
            i += 1;
            continue;
        }
        let name: String = c[st..i].iter().collect::<String>().to_lowercase();
        while i < c.len() && c[i].is_whitespace() {
            i += 1;
        }
        let mut val = String::new();
        if i < c.len() && c[i] == '=' {
            i += 1;
            while i < c.len() && c[i].is_whitespace() {
                i += 1;
            }
            if i < c.len() && (c[i] == '"' || c[i] == '\'') {
                let q = c[i];
                i += 1;
                let vs = i;
                while i < c.len() && c[i] != q {
                    i += 1;
                }
                val = c[vs..i.min(c.len())].iter().collect();
                i += 1;
            } else {
                let vs = i;
                while i < c.len() && !c[i].is_whitespace() {
                    i += 1;
                }
                val = c[vs..i].iter().collect();
            }
        }
        m.insert(name, decode(&val));
    }
    m
}

/// A forgiving HTML reader (like Python's html.parser with the tree the old window built).
pub fn parse_html(src: &str) -> Node {
    let mut stack: Vec<Node> = vec![Node::new("root")];
    let mut rest = src;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            push_text(&mut stack, rest);
            break;
        };
        push_text(&mut stack, &rest[..lt]);
        rest = &rest[lt..];
        if rest.starts_with("<!--") {
            rest = rest.find("-->").map_or("", |e| &rest[e + 3..]);
            continue;
        }
        let Some(gt) = rest.find('>') else { break };
        let inner = &rest[1..gt];
        rest = &rest[gt + 1..];
        if inner.starts_with('!') || inner.starts_with('?') {
            continue;
        }
        if let Some(name) = inner.strip_prefix('/') {
            let name = name.trim().to_lowercase();
            if let Some(pos) = stack.iter().rposition(|n| n.tag == name)
                && pos > 0 {
                    while stack.len() > pos {
                        let n = stack.pop().expect("stack");
                        stack.last_mut().expect("parent").kids.push(Item::El(n));
                    }
                }
            continue;
        }
        let (name, attrs) = inner.split_once(|c: char| c.is_whitespace()).unwrap_or((inner, ""));
        let name = name.trim_end_matches('/').to_lowercase();
        let mut n = Node::new(&name);
        n.attrs = parse_attrs(attrs);
        if VOID.contains(&name.as_str()) || inner.ends_with('/') {
            stack.last_mut().expect("parent").kids.push(Item::El(n));
        } else if name == "style" || name == "script" {
            let close = format!("</{name}");
            rest = rest.find(&close).map_or("", |e| &rest[e..]);
            stack.push(n);
        } else {
            stack.push(n);
        }
    }
    while stack.len() > 1 {
        let n = stack.pop().expect("stack");
        stack.last_mut().expect("parent").kids.push(Item::El(n));
    }
    stack.pop().expect("root")
}

fn push_text(stack: &mut [Node], s: &str) {
    if s.is_empty() {
        return;
    }
    let cur = stack.last_mut().expect("parent");
    if !matches!(cur.tag.as_str(), "style" | "script" | "title") {
        cur.kids.push(Item::Text(decode(s)));
    }
}

fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub struct Tab {
    pub id: String,
    pub tab: String,
    pub title: String,
    pub sub: Option<Node>,
    pub nodes: Vec<Node>,
}

pub struct Tutorial {
    pub tabs: Vec<Tab>,
    pub anchors: HashMap<String, usize>,
    pub base: PathBuf,
}

/// The tutorial file in the app's language (without the translation, the English one).
pub fn tutorial_path() -> PathBuf {
    let d = base_dir().join("docs");
    let p = d.join(if lang() == Lang::Pt { "tutorial.pt.html" } else { "tutorial.html" });
    if p.exists() { p } else { d.join("tutorial.html") }
}

/// Reads the tutorial and returns the tabs, with the TL;DR first.
pub fn parse_tutorial(path: &Path) -> Result<Tutorial, String> {
    let src = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let root = parse_html(&src);
    let main = root.all().into_iter().find(|n| n.tag == "main").cloned().ok_or("tutorial.html: <main> not found")?;
    let (mut intro, mut parts): (Option<Node>, Vec<Tab>) = (None, Vec::new());
    let re = regex::Regex::new(r"^(?:Part|Parte)\s+\d+\s*[—–-]\s*").expect("regex");
    for k in main.elements() {
        if k.tag == "header" {
            intro = k.all().into_iter().find(|p| p.tag == "p").cloned();
        } else if k.tag == "h2" && k.has_class("part") {
            let title = re.replace(&clean(&k.text()), "").to_string();
            parts.push(Tab {
                id: k.attr("id").unwrap_or("").into(),
                tab: k.attr("data-tab").map_or_else(|| title.clone(), String::from),
                title: k.attr("data-heading").map_or_else(|| title.clone(), String::from),
                sub: None,
                nodes: Vec::new(),
            });
        } else if let Some(cur) = parts.last_mut() {
            if (k.tag == "p" && k.has_class("back")) || k.tag == "footer" {
                continue;
            }
            if k.tag == "p" && k.has_class("part-sub") && cur.nodes.is_empty() {
                cur.sub = Some(k.clone());
            } else {
                cur.nodes.push(k.clone());
            }
        }
    }
    if parts.len() < 2 {
        return Err("tutorial.html: parts not found".into());
    }
    let tl = parts.iter().position(|p| p.tab.contains("TL;DR")).unwrap_or(parts.len() - 1);
    let mut tl = parts.remove(tl);
    if tl.sub.is_none() {
        tl.sub = intro;
    }
    parts.insert(0, tl);
    let mut anchors = HashMap::new();
    for (i, p) in parts.iter().enumerate() {
        if !p.id.is_empty() {
            anchors.insert(p.id.clone(), i);
        }
        for n in &p.nodes {
            for m in n.all() {
                if let Some(id) = m.attr("id") {
                    anchors.insert(id.to_string(), i);
                }
            }
        }
    }
    let base = path.parent().map(Path::to_path_buf).unwrap_or_default();
    Ok(Tutorial { tabs: parts, anchors, base })
}

// ------------------------------------------------------------------ window

#[derive(Clone, Copy, Default)]
struct Fmt {
    b: bool,
    i: bool,
    code: bool,
    ui: bool,
}

enum Click {
    Go(String),
    Tab(usize),
    Zoom(PathBuf, String),
}

pub struct TutorialWindow {
    data: Tutorial,
    cur: usize,
    dark: bool,
    pending: Option<String>,
    scroll_top: bool,
    active: Option<String>,
    zoom: Option<(PathBuf, String)>,
    pub open: bool,
    placed: bool,
}

impl TutorialWindow {
    pub fn new(dark: bool) -> Result<TutorialWindow, String> {
        let data = parse_tutorial(&tutorial_path())?;
        Ok(TutorialWindow { data, cur: 0, dark, pending: None, scroll_top: true, active: None, zoom: None, open: true, placed: false })
    }

    pub fn show(&mut self, ctx: &egui::Context, main_rect: Option<egui::Rect>) {
        let tp = tut_pal(self.dark);
        let (sw, sh) = super::viewer::screen_size();
        let ppp = ctx.pixels_per_point();
        let w = (900.0 + RAIL_W).min(sw / ppp - 40.0);
        let mut b = egui::ViewportBuilder::default()
            .with_icon(super::window_icon())
            .with_title(format!("Tutorial — {APP_NAME} {APP_VERSION}"))
            .with_min_inner_size(vec2(860.0, 420.0));
        if !self.placed {
            // same top and height as the app; beside it if it fits, else centred over it
            let r = main_rect.unwrap_or(egui::Rect::from_min_size(egui::pos2(40.0, 40.0), vec2(1240.0, 780.0)));
            let h = (r.height()).clamp(420.0, sh / ppp - 80.0);
            let x = if r.max.x + 24.0 + w <= sw / ppp { r.max.x + 24.0 } else { (r.min.x + (r.width() - w) / 2.0).clamp(0.0, (sw / ppp - w).max(0.0)) };
            b = b.with_inner_size(vec2(w, h)).with_position(egui::pos2(x, r.min.y.clamp(0.0, (sh / ppp - h - 70.0).max(0.0))));
        }
        let mut clicks: Vec<Click> = Vec::new();
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("tutorial"), b, |ui, _| {
            ui.style_mut().interaction.selectable_labels = true; // here the text can be copied
            self.placed = true;
            let n = self.data.tabs.len();
            ui.ctx().input_mut(|i| {
                if i.viewport().close_requested() || i.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                    if self.zoom.is_some() {
                        self.zoom = None;
                    } else {
                        self.open = false;
                    }
                }
                let fwd = i.consume_key(egui::Modifiers::CTRL, egui::Key::Tab) || i.consume_key(egui::Modifiers::CTRL, egui::Key::PageDown);
                let back = i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::Tab) || i.consume_key(egui::Modifiers::CTRL, egui::Key::PageUp);
                if fwd {
                    clicks.push(Click::Tab((self.cur + 1) % n));
                } else if back {
                    clicks.push(Click::Tab((self.cur + n - 1) % n));
                }
            });
            self.masthead(ui, &tp, &mut clicks);
            self.rail(ui, &tp, &mut clicks);
            egui::CentralPanel::default().frame(egui::Frame::new().fill(tp.bg)).show(ui, |ui| self.page(ui, &tp, &mut clicks));
        });
        if let Some((path, alt)) = self.zoom.clone() {
            self.zoom_window(ctx, &path, &alt, &tp);
        }
        for c in clicks {
            match c {
                Click::Tab(i) => self.show_tab(i),
                Click::Go(a) => {
                    if let Some(&i) = self.data.anchors.get(&a) {
                        self.show_tab(i);
                        self.scroll_top = false;
                        self.pending = Some(a);
                    }
                }
                Click::Zoom(p, a) => self.zoom = Some((p, a)),
            }
        }
    }

    fn show_tab(&mut self, i: usize) {
        if i != self.cur {
            self.cur = i;
            self.scroll_top = true;
            self.active = None;
        }
    }

    fn masthead(&self, root: &mut egui::Ui, tp: &TutPal, clicks: &mut Vec<Click>) {
        let navy = hex(NAVY);
        egui::Panel::top("tut_mast").frame(egui::Frame::new().fill(navy).inner_margin(egui::Margin { left: 24, right: 24, top: 12, bottom: 0 })).show(root, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(APP_NAME).color(Color32::WHITE).size(22.0).family(egui::FontFamily::Name("bahn".into())));
                ui.label(RichText::new("Tutorial").color(hex("#DCE4F5")).size(13.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(tr("Ctrl+Tab próxima aba  ·  Esc fecha")).color(hex("#DCE4F5")).size(13.0));
                });
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (i, t) in self.data.tabs.iter().enumerate() {
                    let (fill, tint, on_fill, _) = tp.colors[i % 5];
                    let on = i == self.cur;
                    let galley = ui.painter().layout_no_wrap(t.tab.clone(), egui::FontId::new(14.5, egui::FontFamily::Name("bahn".into())), if on { on_fill } else { tp.ink });
                    let size = galley.size() + vec2(28.0, 18.0);
                    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
                    ui.painter().rect_filled(rect, 0.0, if on { fill } else { tint });
                    ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(rect.min.x, rect.max.y - 4.0), rect.max), 0.0, fill);
                    ui.painter().galley(rect.min + vec2(14.0, 7.0), galley, Color32::WHITE);
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        clicks.push(Click::Tab(i));
                    }
                }
            });
        });
    }

    fn sections(&self, i: usize) -> Vec<(String, String)> {
        let mut v = Vec::new();
        for n in &self.data.tabs[i].nodes {
            for m in n.all() {
                if m.tag == "h3"
                    && let Some(id) = m.attr("id") {
                        v.push((id.to_string(), clean(&m.text())));
                    }
            }
        }
        v
    }

    /// On the left, only the sections of the open tab (the tab's name on top). Tab without sections: no column.
    fn rail(&self, root: &mut egui::Ui, tp: &TutPal, clicks: &mut Vec<Click>) {
        let secs = self.sections(self.cur);
        if secs.is_empty() {
            return;
        }
        let t = &self.data.tabs[self.cur];
        let (fill, tint, on_fill, _) = tp.colors[self.cur % 5];
        egui::Panel::left("tut_rail").exact_size(RAIL_W).resizable(false).frame(egui::Frame::new().fill(tp.row).stroke(Stroke::new(1.0, tp.fig_line))).show(root, |ui| {
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.add_space(14.0);
                let chip = if t.tab.contains("TL;DR") { "TL;DR".to_string() } else { t.tab.split('·').next().unwrap_or("").trim().to_string() };
                egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(7, 2)).show(ui, |ui| {
                    ui.label(RichText::new(chip).color(on_fill).family(egui::FontFamily::Name("bahn".into())).size(14.5));
                });
                let name = t.tab.split_once('·').map_or(t.title.clone(), |(_, n)| n.trim().to_string());
                ui.add(egui::Label::new(RichText::new(name).color(tp.ink).family(egui::FontFamily::Name("bahn".into())).size(14.5)).wrap());
            });
            ui.add_space(4.0);
            egui::ScrollArea::vertical().id_salt(("rail", self.cur)).show(ui, |ui| {
                for (id, name) in &secs {
                    let on = self.active.as_deref() == Some(id.as_str());
                    ui.horizontal(|ui| {
                        ui.add_space(14.0);
                        let galley_w = RAIL_W - 44.0;
                        let job = {
                            let mut j = LayoutJob::simple(name.clone(), egui::FontId::proportional(13.0), if on { tp.ink } else { tp.muted }, galley_w - 20.0);
                            j.wrap.max_width = galley_w - 20.0;
                            j
                        };
                        let galley = ui.painter().layout_job(job);
                        let (rect, r) = ui.allocate_exact_size(vec2(galley_w, galley.size().y + 8.0), Sense::click());
                        if on {
                            ui.painter().rect_filled(rect, 0.0, tint);
                        }
                        let col = if r.hovered() || on { tp.ink } else { tp.muted };
                        ui.painter().galley(rect.min + vec2(10.0, 4.0), galley, col);
                        if on {
                            r.scroll_to_me(None);
                        }
                        if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            clicks.push(Click::Go(id.clone()));
                        }
                    });
                }
                ui.add_space(12.0);
            });
        });
    }

    fn page(&mut self, ui: &mut egui::Ui, tp: &TutPal, clicks: &mut Vec<Click>) {
        let i = self.cur;
        let mut sa = egui::ScrollArea::vertical().id_salt(("page", i)).auto_shrink([false, false]);
        if self.scroll_top {
            sa = sa.vertical_scroll_offset(0.0);
            self.scroll_top = false;
        }
        let top = ui.max_rect().top();
        let view_h = ui.max_rect().height();
        let mut heads: Vec<(String, f32)> = Vec::new();
        let out = sa.show(ui, |ui| {
            let avail = ui.available_width();
            let pad = ((avail - READ_W) / 2.0).max(24.0);
            ui.horizontal(|ui| {
                ui.add_space(pad);
                ui.vertical(|ui| {
                    ui.set_width(READ_W.min(avail - 2.0 * pad));
                    ui.add_space(22.0);
                    let mut r = Renderer { tp, idx: i, clicks: &mut *clicks, heads: &mut heads, pending: &mut self.pending, base: self.data.base.clone(), dark: self.dark };
                    let tab = &self.data.tabs[i];
                    r.heading(ui, &tab.title, tab.sub.as_ref());
                    for n in &tab.nodes {
                        r.block(ui, n, None);
                    }
                    drop(r);
                    if i == 0 {
                        go_further(ui, tp, &self.data.tabs, clicks);
                        ui.add_space(28.0);
                        ui.label(RichText::new(tr(COPYRIGHT)).color(tp.muted).size(13.0));
                    }
                    ui.add_space(30.0);
                });
            });
        });
        // scroll spy: the section at the top of the page
        let at_end = out.state.clamped_offset().y + out.inner_rect.height() >= out.content_size.y - 2.0;
        let line = top + (view_h / 5.0).max(30.0);
        let mut cur = heads.iter().filter(|(_, y)| *y <= line).map(|(id, _)| id.clone()).next_back();
        if at_end
            && let Some((id, _)) = heads.iter().rfind(|(_, y)| *y <= top + view_h) {
                cur = Some(id.clone());
            }
        if cur.is_none() && out.state.clamped_offset().y > 20.0 {
            cur = heads.first().map(|(id, _)| id.clone());
        }
        self.active = cur;
    }

    fn zoom_window(&mut self, ctx: &egui::Context, path: &Path, alt: &str, tp: &TutPal) {
        let Some((tex, [w, h])) = load_cached(ctx, path) else {
            self.zoom = None;
            return;
        };
        let (sw, sh) = super::viewer::screen_size();
        let ppp = ctx.pixels_per_point();
        let size = vec2((w as f32 / ppp).min(sw / ppp - 60.0), (h as f32 / ppp).min(sh / ppp - 120.0));
        let b = egui::ViewportBuilder::default().with_title(if alt.is_empty() { "Tutorial" } else { alt }).with_inner_size(size).with_icon(super::window_icon());
        let mut close = false;
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("tut_zoom"), b, |ui, _| {
            if ui.ctx().input(|i| i.viewport().close_requested() || i.key_pressed(egui::Key::Escape)) {
                close = true;
            }
            egui::CentralPanel::default().frame(egui::Frame::new().fill(tp.bg)).show(ui, |ui| {
                egui::ScrollArea::both().show(ui, |ui| {
                    let r = ui.add(egui::Image::new((tex.id(), vec2(w as f32 / ppp, h as f32 / ppp))).sense(Sense::click()));
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        close = true;
                    }
                });
            });
        });
        if close {
            self.zoom = None;
        }
    }
}

fn go_further(ui: &mut egui::Ui, tp: &TutPal, tabs: &[Tab], clicks: &mut Vec<Click>) {
    ui.add_space(26.0);
    ui.label(RichText::new(tr("Continue lendo")).color(tp.ink).size(21.0).family(egui::FontFamily::Name("bahn".into())));
    ui.add_space(8.0);
    for (i, p) in tabs.iter().enumerate().skip(1) {
        let (fill, _, on_fill, color) = tp.colors[i % 5];
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(8, 1)).show(ui, |ui| {
                ui.label(RichText::new(i.to_string()).color(on_fill).family(egui::FontFamily::Name("bahn".into())));
            });
            let label = p.tab.split_once('·').map_or(p.tab.clone(), |(_, n)| n.trim().to_string());
            let r = ui.add(egui::Label::new(RichText::new(label).color(color).strong().underline()).sense(Sense::click()));
            if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                clicks.push(Click::Tab(i));
            }
        });
        if let Some(sub) = &p.sub {
            ui.horizontal(|ui| {
                ui.add_space(44.0);
                ui.add(egui::Label::new(RichText::new(clean(&sub.text())).color(tp.muted)).wrap());
            });
        }
    }
}

struct Renderer<'a> {
    tp: &'a TutPal,
    idx: usize,
    clicks: &'a mut Vec<Click>,
    heads: &'a mut Vec<(String, f32)>,
    pending: &'a mut Option<String>,
    base: PathBuf,
    dark: bool,
}

impl Renderer<'_> {
    fn color(&self) -> Color32 {
        self.tp.colors[self.idx % 5].3
    }

    fn mark(&mut self, ui: &mut egui::Ui, n: &Node, rect: egui::Rect) {
        if let Some(id) = n.attr("id") {
            if n.tag == "h3" {
                self.heads.push((id.to_string(), rect.top()));
            }
            if self.pending.as_deref() == Some(id) {
                ui.scroll_to_rect(rect, Some(egui::Align::TOP));
                *self.pending = None;
            }
        }
    }

    /// Inline content (bold, italic, code, keys, UI names, links) as one wrapping paragraph.
    fn inline(&mut self, ui: &mut egui::Ui, n: &Node, size: f32, color: Color32, base: Fmt) -> egui::Response {
        let mut runs: Vec<(String, Fmt, Option<&'static str>, Option<String>)> = Vec::new();
        fn collect(n: &Node, f: Fmt, link: Option<String>, out: &mut Vec<(String, Fmt, Option<&'static str>, Option<String>)>) {
            for k in &n.kids {
                match k {
                    Item::Text(t) => out.push((t.clone(), f, None, link.clone())),
                    Item::El(e) => match e.tag.as_str() {
                        "strong" | "b" => collect(e, Fmt { b: true, ..f }, link.clone(), out),
                        "em" | "i" => collect(e, Fmt { i: true, ..f }, link.clone(), out),
                        "code" => collect(e, Fmt { code: true, ..f }, link.clone(), out),
                        "kbd" => out.push((format!("\u{2002}{}\u{2002}", clean(&e.text())), f, Some("kbd"), link.clone())),
                        "span" if e.has_class("ui") => collect(e, Fmt { ui: true, ..f }, link.clone(), out),
                        "a" => {
                            let href = e.attr("href").unwrap_or("");
                            collect(e, f, Some(href.strip_prefix('#').unwrap_or("").to_string()), out);
                        }
                        "br" => out.push(("\n".into(), f, Some("br"), None)),
                        _ => collect(e, f, link.clone(), out),
                    },
                }
            }
        }
        collect(n, base, None, &mut runs);
        let mut job = LayoutJob::default();
        job.wrap.max_width = ui.available_width();
        let mut last_space = true;
        let mut link_ranges: Vec<(std::ops::Range<usize>, String)> = Vec::new();
        for (t, f, special, link) in runs {
            let mut s = match special {
                Some(_) => t,
                None => {
                    let mut s: String = String::new();
                    let mut sp = false;
                    for c in t.chars() {
                        if c.is_whitespace() {
                            sp = true;
                        } else {
                            if sp && (!s.is_empty() || !last_space) {
                                s.push(' ');
                            }
                            sp = false;
                            s.push(c);
                        }
                    }
                    if sp && !(s.is_empty() && last_space) {
                        s.push(' ');
                    }
                    s
                }
            };
            if special == Some("br") {
                s = "\n".into();
            }
            if s.is_empty() {
                continue;
            }
            last_space = s.ends_with(' ') || s.ends_with('\n');
            let family = if f.code || special == Some("kbd") {
                egui::FontFamily::Monospace
            } else if f.b || f.ui {
                egui::FontFamily::Name("segoe_bold".into())
            } else {
                egui::FontFamily::Proportional
            };
            let mut tf = egui::TextFormat {
                font_id: egui::FontId::new(if f.code || special == Some("kbd") { size - 1.0 } else { size }, family),
                color,
                italics: f.i,
                ..Default::default()
            };
            if f.code {
                tf.background = self.tp.code;
            }
            if special == Some("kbd") {
                tf.background = self.tp.kbd_bg;
                tf.color = self.tp.kbd_ink;
            }
            if link.is_some() {
                tf.color = self.color();
                tf.underline = Stroke::new(1.0, self.color());
            }
            let start = job.text.len();
            job.append(&s, 0.0, tf);
            if let Some(l) = link {
                link_ranges.push((start..job.text.len(), l));
            }
        }
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        let (rect, resp) = ui.allocate_exact_size(galley.size(), Sense::click());
        if !link_ranges.is_empty()
            && let Some(pos) = resp.hover_pos() {
                let cc = galley.cursor_from_pos(pos - rect.min);
                let byte = galley.text().char_indices().nth(cc.index.into()).map_or(galley.text().len(), |(b, _)| b);
                if let Some((_, l)) = link_ranges.iter().find(|(r, _)| r.contains(&byte)) {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    if resp.clicked() && !l.is_empty() {
                        self.clicks.push(Click::Go(l.clone()));
                    }
                }
            }
        ui.painter().galley(rect.min, galley, color);
        resp
    }

    fn heading(&mut self, ui: &mut egui::Ui, title: &str, sub: Option<&Node>) {
        ui.label(RichText::new(title).color(self.color()).size(32.0).family(egui::FontFamily::Name("bahn".into())));
        if let Some(s) = sub {
            ui.add_space(2.0);
            self.inline(ui, s, 16.0, self.tp.muted, Fmt::default());
        }
        ui.add_space(8.0);
    }

    fn block(&mut self, ui: &mut egui::Ui, n: &Node, boxed: Option<Color32>) {
        let ink = self.tp.ink;
        match n.tag.as_str() {
            "p" => {
                let r = self.inline(ui, n, 14.5, ink, Fmt::default());
                self.mark(ui, n, r.rect);
                ui.add_space(10.0);
            }
            "h3" | "h4" => {
                ui.add_space(if n.tag == "h3" { 26.0 } else { 14.0 });
                let size = if n.tag == "h3" { 21.0 } else { 16.0 };
                let mut job = LayoutJob::simple(clean(&n.text()), egui::FontId::new(size, egui::FontFamily::Name("bahn".into())), ink, ui.available_width());
                job.wrap.max_width = ui.available_width();
                let r = ui.label(job);
                self.mark(ui, n, r.rect);
                ui.add_space(if n.tag == "h3" { 8.0 } else { 4.0 });
            }
            "ol" | "ul" => self.list(ui, n, boxed.is_some()),
            "div" if n.has_class("note") || n.has_class("tip") || n.has_class("warn") => {
                let bg = if n.has_class("note") { self.tp.note } else if n.has_class("tip") { self.tp.tip } else { self.tp.warn };
                egui::Frame::new().fill(bg).inner_margin(16).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    self.inline(ui, n, 14.5, ink, Fmt::default());
                });
                ui.add_space(10.0);
            }
            "div" if n.has_class("tldr") => {
                let tint = self.tp.colors[self.idx % 5].1;
                egui::Frame::new().fill(tint).inner_margin(16).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for k in n.elements() {
                        self.block(ui, k, Some(tint));
                    }
                });
                ui.add_space(10.0);
            }
            "figure" => self.figure(ui, n),
            "table" => self.table(ui, n),
            "header" | "nav" | "style" | "script" => {}
            _ => {
                let before = ui.cursor().top();
                for k in n.elements() {
                    self.block(ui, k, boxed);
                }
                let r = egui::Rect::from_min_size(egui::pos2(ui.max_rect().left(), before), vec2(10.0, 10.0));
                self.mark(ui, n, r);
            }
        }
    }

    fn list(&mut self, ui: &mut egui::Ui, n: &Node, boxed: bool) {
        let ordered = n.tag == "ol";
        let items: Vec<&Node> = n.elements().filter(|e| e.tag == "li").collect();
        let lm = if boxed { 30.0 } else { 18.0 };
        for (k, li) in items.iter().enumerate() {
            ui.horizontal_top(|ui| {
                ui.add_space(lm - 6.0);
                let mark = if ordered { format!("{}.", k + 1) } else { "•".into() };
                ui.add_sized(vec2(22.0, 18.0), egui::Label::new(RichText::new(mark).color(self.color()).family(egui::FontFamily::Name("bahn".into())).size(14.5)));
                ui.vertical(|ui| {
                    self.inline(ui, li, 14.5, self.tp.ink, Fmt::default());
                });
            });
            ui.add_space(6.0);
        }
        if !boxed {
            ui.add_space(8.0);
        }
    }

    fn table(&mut self, ui: &mut egui::Ui, n: &Node) {
        let rows: Vec<&Node> = n.all().into_iter().filter(|e| e.tag == "tr").collect();
        let head_rows: Vec<&Node> = n.all().into_iter().filter(|e| e.tag == "thead").flat_map(|t| t.all()).filter(|e| e.tag == "tr").collect();
        let cells: Vec<Vec<&Node>> = rows.iter().map(|r| r.elements().filter(|c| c.tag == "td" || c.tag == "th").collect::<Vec<_>>()).filter(|r| !r.is_empty()).collect();
        if cells.is_empty() {
            return;
        }
        let has_head = !head_rows.is_empty();
        let ncol = cells.iter().map(Vec::len).max().unwrap_or(0);
        let tint = self.tp.colors[self.idx % 5].1;
        let (head, body) = if has_head { (Some(&cells[0]), &cells[1..]) } else { (None, &cells[..]) };
        let width = ui.available_width();
        if ncol <= 3 {
            // a grid: the first column fits its widest cell (max 320 px with 2 columns, 250 with 3)
            let c1: f32 = if ncol <= 2 { 320.0 } else { 250.0 };
            egui::Grid::new(("tbl", n.text().len(), self.idx)).num_columns(ncol).spacing([12.0, 0.0]).min_col_width(60.0).show(ui, |ui| {
                let draw_row = |ui: &mut egui::Ui, me: &mut Self, r: &[&Node], bg: Color32, th: bool| {
                    for (j, c) in r.iter().enumerate() {
                        let w = if j == 0 { c1.min(width * 0.45) } else { (width - c1.min(width * 0.45)) / (ncol - 1).max(1) as f32 - 12.0 };
                        egui::Frame::new().fill(bg).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
                            ui.set_width(w);
                            ui.set_max_width(w);
                            if th {
                                ui.label(RichText::new(clean(&c.text())).color(me.tp.ink).family(egui::FontFamily::Name("bahn".into())).size(13.5));
                            } else {
                                me.inline(ui, c, 14.0, me.tp.ink, Fmt::default());
                            }
                        });
                    }
                    ui.end_row();
                };
                if let Some(h) = head {
                    draw_row(ui, self, h, tint, true);
                }
                for (k, r) in body.iter().enumerate() {
                    draw_row(ui, self, r, if k % 2 == 1 { self.tp.row } else { self.tp.bg }, false);
                }
            });
        } else {
            // wide table: one block per row, "column: value" lines
            let names: Vec<String> = head.map_or_else(|| vec![String::new(); ncol], |h| h.iter().map(|c| clean(&c.text())).collect());
            for (k, r) in body.iter().enumerate() {
                egui::Frame::new().fill(if k % 2 == 1 { self.tp.row } else { self.tp.bg }).inner_margin(egui::Margin::symmetric(12, 5)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    self.inline(ui, r[0], 14.0, self.tp.ink, Fmt { b: true, ..Fmt::default() });
                    for j in 1..r.len() {
                        ui.horizontal_top(|ui| {
                            ui.add_space(18.0);
                            if !names.get(j).is_none_or(String::is_empty) {
                                ui.label(RichText::new(format!("{}:", names[j])).color(self.tp.muted).family(egui::FontFamily::Name("bahn".into())));
                            }
                            ui.vertical(|ui| {
                                self.inline(ui, r[j], 14.0, self.tp.ink, Fmt::default());
                            });
                        });
                    }
                });
            }
        }
        ui.add_space(12.0);
    }

    fn figure(&mut self, ui: &mut egui::Ui, n: &Node) {
        let all = n.all();
        let badges: Vec<(f32, f32, String)> = all
            .iter()
            .filter(|m| m.tag == "span" && m.has_class("badge"))
            .filter_map(|b| {
                let st = b.attr("style").unwrap_or("");
                let get = |k: &str| {
                    let re = regex::Regex::new(&format!(r"--{k}:\s*([\d.]+)%")).ok()?;
                    re.captures(st)?.get(1)?.as_str().parse::<f32>().ok()
                };
                Some((get("x")? / 100.0, get("y")? / 100.0, clean(&b.text())))
            })
            .collect();
        let pictures: Vec<&Node> = all.iter().filter(|m| m.tag == "picture").copied().collect();
        for img in all.iter().filter(|m| m.tag == "img") {
            let mut src = img.attr("src").unwrap_or("").to_string();
            if self.dark {
                // <picture><source media="(prefers-color-scheme: dark)" srcset="dark"><img src="light">
                if let Some(pic) = pictures.iter().find(|p| p.elements().any(|e| std::ptr::eq(e, *img)))
                    && let Some(s) = pic.elements().find(|e| e.tag == "source" && e.attr("media").is_some_and(|m| m.contains("dark")))
                        && let Some(ss) = s.attr("srcset").and_then(|v| v.split_whitespace().next()) {
                            src = ss.to_string();
                        }
            }
            let path = src.split('/').fold(self.base.clone(), |p, s| p.join(s));
            let loaded = load_cached(ui.ctx(), &path);
            let Some((tex, [w, h])) = loaded else {
                ui.label(RichText::new(crate::i18n::trf("[imagem não encontrada: {src}]", &[("src", &src)])).color(self.tp.muted).size(13.0));
                continue;
            };
            let ppp = ui.ctx().pixels_per_point();
            let avail = ui.available_width() * ppp - 8.0;
            let k = (w as f32 / avail.max(120.0)).ceil().max(1.0); // 1/1, 1/2, 1/3...
            let size = vec2(w as f32 / k / ppp, h as f32 / k / ppp);
            let (rect, resp) = ui.allocate_exact_size(size + vec2(2.0, 2.0), Sense::click());
            let inner = rect.shrink(1.0);
            ui.painter().image(tex.id(), inner, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            ui.painter().rect_stroke(rect, 0.0, Stroke::new(1.0, self.tp.fig_line), StrokeKind::Inside);
            let (fill, _, on_fill, _) = self.tp.colors[self.idx % 5];
            let rad = if k <= 2.0 { 12.0 } else { 10.0 };
            for (fx, fy, label) in &badges {
                let c = egui::pos2(inner.min.x + fx * inner.width(), inner.min.y + fy * inner.height());
                ui.painter().circle(c, rad, fill, Stroke::new(2.0, Color32::WHITE));
                ui.painter().text(c, egui::Align2::CENTER_CENTER, label, egui::FontId::new(13.0, egui::FontFamily::Name("bahn".into())), on_fill);
            }
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.clicks.push(Click::Zoom(path.clone(), img.attr("alt").unwrap_or("").to_string()));
            }
            ui.add_space(6.0);
        }
        if let Some(cap) = all.iter().find(|m| m.tag == "figcaption") {
            self.inline(ui, cap, 13.0, self.tp.muted, Fmt::default());
            ui.add_space(18.0);
        }
    }
}

/// Images of the tutorial, loaded once per window (kept in egui's memory).
fn load_cached(ctx: &egui::Context, path: &Path) -> Option<(egui::TextureHandle, [usize; 2])> {
    let id = egui::Id::unique(("tut_img", path));
    if let Some(v) = ctx.data(|d| d.get_temp::<Option<(egui::TextureHandle, [usize; 2])>>(id)) {
        return v;
    }
    let v = crate::ddocr::png_read(path).ok().map(|img| (super::texture(ctx, &path.to_string_lossy(), &img), [img.w, img.h]));
    ctx.data_mut(|d| d.insert_temp(id, v.clone()));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_reader_builds_the_tree() {
        let n = parse_html("<main><h2 class=\"part\" id=\"p1\" data-tab=\"1 · A\">Part 1 — A</h2><p>x &gt; <b>y</b><br>z</p></main>");
        let main = n.all().into_iter().find(|n| n.tag == "main").expect("main");
        let kids: Vec<&Node> = main.elements().collect();
        assert_eq!(kids.len(), 2);
        assert!(kids[0].has_class("part"));
        assert_eq!(kids[0].attr("data-tab"), Some("1 · A"));
        assert_eq!(kids[1].text(), "x > yz");
    }

    #[test]
    fn real_tutorial_parses_with_tldr_first() {
        let p = base_dir().join("docs").join("tutorial.html");
        if !p.exists() {
            return;
        }
        let t = parse_tutorial(&p).expect("parse");
        assert!(t.tabs.len() >= 5);
        assert!(t.tabs[0].tab.contains("TL;DR"));
        assert_eq!(t.anchors.get("part1"), Some(&1));
    }
}

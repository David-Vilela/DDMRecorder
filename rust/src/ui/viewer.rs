//! Screen print taken by "Print em 3 s", shown reduced (50%) in its own window. Click = add the pixel
//! with the print's colour; right click on a mark = remove it; drag (region mode) = mark the region.
//! Wheel = zoom at the mouse; drag with the middle button = move.

use eframe::egui::{self, Color32, PointerButton, Pos2, Rect, Sense, Stroke, StrokeKind, vec2};

use super::{Pal, texture};
use crate::ddocr::Region;
use crate::i18n::{tr, trf};
use crate::imaging::rgb_hex;
use crate::macros::{Pixel, region_summary};
use crate::win::Bgra;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Pixel,
    Region,
}

pub enum ViewerEvent {
    None,
    AddPixel(i32, i32, String),
    RemovePixel(usize),
    SetRegion(Region),
    Reprint,
    Close,
}

pub struct Viewer {
    id: egui::ViewportId,
    mode: ViewMode,
    vx: i32,
    vy: i32,
    img: Bgra,
    tex: Option<egui::TextureHandle>,
    /// canvas size in screen pixels
    cw: f32,
    ch: f32,
    levels: Vec<f32>,
    level: usize,
    ox: f32,
    oy: f32,
    drag: Option<(i32, i32, Option<Region>)>,
    pan: Option<(Pos2, f32, f32)>,
    hover: String,
    hover_color: Option<Color32>,
    pub reprint_label: Option<String>,
}

pub fn screen_size() -> (f32, f32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    // SAFETY: no preconditions.
    unsafe { (GetSystemMetrics(SM_CXSCREEN) as f32, GetSystemMetrics(SM_CYSCREEN) as f32) }
}

impl Viewer {
    pub fn new(id: &str, mode: ViewMode, shot: (i32, i32, Bgra)) -> Viewer {
        let mut v = Viewer {
            id: egui::ViewportId::from_hash_of(id),
            mode,
            vx: 0,
            vy: 0,
            img: Bgra { w: 1, h: 1, px: vec![0; 4] },
            tex: None,
            cw: 1.0,
            ch: 1.0,
            levels: Vec::new(),
            level: 0,
            ox: 0.0,
            oy: 0.0,
            drag: None,
            pan: None,
            hover: tr("Passe o mouse na imagem"),
            hover_color: None,
            reprint_label: None,
        };
        v.set_shot(shot);
        v
    }

    pub fn set_shot(&mut self, (vx, vy, img): (i32, i32, Bgra)) {
        let (sw, sh) = screen_size();
        let (w, h) = (img.w as f32, img.h as f32);
        // 50% of the screen; if it still doesn't fit (several monitors), smaller
        let k = 2f32.max((w / (sw * 0.92)).ceil()).max((h / (sh * 0.78)).ceil());
        self.cw = (w / k).floor();
        self.ch = (h / k).floor();
        self.levels = (2..=k as i32).rev().map(|j| 1.0 / j as f32).chain([1.0, 2.0, 4.0, 8.0, 16.0, 32.0]).collect();
        (self.vx, self.vy, self.img, self.tex) = (vx, vy, img, None);
        self.fit();
    }

    /// The piece of the print under a screen region (None if it falls outside).
    pub fn crop(&self, r: Region) -> Option<Bgra> {
        let (x0, y0) = (r.x - self.vx, r.y - self.vy);
        let (x1, y1) = ((x0 + r.w).min(self.img.w as i32), (y0 + r.h).min(self.img.h as i32));
        let (x0, y0) = (x0.max(0), y0.max(0));
        (x1 > x0 && y1 > y0).then(|| self.img.crop(x0 as usize, y0 as usize, (x1 - x0) as usize, (y1 - y0) as usize))
    }

    fn fit(&mut self) {
        self.level = 0;
        self.ox = 0.0;
        self.oy = 0.0;
    }

    fn scale(&self) -> f32 {
        self.levels[self.level]
    }

    fn zoom_step(&mut self, d: i32, at: Option<(f32, f32)>) {
        let new = (self.level as i32 + d).clamp(0, self.levels.len() as i32 - 1) as usize;
        if new == self.level {
            return;
        }
        let (cx, cy) = at.unwrap_or((self.cw / 2.0, self.ch / 2.0));
        let s = self.scale();
        let (px, py) = (self.ox + cx / s, self.oy + cy / s); // print point under the mouse
        self.level = new;
        let s = self.scale();
        (self.ox, self.oy) = (px - cx / s, py - cy / s); // stays under the mouse after the zoom
    }

    fn clamp(&mut self) {
        let s = self.scale();
        let (rw, rh) = (self.cw / s, self.ch / s);
        self.ox = self.ox.min((self.img.w as f32 - rw).max(0.0)).max(0.0).floor();
        self.oy = self.oy.min((self.img.h as f32 - rh).max(0.0)).max(0.0).floor();
    }

    fn color_at(&self, sx: usize, sy: usize) -> String {
        rgb_hex(self.img.rgb_at(sx, sy))
    }

    /// One frame of the viewer window. `pixels` / `region` = what to mark.
    pub fn show(&mut self, ctx: &egui::Context, p: &Pal, pixels: &[Pixel], region: Option<Region>) -> ViewerEvent {
        let title = if self.mode == ViewMode::Pixel {
            tr("Print da tela — clique no ponto para adicionar o pixel")
        } else {
            tr("Print da tela — arraste para marcar a região")
        };
        let ppp = ctx.pixels_per_point();
        let size = vec2(self.cw / ppp + 24.0, self.ch / ppp + 120.0);
        let builder = egui::ViewportBuilder::default().with_title(title).with_icon(super::window_icon()).with_inner_size(size).with_resizable(false).with_always_on_top();
        let mut ev = ViewerEvent::None;
        ctx.show_viewport_immediate(self.id, builder, |ctx, _| {
            if ctx.input(|i| i.viewport().close_requested() || i.key_pressed(egui::Key::Escape)) {
                ev = ViewerEvent::Close;
            }
            egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(10)).show(ctx, |ui| {
                let help = if self.mode == ViewMode::Pixel {
                    tr("Clique num ponto para adicionar o pixel (com a cor do print)  •  clique direito na marcação = tira o pixel  •  roda = zoom  •  arrastar com a roda apertada = mover a imagem")
                } else {
                    tr("Arraste com o botão esquerdo em volta do lugar do texto (deixe uma folga)  •  roda = zoom  •  arrastar com a roda apertada = mover a imagem")
                };
                ui.label(egui::RichText::new(help).color(p.link));
                let e = self.canvas(ui, p, pixels, region);
                if !matches!(e, ViewerEvent::None) {
                    ev = e;
                }
                ui.horizontal(|ui| {
                    if ui.button("−").clicked() {
                        self.zoom_step(-1, None);
                    }
                    if ui.button("+").clicked() {
                        self.zoom_step(1, None);
                    }
                    if ui.button(tr("Tela inteira")).clicked() {
                        self.fit();
                    }
                    let pct = self.scale() * 100.0;
                    ui.label(if pct >= 1.0 { format!("Zoom {pct:.0}%") } else { format!("Zoom {pct:.1}%") });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr("Fechar print")).clicked() {
                            ev = ViewerEvent::Close;
                        }
                        let label = self.reprint_label.clone().unwrap_or_else(|| tr("Tirar outro print em 3 s"));
                        if ui.add_enabled(self.reprint_label.is_none(), egui::Button::new(label)).clicked() {
                            ev = ViewerEvent::Reprint;
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.label(&self.hover);
                    if let Some(c) = self.hover_color {
                        let (r, _) = ui.allocate_exact_size(vec2(22.0, 14.0), Sense::hover());
                        ui.painter().rect_filled(r, 0.0, c);
                        ui.painter().rect_stroke(r, 0.0, Stroke::new(1.0, p.ink), StrokeKind::Inside);
                    }
                });
                if ui.input(|i| i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals)) {
                    self.zoom_step(1, None);
                }
                if ui.input(|i| i.key_pressed(egui::Key::Minus)) {
                    self.zoom_step(-1, None);
                }
            });
        });
        ev
    }

    fn canvas(&mut self, ui: &mut egui::Ui, p: &Pal, pixels: &[Pixel], region: Option<Region>) -> ViewerEvent {
        let ppp = ui.ctx().pixels_per_point();
        let tex = self.tex.get_or_insert_with(|| texture(ui.ctx(), "print", &self.img)).clone();
        let (rect, resp) = ui.allocate_exact_size(vec2(self.cw / ppp, self.ch / ppp), Sense::click_and_drag());
        let to_canvas = |pos: Pos2| ((pos.x - rect.min.x) * ppp, (pos.y - rect.min.y) * ppp);
        let mut ev = ViewerEvent::None;
        // zoom at the mouse
        if let Some(hp) = resp.hover_pos() {
            let dy: f32 = ui.input(|i| i.events.iter().filter_map(|e| if let egui::Event::MouseWheel { delta, .. } = e { Some(delta.y) } else { None }).sum());
            if dy != 0.0 {
                self.zoom_step(if dy > 0.0 { 1 } else { -1 }, Some(to_canvas(hp)));
            }
        }
        // pan with the middle button
        if resp.drag_started_by(PointerButton::Middle)
            && let Some(pp) = resp.interact_pointer_pos() {
                self.pan = Some((pp, self.ox, self.oy));
            }
        if resp.dragged_by(PointerButton::Middle)
            && let (Some((p0, ox, oy)), Some(pp)) = (self.pan, resp.interact_pointer_pos()) {
                let s = self.scale();
                self.ox = ox - (pp.x - p0.x) * ppp / s;
                self.oy = oy - (pp.y - p0.y) * ppp / s;
            }
        self.clamp();
        let s = self.scale();
        let src_at = |me: &Viewer, pos: Pos2| -> Option<(usize, usize)> {
            let (cx, cy) = to_canvas(pos);
            let (sx, sy) = ((me.ox + cx / s) as i64, (me.oy + cy / s) as i64);
            (cx >= 0.0 && cy >= 0.0 && cx < me.cw && cy < me.ch && sx >= 0 && sy >= 0 && (sx as usize) < me.img.w && (sy as usize) < me.img.h)
                .then_some((sx as usize, sy as usize))
        };
        let (w, h) = (self.img.w as f32, self.img.h as f32);
        let uv = Rect::from_min_max(
            egui::pos2(self.ox / w, self.oy / h),
            egui::pos2(((self.ox + self.cw / s) / w).min(1.0), ((self.oy + self.ch / s) / h).min(1.0)),
        );
        let shown = Rect::from_min_size(rect.min, vec2(((w - self.ox) * s).min(self.cw) / ppp, ((h - self.oy) * s).min(self.ch) / ppp));
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_gray(32));
        painter.image(tex.id(), shown, uv, Color32::WHITE);

        if let Some(hp) = resp.hover_pos()
            && let Some((sx, sy)) = src_at(self, hp) {
                let col = self.color_at(sx, sy);
                self.hover = trf("Print:  X {v0}   Y {v1}   cor {col}", &[("v0", &(sx as i32 + self.vx).to_string()), ("v1", &(sy as i32 + self.vy).to_string()), ("col", &col)]);
                self.hover_color = Some(super::hex(&col));
            }
        let gold = Color32::from_rgb(0xFF, 0xD4, 0x00);
        let to_pt = |x: f32, y: f32| egui::pos2(rect.min.x + x / ppp, rect.min.y + y / ppp);
        match self.mode {
            ViewMode::Region => {
                let drag_rect = |me: &Viewer, pos: Pos2, x0: i32, y0: i32| {
                    let (cx, cy) = to_canvas(pos);
                    let (cx, cy) = (cx.clamp(0.0, me.cw - 1.0), cy.clamp(0.0, me.ch - 1.0));
                    let x = (me.ox + cx / s) as i32 + me.vx;
                    let y = (me.oy + cy / s) as i32 + me.vy;
                    Region { x: x0.min(x), y: y0.min(y), w: (x - x0).abs() + 1, h: (y - y0).abs() + 1 }
                };
                if (resp.drag_started_by(PointerButton::Primary) || resp.clicked())
                    && let Some((sx, sy)) = resp.interact_pointer_pos().and_then(|pp| src_at(self, pp)) {
                        self.drag = Some((sx as i32 + self.vx, sy as i32 + self.vy, None));
                    }
                if resp.dragged_by(PointerButton::Primary)
                    && let (Some((x0, y0, _)), Some(pp)) = (self.drag, resp.interact_pointer_pos()) {
                        let r = drag_rect(self, pp, x0, y0);
                        self.hover = trf("Região: {r}", &[("r", &region_summary(&r))]);
                        self.drag = Some((x0, y0, Some(r)));
                    }
                if (resp.drag_stopped_by(PointerButton::Primary) || (resp.clicked() && self.drag.is_some()))
                    && let (Some((x0, y0, _)), Some(pp)) = (self.drag.take(), resp.interact_pointer_pos()) {
                        let r = drag_rect(self, pp, x0, y0);
                        if r.w >= 4 && r.h >= 4 {
                            self.hover = trf("Região escolhida: {r}", &[("r", &region_summary(&r))]);
                            ev = ViewerEvent::SetRegion(r);
                        } else {
                            self.hover = tr("Arraste para desenhar um retângulo (um clique só não marca a região)");
                        }
                    }
                let r = self.drag.and_then(|d| d.2).or(region);
                if let Some(r) = r.filter(|r| r.w > 0 && r.h > 0) {
                    let a = to_pt((r.x - self.vx) as f32 * s - self.ox * s, (r.y - self.vy) as f32 * s - self.oy * s);
                    let b = egui::pos2(a.x + r.w as f32 * s / ppp, a.y + r.h as f32 * s / ppp);
                    let rr = Rect::from_min_max(a, b);
                    painter.rect_stroke(rr.expand(1.0), 0.0, Stroke::new(1.0, Color32::BLACK), StrokeKind::Outside);
                    painter.rect_stroke(rr, 0.0, Stroke::new(2.0, gold), StrokeKind::Middle);
                }
            }
            ViewMode::Pixel => {
                let rad = (s / 2.0 + 3.0).max(4.0);
                let mark = |me: &Viewer, px: &Pixel| {
                    (((px.x - me.vx) as f32 - me.ox + 0.5) * s, ((px.y - me.vy) as f32 - me.oy + 0.5) * s)
                };
                for (i, px) in pixels.iter().enumerate() {
                    let (cx, cy) = mark(self, px);
                    if cx < -rad || cy < -rad || cx > self.cw + rad || cy > self.ch + rad {
                        continue;
                    }
                    let c = to_pt(cx, cy);
                    let rr = Rect::from_center_size(c, vec2(2.0 * rad / ppp, 2.0 * rad / ppp));
                    painter.rect_stroke(rr.expand(1.0), 0.0, Stroke::new(1.0, Color32::BLACK), StrokeKind::Outside);
                    painter.rect_stroke(rr, 0.0, Stroke::new(2.0, gold), StrokeKind::Middle);
                    let (pos, align) = if cy - rad > 16.0 {
                        (egui::pos2(rr.max.x + 3.0, rr.min.y - 2.0), egui::Align2::LEFT_BOTTOM)
                    } else {
                        (egui::pos2(rr.max.x + 3.0, rr.max.y + 2.0), egui::Align2::LEFT_TOP)
                    };
                    painter.text(pos, align, (i + 1).to_string(), egui::FontId::proportional(12.0), gold);
                }
                if resp.clicked()
                    && let Some((sx, sy)) = resp.interact_pointer_pos().and_then(|pp| src_at(self, pp)) {
                        ev = ViewerEvent::AddPixel(sx as i32 + self.vx, sy as i32 + self.vy, self.color_at(sx, sy));
                    }
                if resp.secondary_clicked()
                    && let Some(pp) = resp.interact_pointer_pos() {
                        let (cx, cy) = to_canvas(pp);
                        let best = pixels
                            .iter()
                            .enumerate()
                            .map(|(i, px)| {
                                let (mx, my) = mark(self, px);
                                ((mx - cx).abs().max((my - cy).abs()), i)
                            })
                            .filter(|(d, _)| *d <= rad + 3.0)
                            .min_by(|a, b| a.0.total_cmp(&b.0));
                        match best {
                            Some((_, i)) => {
                                let px = &pixels[i];
                                self.hover = trf(
                                    "Pixel {v0} tirado (X {v1}  Y {v2}  {v3})",
                                    &[("v0", &(i + 1).to_string()), ("v1", &px.x.to_string()), ("v2", &px.y.to_string()), ("v3", &px.color)],
                                );
                                ev = ViewerEvent::RemovePixel(i);
                            }
                            None => self.hover = tr("Clique direito em cima de uma marcação amarela para tirar o pixel"),
                        }
                    }
            }
        }
        let _ = p;
        ev
    }
}

/// True if the print came out all black (a game in exclusive full screen).
pub fn all_black(img: &Bgra) -> bool {
    !img.px.as_chunks::<4>().0.iter().any(|p| p[0] != 0 || p[1] != 0 || p[2] != 0)
}

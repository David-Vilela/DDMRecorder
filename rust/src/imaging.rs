//! Image work for the DDOCR: text masks, Otsu threshold, cutting text into letters, letter
//! templates ("the game's font"), icons (hearts) and bars, and preparing an image for Tesseract.
//! The Python version did this with numpy; here it is plain loops over the pixels.

use serde::{Deserialize, Serialize};

use crate::win::Bgra;

pub const GLYPH_W: usize = 12;
pub const GLYPH_H: usize = 16;
pub const FONT_MIN_SCORE: f64 = 0.78;

pub fn rgb_hex((r, g, b): (u8, u8, u8)) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

/// "#RRGGBB" (with or without #) -> (r, g, b).
pub fn hex_rgb(s: &str) -> Result<(u8, u8, u8), String> {
    let t = s.trim();
    let t = t.trim_start_matches('#');
    if t.len() != 6 || !t.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(crate::i18n::trf("cor inválida: {s!r} (use #RRGGBB)", &[("s", t)]));
    }
    let p = |i: usize| u8::from_str_radix(&t[i..i + 2], 16).unwrap_or(0);
    Ok((p(0), p(2), p(4)))
}

/// A yes/no picture: which pixels are text (or a colour).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mask {
    pub w: usize,
    pub h: usize,
    pub on: Vec<bool>,
}

impl Mask {
    pub fn get(&self, x: usize, y: usize) -> bool {
        self.on[y * self.w + x]
    }

    fn any_row(&self, y: usize, x0: usize, x1: usize) -> bool {
        self.on[y * self.w + x0..y * self.w + x1].iter().any(|&v| v)
    }

    /// Rows y0..y1 that have something, per row.
    fn rows_any(&self, y0: usize, y1: usize, x0: usize, x1: usize) -> Vec<bool> {
        (y0..y1).map(|y| self.any_row(y, x0, x1)).collect()
    }

    fn cols_any(&self, y0: usize, y1: usize, x0: usize, x1: usize) -> Vec<bool> {
        (x0..x1).map(|x| (y0..y1).any(|y| self.get(x, y))).collect()
    }

    fn sub(&self, x0: usize, x1: usize, y0: usize, y1: usize) -> Mask {
        let mut on = Vec::with_capacity((x1 - x0) * (y1 - y0));
        for y in y0..y1 {
            on.extend_from_slice(&self.on[y * self.w + x0..y * self.w + x1]);
        }
        Mask { w: x1 - x0, h: y1 - y0, on }
    }

    fn count(&self) -> usize {
        self.on.iter().filter(|&&v| v).count()
    }

    fn count_in(&self, x0: usize, x1: usize, y0: usize, y1: usize) -> usize {
        (y0..y1).map(|y| self.on[y * self.w + x0..y * self.w + x1].iter().filter(|&&v| v).count()).sum()
    }
}

/// Pixels with the colour (each channel may vary up to tol).
pub fn color_mask(img: &Bgra, color: (u8, u8, u8), tol: i32) -> Mask {
    let (r, g, b) = (i32::from(color.0), i32::from(color.1), i32::from(color.2));
    let on = img
        .px
        .as_chunks::<4>().0.iter()
        .map(|p| {
            let d = (i32::from(p[2]) - r).abs().max((i32::from(p[1]) - g).abs()).max((i32::from(p[0]) - b).abs());
            d <= tol
        })
        .collect();
    Mask { w: img.w, h: img.h, on }
}

/// numpy.percentile with linear interpolation.
fn percentile(sorted: &[f32], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = (sorted.len() - 1) as f64 * p / 100.0;
    let lo = idx.floor() as usize;
    let hi = (lo + 1).min(sorted.len() - 1);
    let a = f64::from(sorted[lo]);
    a + (f64::from(sorted[hi]) - a) * (idx - lo as f64)
}

pub fn median(values: &[f64]) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

/// A grey image as floats.
#[derive(Debug, Clone)]
pub struct Gray {
    pub w: usize,
    pub h: usize,
    pub v: Vec<f32>,
}

fn border<T: Copy>(w: usize, h: usize, at: impl Fn(usize, usize) -> T) -> Vec<T> {
    let mut b = Vec::with_capacity(2 * w + 2 * h);
    b.extend((0..w).map(|x| at(x, 0)));
    b.extend((0..w).map(|x| at(x, h - 1)));
    b.extend((0..h).map(|y| at(0, y)));
    b.extend((0..h).map(|y| at(w - 1, y)));
    b
}

/// Grey with dark text on a light background (inverted when the background is dark), contrast stretched.
pub fn gray_text_dark(img: &Bgra) -> Gray {
    let mut v: Vec<f32> = img
        .px
        .as_chunks::<4>().0.iter()
        .map(|p| f32::from(p[0]) * 0.114 + f32::from(p[1]) * 0.587 + f32::from(p[2]) * 0.299)
        .collect();
    let (w, h) = (img.w, img.h);
    if w > 0 && h > 0 {
        let b: Vec<f64> = border(w, h, |x, y| f64::from(v[y * w + x]));
        if median(&b) < 128.0 {
            for g in &mut v {
                *g = 255.0 - *g; // dark background: invert
            }
        }
        let mut sorted = v.clone();
        sorted.sort_by(f32::total_cmp);
        let (lo, hi) = (percentile(&sorted, 2.0), percentile(&sorted, 98.0));
        if hi - lo > 8.0 {
            let k = 255.0 / (hi - lo);
            for g in &mut v {
                *g = ((f64::from(*g) - lo) * k).clamp(0.0, 255.0) as f32;
            }
        }
    }
    Gray { w, h, v }
}

/// Otsu's threshold (splits text and background by the histogram).
pub fn otsu_level(g: &Gray) -> usize {
    let mut hist = [0f64; 256];
    for &v in &g.v {
        hist[v.clamp(0.0, 255.0) as usize] += 1.0;
    }
    let total: f64 = hist.iter().sum::<f64>().max(1.0);
    let (mut omega, mut mu) = ([0f64; 256], [0f64; 256]);
    let (mut o, mut m) = (0.0, 0.0);
    for i in 0..256 {
        let p = hist[i] / total;
        o += p;
        m += p * i as f64;
        omega[i] = o;
        mu[i] = m;
    }
    let mu_t = mu[255];
    let mut best = (0, f64::NEG_INFINITY);
    for i in 0..256 {
        let sb = (mu_t * omega[i] - mu[i]).powi(2) / (omega[i] * (1.0 - omega[i]) + 1e-12);
        if sb > best.1 {
            best = (i, sb);
        }
    }
    best.0
}

/// How a profile prepares the image. Every field is optional, as in the profile file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Prep {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tol: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bin: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub psm: Option<i64>,
}

impl Prep {
    fn color_rgb(&self) -> Option<(u8, u8, u8)> {
        self.color.as_deref().filter(|c| !c.is_empty()).and_then(|c| hex_rgb(c).ok())
    }

    fn tol(&self) -> i32 {
        self.tol.unwrap_or(40) as i32
    }
}

/// Text pixels, the same way the profile's preparation sees the image.
pub fn text_mask(img: &Bgra, prep: &Prep) -> Mask {
    if let Some(c) = prep.color_rgb() {
        return color_mask(img, c, prep.tol());
    }
    let g = gray_text_dark(img);
    let t = otsu_level(&g) as f32;
    // <=: with only two tones (sharp text) the threshold is the text's own grey
    Mask { w: g.w, h: g.h, on: g.v.iter().map(|&v| v <= t).collect() }
}

/// Spans [start, end) where v is true; holes of up to gap-1 positions don't cut.
pub fn runs(v: &[bool], gap: usize) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut last: Option<usize> = None;
    for (i, _) in v.iter().enumerate().filter(|(_, b)| **b) {
        match (last, out.last_mut()) {
            (Some(l), Some(cur)) if i - l <= gap => cur.1 = i + 1,
            _ => out.push((i, i + 1)),
        }
        last = Some(i);
    }
    out
}

#[derive(Debug, Clone)]
pub struct Glyph {
    pub x0: usize,
    pub x1: usize,
    pub y0: usize,
    pub bitmap: Mask,
}

#[derive(Debug, Clone)]
pub struct Line {
    pub h: usize,
    pub glyphs: Vec<Glyph>,
}

/// Text lines and the letters of each.
pub fn segment_glyphs(mask: &Mask) -> Vec<Line> {
    if mask.w == 0 || mask.h == 0 {
        return Vec::new();
    }
    let rows = runs(&mask.rows_any(0, mask.h, 0, mask.w), 1);
    let Some(tall) = rows.iter().map(|(a, b)| b - a).max() else { return Vec::new() };
    let tall_f = tall as f64;
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (a, b) in rows {
        // low pieces (the dot of an i, an accent) join the neighbouring line
        if let Some(last) = merged.last_mut() {
            let small = ((b - a) as f64) < 0.4 * tall_f || ((last.1 - last.0) as f64) < 0.4 * tall_f;
            if small && a - last.1 <= (tall / 3).max(2) {
                last.1 = b;
                continue;
            }
        }
        merged.push((a, b));
    }
    let mut lines = Vec::new();
    for (y0, y1) in merged {
        let mut glyphs = Vec::new();
        for (x0, x1) in runs(&mask.cols_any(y0, y1, 0, mask.w), 1) {
            let ys: Vec<usize> = (y0..y1).filter(|&y| mask.any_row(y, x0, x1)).collect();
            let (Some(&top), Some(&bot)) = (ys.first(), ys.last()) else { continue };
            let g = mask.sub(x0, x1, top, bot + 1);
            if g.count() >= 2 {
                glyphs.push(Glyph { x0, x1, y0: top - y0, bitmap: g });
            }
        }
        if !glyphs.is_empty() {
            lines.push(Line { h: y1 - y0, glyphs });
        }
    }
    lines
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round_ties_even() / 1000.0
}

/// A letter template: a 12×16 grid plus its shape. `ch` empty = "not text".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GlyphFeatures {
    pub grid: String,
    pub aspect: f64,
    pub relh: f64,
    pub top: f64,
    #[serde(default)]
    pub ch: String,
}

pub fn glyph_features(g: &Mask, line_h: usize, top: usize) -> GlyphFeatures {
    let (h, w) = (g.h, g.w);
    let mut grid = String::with_capacity(GLYPH_W * GLYPH_H);
    for gy in 0..GLYPH_H {
        let y = ((gy as f64 + 0.5) * h as f64 / GLYPH_H as f64) as usize;
        for gx in 0..GLYPH_W {
            let x = ((gx as f64 + 0.5) * w as f64 / GLYPH_W as f64) as usize;
            grid.push(if g.get(x, y) { '1' } else { '0' });
        }
    }
    let lh = line_h.max(1) as f64;
    GlyphFeatures {
        grid,
        aspect: round3(w as f64 / h as f64),
        relh: round3(h as f64 / lh),
        top: round3(top as f64 / lh),
        ch: String::new(),
    }
}

pub fn glyph_score(a: &GlyphFeatures, t: &GlyphFeatures) -> f64 {
    let (ga, gt) = (a.grid.as_bytes(), t.grid.as_bytes());
    let n = ga.len().max(gt.len()).max(1);
    let diff = (0..n).filter(|&i| ga.get(i) != gt.get(i)).count() as f64 / n as f64;
    let shape = (a.aspect.max(1e-3) / t.aspect.max(1e-3)).ln().abs();
    1.0 - diff - 0.5 * shape - 0.5 * (a.relh - t.relh).abs() - 0.3 * (a.top - t.top).abs()
}

/// Does the drawing match something the user said isn't text?
pub fn is_junk(f: &GlyphFeatures, junk: &[GlyphFeatures]) -> bool {
    junk.iter().any(|j| glyph_score(f, j) >= FONT_MIN_SCORE)
}

fn drop_junk_lines(lines: Vec<Line>, junk: &[GlyphFeatures]) -> Vec<Line> {
    if junk.is_empty() {
        return lines;
    }
    lines
        .into_iter()
        .filter_map(|line| {
            let h = line.h;
            let keep: Vec<Glyph> =
                line.glyphs.into_iter().filter(|g| !is_junk(&glyph_features(&g.bitmap, h, g.y0), junk)).collect();
            (!keep.is_empty()).then_some(Line { h, glyphs: keep })
        })
        .collect()
}

/// A sample: the print, the right text, and what the DDOCR had read.
#[derive(Debug, Clone)]
pub struct Sample {
    pub img: Bgra,
    pub text: String,
    pub read: Option<String>,
}

/// What the user DELETED from the text read becomes "not text": the drawing (when the letters read
/// match the pieces of the image) and the whole deleted word. Returns (junk templates, dropped words).
pub fn learn_junk(samples: &[Sample], prep: &Prep) -> (Vec<GlyphFeatures>, Vec<String>) {
    use crate::text::{Tag, fold_text, opcodes};
    let mut junk: Vec<GlyphFeatures> = Vec::new();
    let mut drop = std::collections::BTreeSet::new();
    for smp in samples {
        let Some(read) = smp.read.as_deref().filter(|r| !r.is_empty()) else { continue };
        let rt: Vec<String> = read.split_whitespace().map(fold_text).collect();
        let lt: Vec<String> = smp.text.split_whitespace().map(fold_text).collect();
        for (tag, i1, i2, _, _) in opcodes(&rt, &lt) {
            if tag == Tag::Delete {
                drop.extend(rt[i1..i2].iter().filter(|t| !t.is_empty()).cloned());
            }
        }
        let a: Vec<char> = read.chars().filter(|c| !c.is_whitespace()).collect();
        let b: Vec<char> = smp.text.chars().filter(|c| !c.is_whitespace()).collect();
        let mut deleted = std::collections::BTreeSet::new();
        for (tag, i1, i2, _, _) in opcodes(&a, &b) {
            if tag == Tag::Delete {
                deleted.extend(i1..i2);
            }
        }
        if deleted.is_empty() {
            continue;
        }
        let glyphs: Vec<(Glyph, usize)> = segment_glyphs(&text_mask(&smp.img, prep))
            .into_iter()
            .flat_map(|l| {
                let h = l.h;
                l.glyphs.into_iter().map(move |g| (g, h))
            })
            .collect();
        if glyphs.len() != a.len() {
            continue;
        }
        for i in deleted {
            let (g, lh) = &glyphs[i];
            let f = glyph_features(&g.bitmap, *lh, g.y0);
            if !is_junk(&f, &junk) {
                junk.push(f);
            }
        }
    }
    junk.truncate(40);
    (junk, drop.into_iter().take(200).collect())
}

/// Removes from the text the words the user said aren't text.
pub fn apply_drop(text: &str, drop: &[String]) -> String {
    if text.is_empty() || drop.is_empty() {
        return text.to_string();
    }
    text.split('\n')
        .map(|line| {
            line.split_whitespace().filter(|t| !drop.contains(&crate::text::fold_text(t))).collect::<Vec<_>>().join(" ")
        })
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Paints the drawings that aren't text with the background colour (before Tesseract reads).
pub fn erase_junk(img: &Bgra, prep: &Prep, junk: &[GlyphFeatures]) -> Option<Bgra> {
    if junk.is_empty() || img.w == 0 || img.h == 0 {
        return None;
    }
    let (w, h) = (img.w, img.h);
    let mask = text_mask(img, prep);
    let mut bg = [0u8; 4];
    for (c, slot) in bg.iter_mut().enumerate() {
        let b: Vec<f64> = border(w, h, |x, y| f64::from(img.px[(y * w + x) * 4 + c]));
        *slot = median(&b) as u8;
    }
    let mut out = img.clone();
    let mut hit = false;
    for (y0, y1) in runs(&mask.rows_any(0, h, 0, w), 1) {
        for (x0, x1) in runs(&mask.cols_any(y0, y1, 0, w), 1) {
            let ys: Vec<usize> = (y0..y1).filter(|&y| mask.any_row(y, x0, x1)).collect();
            let (Some(&top), Some(&bot)) = (ys.first(), ys.last()) else { continue };
            let g = mask.sub(x0, x1, top, bot + 1);
            if g.count() >= 2 && is_junk(&glyph_features(&g, y1 - y0, top - y0), junk) {
                for y in y0.saturating_sub(1)..(y1 + 1).min(h) {
                    for x in x0.saturating_sub(1)..(x1 + 1).min(w) {
                        out.px[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&bg);
                    }
                }
                hit = true;
            }
        }
    }
    hit.then_some(out)
}

/// Learns each letter's drawing from the samples where the letter count matches the right text.
pub fn learn_font(samples: &[Sample], prep: &Prep, junk: &[GlyphFeatures]) -> Option<Vec<GlyphFeatures>> {
    let mut per: Vec<(char, Vec<GlyphFeatures>)> = Vec::new(); // insertion order, like a Python dict
    for smp in samples {
        let lines = drop_junk_lines(segment_glyphs(&text_mask(&smp.img, prep)), junk);
        let labs: Vec<&str> = smp.text.split('\n').filter(|l| !l.trim().is_empty()).collect();
        if lines.len() != labs.len() {
            continue;
        }
        for (line, lab) in lines.iter().zip(labs) {
            let chars: Vec<char> = lab.chars().filter(|c| !c.is_whitespace()).collect();
            if chars.len() != line.glyphs.len() {
                continue;
            }
            for (g, c) in line.glyphs.iter().zip(chars) {
                let idx = match per.iter().position(|(k, _)| *k == c) {
                    Some(i) => i,
                    None => {
                        per.push((c, Vec::new()));
                        per.len() - 1
                    }
                };
                if per[idx].1.len() < 3 {
                    let mut f = glyph_features(&g.bitmap, line.h, g.y0);
                    f.ch = c.to_string();
                    per[idx].1.push(f);
                }
            }
        }
    }
    (!per.is_empty()).then(|| per.into_iter().flat_map(|(_, v)| v).collect())
}

/// Reads with the game's font templates. None if any letter doesn't match well (then Tesseract reads).
pub fn font_read(img: &Bgra, prep: &Prep, font: &[GlyphFeatures], junk: &[GlyphFeatures]) -> Option<String> {
    if font.is_empty() {
        return None;
    }
    let temps: Vec<GlyphFeatures> =
        font.iter().cloned().chain(junk.iter().map(|j| GlyphFeatures { ch: String::new(), ..j.clone() })).collect();
    let lines = segment_glyphs(&text_mask(img, prep));
    if lines.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for line in &lines {
        let gl = &line.glyphs;
        let widths: Vec<f64> = gl.iter().map(|g| (g.x1 - g.x0) as f64).collect();
        let gaps: Vec<f64> = gl.windows(2).map(|p| p[1].x0 as f64 - p[0].x1 as f64).collect();
        let med_gap = if gaps.is_empty() { 0.0 } else { median(&gaps) };
        let med_w = if widths.is_empty() { 1.0 } else { median(&widths) };
        let space = (2.0 * med_gap + 1.0).max(0.45 * med_w).max(2.0);
        let mut txt = String::new();
        for (i, g) in gl.iter().enumerate() {
            let f = glyph_features(&g.bitmap, line.h, g.y0);
            let (mut best, mut ch) = (-1.0, "");
            for t in &temps {
                let sc = glyph_score(&f, t);
                if sc > best {
                    (best, ch) = (sc, t.ch.as_str());
                }
            }
            if best < FONT_MIN_SCORE {
                return None;
            }
            if ch.is_empty() {
                continue; // a game drawing, not a letter
            }
            if !txt.is_empty() && i > 0 && gaps[i - 1] >= space {
                txt.push(' ');
            }
            txt.push_str(ch);
        }
        if !txt.is_empty() {
            out.push(txt);
        }
    }
    Some(out.join("\n"))
}

/// Most common colours in the samples, leaving out the background (candidates for the text colour).
pub fn sample_colors(samples: &[Sample], limit: usize) -> Vec<String> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for smp in samples {
        let px = &smp.img.px;
        let key = |p: &[u8]| (usize::from(p[2] >> 4) << 8) | (usize::from(p[1] >> 4) << 4) | usize::from(p[0] >> 4);
        let mut cnt = vec![0usize; 4096];
        for p in px.as_chunks::<4>().0 {
            cnt[key(p)] += 1;
        }
        // numpy: unique keys sorted, then argsort(-count) — a stable order of keys by count
        let mut order: Vec<usize> = (0..4096).filter(|&k| cnt[k] > 0).collect();
        order.sort_by(|a, b| cnt[*b].cmp(&cnt[*a]));
        for &k in order.iter().skip(1).take(limit + 1) {
            let (mut s, mut n) = ([0f64; 3], 0f64);
            for p in px.as_chunks::<4>().0.iter().filter(|p| key(&p[..]) == k) {
                s[0] += f64::from(p[2]);
                s[1] += f64::from(p[1]);
                s[2] += f64::from(p[0]);
                n += 1.0;
            }
            let col = rgb_hex(((s[0] / n) as u8, (s[1] / n) as u8, (s[2] / n) as u8));
            match counts.iter_mut().find(|(c, _)| *c == col) {
                Some(e) => e.1 += cnt[k],
                None => counts.push((col, cnt[k])),
            }
        }
    }
    counts.sort_by_key(|c| std::cmp::Reverse(c.1));
    counts.into_iter().take(limit).map(|(c, _)| c).collect()
}

/// How to read icons or a bar: full colour, empty colour (icons), tolerance, step and reference.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub full: Option<String>,
    pub empty: Option<String>,
    pub tol: i32,
    pub step: f64,
    pub reference: i64,
}

pub const ICON_STEPS: [f64; 3] = [1.0, 0.5, 0.25];

/// (full, total) icons in the region: full = pixels of the "full" colour; empty = the "empty" colour
/// (optional). Fractions (half a heart, a quarter) by the full pixels compared with a whole icon.
pub fn count_icons(img: &Bgra, look: &Look) -> (f64, usize) {
    let Some(full_c) = look.full.as_deref().and_then(|c| hex_rgb(c).ok()) else { return (0.0, 0) };
    let full = color_mask(img, full_c, look.tol);
    let anyc = match look.empty.as_deref().and_then(|c| hex_rgb(c).ok()) {
        Some(e) => {
            let em = color_mask(img, e, look.tol);
            Mask { w: full.w, h: full.h, on: full.on.iter().zip(&em.on).map(|(a, b)| *a || *b).collect() }
        }
        None => full.clone(),
    };
    let (w, h) = (img.w, img.h);
    let mut blobs = Vec::new();
    for (y0, y1) in runs(&anyc.rows_any(0, h, 0, w), 3) {
        for (x0, x1) in runs(&anyc.cols_any(y0, y1, 0, w), 2) {
            blobs.push((y0, y1, x0, x1));
        }
    }
    if blobs.is_empty() {
        return (0.0, 0);
    }
    let med = median(&blobs.iter().map(|b| (b.3 - b.2) as f64).collect::<Vec<_>>());
    let mut icons = Vec::new();
    for (y0, y1, x0, x1) in blobs {
        let bw = x1 - x0;
        if (bw as f64) < 0.25 * med {
            continue; // dirt
        }
        let k = if bw as f64 > 1.5 * med { (bw as f64 / med).round_ties_even() as usize } else { 1 }; // icons touching
        for j in 0..k {
            icons.push((y0, y1, x0 + j * bw / k, x0 + (j + 1) * bw / k));
        }
    }
    let fills: Vec<usize> = icons.iter().map(|&(y0, y1, x0, x1)| full.count_in(x0, x1, y0, y1)).collect();
    let reference =
        if look.reference > 0 { look.reference as f64 } else { fills.iter().copied().max().unwrap_or(0) as f64 };
    let step = if look.step == 0.0 { 1.0 } else { look.step };
    let mut got = 0.0;
    if reference > 0.0 {
        for f in &fills {
            got += (((*f as f64 / reference) / step).round_ties_even() * step).min(1.0);
        }
    }
    (got, icons.len())
}

/// Percentage of the bar filled with the "full" colour (lying or standing, as the region is).
pub fn measure_bar(img: &Bgra, look: &Look) -> f64 {
    let Some(c) = look.full.as_deref().and_then(|c| hex_rgb(c).ok()) else { return 0.0 };
    let m = color_mask(img, c, look.tol);
    let (w, h) = (img.w, img.h);
    let prof: Vec<f64> = if w >= h {
        (0..w).map(|x| (0..h).filter(|&y| m.get(x, y)).count() as f64 / h.max(1) as f64).collect()
    } else {
        (0..h).map(|y| (0..w).filter(|&x| m.get(x, y)).count() as f64 / w.max(1) as f64).collect()
    };
    let filled = prof.iter().filter(|&&v| v >= 0.3).count() as f64;
    let total = if look.reference > 0 { look.reference as f64 } else { prof.len() as f64 };
    (100.0 * filled / total.max(1.0)).clamp(0.0, 100.0)
}

/// The text that goes into the variable: icons "2.75/4"; bar "70".
pub fn read_image_value(icons: bool, img: &Bgra, look: &Look) -> String {
    if icons {
        let (got, total) = count_icons(img, look);
        format!("{}/{}", crate::text::format_number(got), total)
    } else {
        crate::text::format_number((measure_bar(img, look) * 10.0).round_ties_even() / 10.0)
    }
}

/// Screen pixels -> 8-bit grey ready for Tesseract: (pixels, width, height). Small letters are
/// enlarged (bilinear), and a white border is added.
pub fn prepare_for_ocr(img: &Bgra, prep: &Prep) -> (Vec<u8>, usize, usize) {
    let (w, h) = (img.w, img.h);
    let g: Vec<f32> = if let Some(c) = prep.color_rgb() {
        color_mask(img, c, prep.tol()).on.iter().map(|&t| if t { 0.0 } else { 255.0 }).collect() // text black
    } else {
        let g = gray_text_dark(img);
        if prep.bin == Some(true) {
            let t = otsu_level(&g) as f32;
            g.v.iter().map(|&v| if v > t { 255.0 } else { 0.0 }).collect()
        } else {
            g.v
        }
    };
    let mut k: usize = if h < 24 {
        4
    } else if h < 40 {
        3
    } else if h < 100 {
        2
    } else {
        1
    };
    if let Some(pk) = prep.k.filter(|&v| v != 0) {
        k = pk.max(0) as usize;
    }
    let cap = (6_000_000f64 / (w * h).max(1) as f64).sqrt() as usize;
    k = k.min(cap).max(1);
    let (nw, nh) = (w * k, h * k);
    let lin = |n: usize, steps: usize, i: usize| if steps <= 1 { 0.0 } else { i as f64 * (n - 1) as f64 / (steps - 1) as f64 };
    let pad = 12;
    let (ow, oh) = (nw + 2 * pad, nh + 2 * pad);
    let mut out = vec![255u8; ow * oh];
    for oy in 0..nh {
        let ys = if k > 1 { lin(h, nh, oy) } else { oy as f64 };
        let y0 = ys.floor() as usize;
        let y1 = (y0 + 1).min(h - 1);
        let wy = ys - y0 as f64;
        for ox in 0..nw {
            let xs = if k > 1 { lin(w, nw, ox) } else { ox as f64 };
            let x0 = xs.floor() as usize;
            let x1 = (x0 + 1).min(w - 1);
            let wx = xs - x0 as f64;
            let at = |x: usize, y: usize| f64::from(g[y * w + x]);
            let v = if k > 1 {
                (at(x0, y0) * (1.0 - wx) + at(x1, y0) * wx) * (1.0 - wy) + (at(x0, y1) * (1.0 - wx) + at(x1, y1) * wx) * wy
            } else {
                at(ox, oy)
            };
            out[(oy + pad) * ow + ox + pad] = v as u8;
        }
    }
    (out, ow, oh)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(w: usize, h: usize, f: impl Fn(usize, usize) -> (u8, u8, u8)) -> Bgra {
        let mut px = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let (r, g, b) = f(x, y);
                px.extend_from_slice(&[b, g, r, 255]);
            }
        }
        Bgra { w, h, px }
    }

    #[test]
    fn runs_with_gaps() {
        let v = [false, true, true, false, true, false, false, true];
        assert_eq!(runs(&v, 1), vec![(1, 3), (4, 5), (7, 8)]);
        assert_eq!(runs(&v, 2), vec![(1, 5), (7, 8)]);
        assert!(runs(&[false, false], 1).is_empty());
    }

    #[test]
    fn hex_and_back() {
        assert_eq!(hex_rgb("#ff0080").unwrap(), (255, 0, 128));
        assert_eq!(rgb_hex((255, 0, 128)), "#FF0080");
        assert!(hex_rgb("red").is_err());
    }

    #[test]
    fn otsu_splits_two_levels() {
        let g = Gray { w: 4, h: 1, v: vec![10.0, 10.0, 200.0, 200.0] };
        let t = otsu_level(&g);
        assert!((10..200).contains(&t));
    }

    #[test]
    fn icons_and_bar() {
        // three red 4x4 icons with 3-pixel gaps, the last one half filled
        let red = (255, 0, 0);
        let im = img(21, 4, |x, y| {
            let icon = x / 7;
            let inx = x % 7;
            if inx >= 4 || (icon == 2 && y >= 2) { (0, 0, 0) } else { red }
        });
        let look = Look { full: Some("#FF0000".into()), empty: None, tol: 40, step: 0.5, reference: 0 };
        assert_eq!(count_icons(&im, &look), (2.5, 3));
        let bar = img(10, 2, |x, _| if x < 7 { red } else { (0, 0, 0) });
        assert_eq!(measure_bar(&bar, &look), 70.0);
        assert_eq!(read_image_value(false, &bar, &look), "70");
    }

    #[test]
    fn segment_two_letters_and_font_round_trip() {
        // two vertical bars of different widths on white, with a grey (anti-aliased) edge
        let im = img(12, 10, |x, y| {
            if (1..9).contains(&y) && ((1..3).contains(&x) || (6..10).contains(&x)) {
                (0, 0, 0)
            } else if (1..9).contains(&y) && x == 3 {
                (128, 128, 128)
            } else {
                (255, 255, 255)
            }
        });
        let mask = text_mask(&im, &Prep::default());
        let lines = segment_glyphs(&mask);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].glyphs.len(), 2);
        let smp = Sample { img: im.clone(), text: "IO".into(), read: None };
        let font = learn_font(&[smp], &Prep::default(), &[]).unwrap();
        assert_eq!(font.len(), 2);
        assert_eq!(font_read(&im, &Prep::default(), &font, &[]).unwrap(), "IO");
    }

    /// Preserved quirk (Python does the same): a pure two-tone image gets Otsu level 0, so
    /// `v < 0` marks nothing and crisp pixel text without anti-aliasing is not found.
    #[test]
    fn two_tone_image_keeps_the_text() {
        // sharp text: only black and white, no anti-aliasing (was an empty mask before the fix)
        let im = img(6, 6, |x, _| if x < 2 { (0, 0, 0) } else { (255, 255, 255) });
        assert_eq!(text_mask(&im, &Prep::default()).count(), 12);
        let flat = img(6, 6, |_, _| (130, 130, 130));
        assert_eq!(text_mask(&flat, &Prep::default()).count(), 0);
    }

    #[test]
    fn prepare_pads_and_enlarges() {
        let im = img(10, 10, |_, _| (255, 255, 255));
        let (px, w, h) = prepare_for_ocr(&im, &Prep::default());
        assert_eq!((w, h), (10 * 4 + 24, 10 * 4 + 24));
        assert_eq!(px.len(), w * h);
    }

    #[test]
    fn apply_drop_removes_words() {
        assert_eq!(apply_drop("HP 30 \u{2665}\nXP", &["\u{2665}".into(), "xp".into()]), "HP 30");
    }
}

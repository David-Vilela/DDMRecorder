//! Comparing and cutting texts read from the screen: folded comparison, "similar" matching,
//! Roman numerals, numbers, and the "Pick only" rule of a variable.
//!
//! Positions are counted in characters (`Vec<char>` indices), like Python string indices.

use std::collections::HashMap;
use std::hash::Hash;

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::i18n::{tr, trf};

pub const FUZZY_LEVELS: [f64; 4] = [0.0, 0.85, 0.75, 0.65];
pub const PICK_OPEN: &str = ";(;";
pub const PICK_CLOSE: &str = ";);";
pub const LINE_MARK: &str = ";/;";

/// For comparing: lower case, no accents and no spaces (the OCR sometimes splits letters).
pub fn fold_text(s: &str) -> String {
    s.nfkd().flat_map(char::to_lowercase).filter(|c| !is_combining_mark(*c) && !c.is_whitespace()).collect()
}

/// The letters OCR mixes up, all turned into one of them.
pub fn confuse(c: char) -> char {
    match c {
        '0' => 'o',
        '1' | 'i' | '|' | '!' => 'l',
        '5' | '$' => 's',
        '8' => 'b',
        _ => c,
    }
}

fn confused(s: &str) -> Vec<char> {
    s.chars().map(confuse).collect()
}

pub fn levenshtein<T: PartialEq>(a: &[T], b: &[T]) -> usize {
    let (a, b) = if a.len() < b.len() { (b, a) } else { (a, b) };
    if a == b {
        return 0;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = Vec::with_capacity(b.len() + 1);
        cur.push(i + 1);
        for (j, cb) in b.iter().enumerate() {
            let v = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + usize::from(ca != cb));
            cur.push(v);
        }
        prev = cur;
    }
    prev[b.len()]
}

fn similarity(a: &[char], b: &[char]) -> f64 {
    1.0 - levenshtein(a, b) as f64 / a.len().max(b.len()).max(1) as f64
}

/// 0 to 1: how alike the texts are (ignoring case, accents and spaces).
pub fn text_similarity(a: &str, b: &str) -> f64 {
    let (a, b): (Vec<char>, Vec<char>) = (fold_text(a).chars().collect(), fold_text(b).chars().collect());
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    similarity(&a, &b)
}

fn contains(hay: &[char], needle: &[char]) -> bool {
    needle.is_empty() || hay.windows(needle.len()).any(|w| w == needle)
}

fn find(hay: &[char], needle: &[char]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Does the wanted text appear in what was read? fuzzy 1–3 accepts similar (WA5TED = WASTED).
pub fn text_found(got: &str, want: &str, fuzzy: u8) -> bool {
    let g: Vec<char> = fold_text(got).chars().take(400).collect();
    let w: Vec<char> = fold_text(want).chars().collect();
    if w.is_empty() {
        return false;
    }
    if contains(&g, &w) {
        return true;
    }
    if fuzzy == 0 {
        return false;
    }
    let g2: Vec<char> = g.iter().copied().map(confuse).collect();
    let w2: Vec<char> = w.iter().copied().map(confuse).collect();
    if contains(&g2, &w2) {
        return true;
    }
    let thr = FUZZY_LEVELS[usize::from(fuzzy.min(3))];
    let n = w2.len();
    for len in [n.saturating_sub(1).max(1), n, n + 1] {
        for i in 0..g2.len().saturating_sub(len).saturating_add(1).max(1) {
            let seg = &g2[i.min(g2.len())..(i + len).min(g2.len())];
            if 1.0 - levenshtein(seg, &w2) as f64 / seg.len().max(n) as f64 >= thr {
                return true;
            }
        }
    }
    false
}

/// 'IV' -> 4; None if it isn't a Roman numeral. Upper case only (plus l | ! that OCR reads for I).
pub fn roman_value(tok: &str) -> Option<u32> {
    let t: String = tok
        .trim_matches(|c| ".,:;)(".contains(c))
        .chars()
        .map(|c| if matches!(c, 'l' | '|' | '!') { 'I' } else { c })
        .collect();
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"^M{0,3}(CM|CD|D?C{0,3})(XC|XL|L?X{0,3})(IX|IV|V?I{0,3})$").unwrap());
    if t.is_empty() || !re.is_match(&t) {
        return None;
    }
    let val = |c: char| match c {
        'I' => 1,
        'V' => 5,
        'X' => 10,
        'L' => 50,
        'C' => 100,
        'D' => 500,
        _ => 1000,
    };
    let chars: Vec<char> = t.chars().collect();
    let mut total: i64 = 0;
    for (i, &c) in chars.iter().enumerate() {
        let v = val(c);
        if chars.get(i + 1).is_some_and(|&n| val(n) > v) { total -= v } else { total += v }
    }
    Some(total as u32)
}

/// Swaps every word that is a Roman numeral for the number: "Protocol II" -> "Protocol 2".
pub fn romans_to_numbers(text: &str) -> String {
    text.split(' ')
        .map(|tok| match roman_value(tok) {
            Some(v) if v != 0 => v.to_string(),
            _ => tok.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Where `key` is inside `text`: (start, end) in the original text, or None. Ignores case, accents,
/// spaces and punctuation; accepts a similar reading (Protoco1 = Protocol).
pub fn find_fuzzy(text: &[char], key: &str) -> Option<(usize, usize)> {
    let mut core = String::new();
    let mut pos = Vec::new();
    for (i, &ch) in text.iter().enumerate() {
        let f = fold_text(&ch.to_string());
        if !f.is_empty() && f.chars().all(char::is_alphanumeric) {
            core.extend(f.chars().map(confuse));
            pos.push(i);
        }
    }
    let want: Vec<char> = fold_text(key).chars().filter(|c| c.is_alphanumeric()).map(confuse).collect();
    let key_t = key.trim();
    if want.is_empty() && !key_t.is_empty() {
        // only punctuation (e.g. "/"): look for it as it is
        let k: Vec<char> = key_t.chars().collect();
        return find(text, &k).map(|i| (i, i + k.len()));
    }
    let g: Vec<char> = core.chars().collect();
    if want.is_empty() || g.is_empty() {
        return None;
    }
    if let Some(k) = find(&g, &want) {
        return Some((*pos.get(k)?, *pos.get(k + want.len() - 1)? + 1));
    }
    if want.len() < 4 {
        return None;
    }
    let n = want.len();
    let (mut best, mut k, mut kl) = (0.75, None, 0);
    for len in [n, n - 1, n + 1] {
        for i in 0..g.len().saturating_sub(len).saturating_add(1).max(1) {
            let seg = &g[i.min(g.len())..(i + len).min(g.len())];
            let sc = 1.0 - levenshtein(seg, &want) as f64 / seg.len().max(n) as f64;
            if sc > best {
                (best, k, kl) = (sc, Some(i), len);
            }
        }
    }
    let k = k?;
    Some((*pos.get(k)?, *pos.get((k + kl).min(pos.len()) - 1)? + 1))
}

/// Where the part that "Pick only" keeps is: (start, end) in text, or None when the guide wasn't found.
/// Empty pattern = everything. With *: the * is what stays. "Gold: *" = what comes after Gold: (to the
/// end of the line); "Reward: * gold" = between the two; "* gold" = what comes before gold (from the
/// start of the line). Without *: the whole line that has that text.
pub fn pick_span(text: &[char], pattern: &str) -> Option<(usize, usize)> {
    let pattern = pattern.trim();
    if pattern.is_empty() || pattern == "*" {
        return Some((0, text.len()));
    }
    let (pre, suf, star) = match pattern.split_once('*') {
        Some((p, s)) => (p.trim(), s.trim(), true),
        None => (pattern, "", false),
    };
    let line_bounds = |a: usize, b: usize| {
        let ls = text[..a].iter().rposition(|&c| c == '\n').map_or(0, |i| i + 1);
        let le = text[b..].iter().position(|&c| c == '\n').map_or(text.len(), |i| b + i);
        (ls, le)
    };
    if !star {
        let (a, b) = find_fuzzy(text, pre)?;
        return Some(line_bounds(a, b));
    }
    if !pre.is_empty() {
        let (_, mut start) = find_fuzzy(text, pre)?;
        let (_, mut end) = line_bounds(start, start);
        if !suf.is_empty()
            && let Some((a, _)) = find_fuzzy(&text[start..end], suf) {
                end = start + a;
            }
        while start < end && " \t:=".contains(text[start]) {
            start += 1;
        }
        while end > start && text[end - 1].is_whitespace() {
            end -= 1;
        }
        return Some((start, end));
    }
    let (a, b) = find_fuzzy(text, suf)?;
    let (start, mut end) = (line_bounds(a, b).0, a);
    while end > start && text[end - 1].is_whitespace() {
        end -= 1;
    }
    Some((start, end))
}

fn squash(chars: &[char]) -> String {
    chars.iter().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Only the part of the text read that goes into the variable (see [`pick_span`]). roman: I, II, IV...
/// become 1, 2, 4. None when the guide isn't found.
pub fn pick_text(text: &str, pattern: &str, roman: bool) -> Option<String> {
    let t: Vec<char> = text.chars().filter(|&c| c != '\r').collect();
    let (a, b) = pick_span(&t, pattern)?;
    let out = squash(&t[a..b]);
    Some(if roman { romans_to_numbers(&out) } else { out })
}

/// The "Pick only" rule in words.
pub fn pick_summary(pattern: &str) -> String {
    let p = pattern.trim();
    if p.is_empty() || p == "*" {
        return tr("o texto todo");
    }
    match p.split_once('*') {
        None => trf("a linha que tem \"{a}\"", &[("a", p)]),
        Some((pre, suf)) => {
            let (pre, suf) = (pre.trim(), suf.trim());
            if !pre.is_empty() && !suf.is_empty() {
                trf("o que está entre \"{a}\" e \"{b}\"", &[("a", pre), ("b", suf)])
            } else if !pre.is_empty() {
                trf("o que vem depois de \"{a}\" (até o fim da linha)", &[("a", pre)])
            } else {
                trf("o que vem antes de \"{b}\" (desde o começo da linha)", &[("b", suf)])
            }
        }
    }
}

/// Text with line breaks -> one line, with ;/; where it breaks.
pub fn to_marked(text: &str) -> String {
    text.split('\n').map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(&format!(" {LINE_MARK} "))
}

fn split_lines(x: &str) -> Vec<&str> {
    x.split(LINE_MARK).flat_map(|p| p.split('\n')).collect()
}

/// ;/; (or Enter) -> line break.
pub fn from_marked(text: &str) -> String {
    split_lines(text)
        .into_iter()
        .filter(|p| !p.trim().is_empty())
        .map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Guide words (the nearest first): until a real word (3+ letters), at most 3.
fn guide_words(tokens: &[&str], extra: usize) -> Vec<String> {
    let mut n = 0;
    for (i, tok) in tokens.iter().take(3).enumerate() {
        n = i + 1;
        if tok.chars().filter(|c| c.is_alphabetic()).count() >= 3 {
            break;
        }
    }
    tokens[..tokens.len().min(n + extra)].iter().map(|s| (*s).to_string()).collect()
}

/// Wanted value marked ("Reward: ;(;350;); gold") -> "Pick only" rule ("Reward: * gold"). The words
/// next to the mark become the guide; with `read` (the text read), the guide grows until the rule
/// picks exactly what was marked. Ok("") = the whole text.
pub fn pick_from_marked(marked: &str, read: Option<&str>) -> Result<String, String> {
    let bad = || trf("Use um {a} antes e um {b} depois da parte que vai para a variável.", &[("a", PICK_OPEN), ("b", PICK_CLOSE)]);
    if marked.matches(PICK_OPEN).count() != 1 || marked.matches(PICK_CLOSE).count() != 1 {
        return Err(bad());
    }
    let (a, b) = (marked.find(PICK_OPEN).unwrap_or(0), marked.find(PICK_CLOSE).unwrap_or(0));
    if a > b {
        return Err(bad());
    }
    let before = &marked[..a];
    let inner_raw = &marked[a + PICK_OPEN.len()..b];
    let after = &marked[b + PICK_CLOSE.len()..];
    let inner = from_marked(inner_raw);
    if inner.is_empty() {
        return Err(tr("A parte marcada está vazia."));
    }
    let outside = !from_marked(before).is_empty() || !from_marked(after).is_empty();
    if inner.contains('\n') {
        return if outside { Err(tr("Marque uma parte de uma linha só (ou o texto todo).")) } else { Ok(String::new()) };
    }
    let before_lines = split_lines(before);
    let pre_toks: Vec<&str> =
        before_lines.last().copied().unwrap_or("").split_whitespace().filter(|t| !t.contains('*')).collect();
    let suf_toks: Vec<&str> = split_lines(after)[0].split_whitespace().filter(|t| !t.contains('*')).collect();
    if !outside {
        return Ok(String::new());
    }
    let mut cands: Vec<String> = Vec::new();
    for extra in 0..3 {
        let cand = if pre_toks.is_empty() && suf_toks.is_empty() {
            // the whole line was marked: guide = start of the line
            let toks: Vec<&str> = inner.split_whitespace().collect();
            guide_words(&toks, extra).join(" ")
        } else {
            let rev: Vec<&str> = pre_toks.iter().rev().copied().collect();
            let mut pre = guide_words(&rev, extra);
            pre.reverse();
            let suf = guide_words(&suf_toks, extra);
            format!("{} * {}", pre.join(" "), suf.join(" ")).trim().to_string()
        };
        if !cands.contains(&cand) {
            cands.push(cand);
        }
    }
    if let Some(read) = read {
        let want = inner.split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some(c) = cands.iter().find(|c| pick_text(read, c, false).as_deref() == Some(want.as_str())) {
            return Ok(c.clone());
        }
    }
    Ok(cands.swap_remove(0))
}

/// The text read with ;(; and ;); around what the rule picks (everything, if the rule finds nothing).
pub fn marked_from_pick(read: &str, pattern: &str) -> String {
    let t: Vec<char> = read.replace('\r', "").trim().chars().collect();
    let span = if pattern.is_empty() { None } else { pick_span(&t, pattern) };
    let (a, z) = span.unwrap_or((0, t.len()));
    let x: String = t[..a]
        .iter()
        .chain(std::iter::once(&'\x01'))
        .chain(&t[a..z])
        .chain(std::iter::once(&'\x02'))
        .chain(&t[z..])
        .collect();
    to_marked(&x).replace('\x01', PICK_OPEN).replace('\x02', PICK_CLOSE)
}

/// Swaps each word read for the most similar game word (when it is quite similar).
pub fn correct_words(text: &str, words: &[String]) -> String {
    if text.is_empty() || words.is_empty() {
        return text.to_string();
    }
    let vocab: Vec<(Vec<char>, &str)> = words
        .iter()
        .map(|w| (confused(&fold_text(w)), w.as_str()))
        .filter(|(f, _)| f.len() >= 3)
        .collect();
    if vocab.is_empty() {
        return text.to_string();
    }
    let fix = |tok: &str| -> String {
        let f = confused(&fold_text(tok));
        if f.len() < 3 {
            return tok.to_string();
        }
        let (mut best, mut word) = (0.0, tok);
        for (v, w) in &vocab {
            let sim = similarity(&f, v);
            if sim > best {
                (best, word) = (sim, w);
            }
        }
        if best >= 0.7 { word.to_string() } else { tok.to_string() }
    };
    // replace every run of non-space characters, keeping the spaces as they are
    let mut out = String::with_capacity(text.len());
    let mut tok = String::new();
    for c in text.chars() {
        if c.is_whitespace() {
            if !tok.is_empty() {
                out.push_str(&fix(&tok));
                tok.clear();
            }
            out.push(c);
        } else {
            tok.push(c);
        }
    }
    if !tok.is_empty() {
        out.push_str(&fix(&tok));
    }
    out
}

/// Number in the text (comma or dot decimal). first: the first number that appears (for texts read
/// from the screen, e.g. "HP 30/100" -> 30). None if there is none.
pub fn to_number(s: &str, first: bool) -> Option<f64> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static FULL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"[-+]?\d+(?:[.,]\d+)?").unwrap());
    let full = FULL.get_or_init(|| regex::Regex::new(r"^[-+]?\d+(?:[.,]\d+)?$").unwrap());
    let s = s.trim();
    let m = if full.is_match(s) { Some(s) } else if first { re.find(s).map(|m| m.as_str()) } else { None }?;
    m.replace(',', ".").parse().ok()
}

/// "3" for whole numbers, else the shortest form of the value rounded to 6 places.
pub fn format_number(v: f64) -> String {
    if v.is_finite() && v.fract() == 0.0 {
        format!("{}", v as i128)
    } else {
        format!("{}", (v * 1e6).round_ties_even() / 1e6)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    Equal,
    Replace,
    Delete,
    Insert,
}

/// difflib.SequenceMatcher(None, a, b, autojunk=False).get_opcodes(): (tag, i1, i2, j1, j2).
pub fn opcodes<T: Eq + Hash>(a: &[T], b: &[T]) -> Vec<(Tag, usize, usize, usize, usize)> {
    let mut b2j: HashMap<&T, Vec<usize>> = HashMap::new();
    for (j, x) in b.iter().enumerate() {
        b2j.entry(x).or_default().push(j);
    }
    let longest = |alo: usize, ahi: usize, blo: usize, bhi: usize| {
        let (mut bi, mut bj, mut bs) = (alo, blo, 0);
        let mut j2len: HashMap<usize, usize> = HashMap::new();
        for (i, ai) in a.iter().enumerate().take(ahi).skip(alo) {
            let mut next: HashMap<usize, usize> = HashMap::new();
            for &j in b2j.get(ai).map(Vec::as_slice).unwrap_or(&[]) {
                if j < blo {
                    continue;
                }
                if j >= bhi {
                    break;
                }
                let k = j.checked_sub(1).and_then(|p| j2len.get(&p)).copied().unwrap_or(0) + 1;
                next.insert(j, k);
                if k > bs {
                    (bi, bj, bs) = (i + 1 - k, j + 1 - k, k);
                }
            }
            j2len = next;
        }
        (bi, bj, bs)
    };
    let mut queue = vec![(0, a.len(), 0, b.len())];
    let mut blocks = Vec::new();
    while let Some((alo, ahi, blo, bhi)) = queue.pop() {
        let (i, j, k) = longest(alo, ahi, blo, bhi);
        if k > 0 {
            blocks.push((i, j, k));
            if alo < i && blo < j {
                queue.push((alo, i, blo, j));
            }
            if i + k < ahi && j + k < bhi {
                queue.push((i + k, ahi, j + k, bhi));
            }
        }
    }
    blocks.sort_unstable();
    let mut merged: Vec<(usize, usize, usize)> = Vec::new();
    let (mut i1, mut j1, mut k1) = (0, 0, 0);
    for (i2, j2, k2) in blocks {
        if i1 + k1 == i2 && j1 + k1 == j2 {
            k1 += k2;
        } else {
            if k1 > 0 {
                merged.push((i1, j1, k1));
            }
            (i1, j1, k1) = (i2, j2, k2);
        }
    }
    if k1 > 0 {
        merged.push((i1, j1, k1));
    }
    merged.push((a.len(), b.len(), 0));
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    for (ai, bj, size) in merged {
        let tag = if i < ai && j < bj {
            Some(Tag::Replace)
        } else if i < ai {
            Some(Tag::Delete)
        } else if j < bj {
            Some(Tag::Insert)
        } else {
            None
        };
        if let Some(t) = tag {
            out.push((t, i, ai, j, bj));
        }
        (i, j) = (ai + size, bj + size);
        if size > 0 {
            out.push((Tag::Equal, ai, i, bj, j));
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunKind {
    Same,
    Deleted,
    Inserted,
}

/// [(piece, kind)] letter by letter: same, deleted, or new/corrected.
pub fn diff_runs(a: &str, b: &str) -> Vec<(String, RunKind)> {
    let (ac, bc): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut out = Vec::new();
    for (tag, i1, i2, j1, j2) in opcodes(&ac, &bc) {
        if tag == Tag::Equal {
            out.push((ac[i1..i2].iter().collect(), RunKind::Same));
        } else {
            if i2 > i1 {
                out.push((ac[i1..i2].iter().collect(), RunKind::Deleted));
            }
            if j2 > j1 {
                out.push((bc[j1..j2].iter().collect(), RunKind::Inserted));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_and_similarity() {
        assert_eq!(fold_text("Ação  Já"), "acaoja");
        assert_eq!(text_similarity("abc", "abc"), 1.0);
        assert!((text_similarity("abcd", "abce") - 0.75).abs() < 1e-9);
    }

    #[test]
    fn text_found_exact_and_fuzzy() {
        assert!(text_found("YOU ARE WASTED", "wasted", 0));
        assert!(!text_found("WA5TED", "wasted", 0));
        assert!(text_found("WA5TED", "wasted", 1));
        assert!(text_found("Level Compleet", "complete", 2));
        assert!(!text_found("anything", "", 3));
    }

    #[test]
    fn roman_numbers() {
        assert_eq!(roman_value("IV"), Some(4));
        assert_eq!(roman_value("XIV."), Some(14));
        assert_eq!(roman_value("Il"), Some(2));
        assert_eq!(roman_value("iv"), None);
        assert_eq!(romans_to_numbers("Protocol II"), "Protocol 2");
    }

    #[test]
    fn pick_rules() {
        let t = "Reward: 350 gold\nHP 30/100";
        assert_eq!(pick_text(t, "", false).unwrap(), "Reward: 350 gold HP 30/100");
        assert_eq!(pick_text(t, "Reward: *", false).unwrap(), "350 gold");
        assert_eq!(pick_text(t, "Reward: * gold", false).unwrap(), "350");
        assert_eq!(pick_text(t, "* gold", false).unwrap(), "Reward: 350");
        assert_eq!(pick_text(t, "HP", false).unwrap(), "HP 30/100");
        assert_eq!(pick_text(t, "Protoco1 *", false), None);
        assert_eq!(pick_text("Protocol II", "Protoco1 *", true).unwrap(), "2");
    }

    #[test]
    fn marked_round_trip() {
        let read = "Reward: 350 gold";
        let rule = pick_from_marked("Reward: ;(;350;); gold", Some(read)).unwrap();
        assert_eq!(rule, "Reward: * gold");
        assert_eq!(marked_from_pick(read, &rule), "Reward: ;(;350;); gold");
        assert!(pick_from_marked("no marks", None).is_err());
        assert_eq!(pick_from_marked(";(;all;);", None).unwrap(), "");
        assert_eq!(to_marked("a\n\n b "), "a ;/; b");
        assert_eq!(from_marked("a ;/;  b  c"), "a\nb c");
    }

    #[test]
    fn numbers() {
        assert_eq!(to_number("3,5", false), Some(3.5));
        assert_eq!(to_number("HP 30/100", false), None);
        assert_eq!(to_number("HP 30/100", true), Some(30.0));
        assert_eq!(format_number(3.0), "3");
        assert_eq!(format_number(2.75), "2.75");
    }

    #[test]
    fn correct_words_uses_vocab() {
        let words = vec!["Protocol".to_string()];
        assert_eq!(correct_words("Protoco1  II", &words), "Protocol  II");
    }

    #[test]
    fn opcodes_like_difflib() {
        let a: Vec<char> = "abxcd".chars().collect();
        let b: Vec<char> = "abcd".chars().collect();
        assert_eq!(opcodes(&a, &b), vec![(Tag::Equal, 0, 2, 0, 2), (Tag::Delete, 2, 3, 2, 2), (Tag::Equal, 3, 5, 2, 4)]);
        assert_eq!(diff_runs("ab", "ac"), vec![
            ("a".to_string(), RunKind::Same),
            ("b".to_string(), RunKind::Deleted),
            ("c".to_string(), RunKind::Inserted)
        ]);
    }
}

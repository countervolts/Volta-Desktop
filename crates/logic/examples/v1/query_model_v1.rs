//! A tiny purpose-built language model for the quick-search bar (about 400 KB, pure Rust,
//! no runtime and no network). It tags every word of a typed query with a role: kind of
//! item, sort order, year, decade, filler, or part of what is being searched for. Those
//! roles are assembled into a [`QueryPlan`] like "albums, longest, from 1990-1999".
//!
//! The weights are trained by `tools/query-model/train.py`, which generates its own data;
//! no phrase list ships in the app. The hashing and tokenising here must match that
//! script exactly (a golden test checks it).

use std::sync::OnceLock;

use crate::quick_search::{ItemKind, Order};

const MODEL: &[u8] = include_bytes!("query_model_v1.bin");

pub const YEAR_MIN: i32 = 0;
pub const YEAR_MAX: i32 = 9999;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    Content,
    Filler,
    Songs,
    Albums,
    Longest,
    Shortest,
    MostPlayed,
    Newest,
    Oldest,
    Num,
    Before,
    After,
    Since,
    Until,
    /// A decade spoken as a word; the value is the first year.
    Decade(i32),
}

fn tag_of(class: usize) -> Tag {
    match class {
        0 => Tag::Content,
        1 => Tag::Filler,
        2 => Tag::Songs,
        3 => Tag::Albums,
        4 => Tag::Longest,
        5 => Tag::Shortest,
        6 => Tag::MostPlayed,
        7 => Tag::Newest,
        8 => Tag::Oldest,
        9 => Tag::Num,
        10 => Tag::Before,
        11 => Tag::After,
        12 => Tag::Since,
        13 => Tag::Until,
        n => Tag::Decade(1920 + 10 * (n as i32 - 14)),
    }
}

/// What the user is asking for, beyond a plain text search.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryPlan {
    pub kind: ItemKind,
    pub order: Option<Order>,
    /// Inclusive year range; open ends are [`YEAR_MIN`] / [`YEAR_MAX`].
    pub years: Option<(i32, i32)>,
    /// Whatever is left over: an artist, album or title to narrow by.
    pub text: String,
}

struct Model {
    buckets: usize,
    classes: usize,
    scale: Vec<f32>,
    bias: Vec<f32>,
    weights: &'static [u8],
}

fn model() -> &'static Model {
    static M: OnceLock<Model> = OnceLock::new();
    M.get_or_init(|| {
        assert_eq!(&MODEL[..4], b"VQM1", "bad query model");
        let u32_at = |o: usize| u32::from_le_bytes(MODEL[o..o + 4].try_into().unwrap());
        let f32s = |o: usize, n: usize| -> Vec<f32> {
            (0..n).map(|i| f32::from_le_bytes(MODEL[o + 4 * i..o + 4 * i + 4].try_into().unwrap())).collect()
        };
        let (buckets, classes) = (u32_at(4) as usize, u32_at(8) as usize);
        let scale = f32s(12, classes);
        let bias = f32s(12 + 4 * classes, classes);
        Model { buckets, classes, scale, bias, weights: &MODEL[12 + 8 * classes..] }
    })
}

pub fn tokenize(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut flush = |cur: &mut String| {
        if cur.is_empty() {
            return;
        }
        let mut t = cur.trim_end_matches('\'').to_string();
        if t.starts_with('\'') && !t.chars().nth(1).is_some_and(|c| c.is_ascii_digit()) {
            t = t.trim_start_matches('\'').to_string();
        }
        if !t.is_empty() {
            out.push(t);
        }
        cur.clear();
    };
    for ch in text.to_lowercase().chars() {
        if ch.is_alphanumeric() || ch == '\'' || ch == '’' {
            cur.push(if ch == '’' { '\'' } else { ch });
        } else {
            flush(&mut cur);
        }
    }
    flush(&mut cur);
    out
}

fn fnv(s: &str) -> u32 {
    s.bytes().fold(0x811C_9DC5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193))
}

fn shape(t: &str) -> String {
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    if digits(t) {
        return format!("d{}", t.chars().count());
    }
    let stripped = t.trim_start_matches('\'');
    let r = stripped.strip_suffix("'s").or_else(|| stripped.strip_suffix('s')).unwrap_or(stripped);
    if digits(r) && r != stripped {
        return format!("d{}s", r.chars().count());
    }
    if t.starts_with('\'') && digits(r) {
        return format!("q{}", r.chars().count());
    }
    "a".to_string()
}

fn features(toks: &[String], i: usize, buckets: usize, out: &mut Vec<usize>) {
    out.clear();
    let t = toks[i].as_str();
    let at = |k: isize| -> &str {
        if k < 0 {
            "<s>"
        } else {
            toks.get(k as usize).map_or("</s>", String::as_str)
        }
    };
    let i = i as isize;
    let (p1, p2, n1, n2) = (at(i - 1), at(i - 2), at(i + 1), at(i + 2));
    let mut push = |s: String| out.push(fnv(&s) as usize % buckets);
    push("b".into());
    push(format!("w:{t}"));
    push(format!("p:{p1}"));
    push(format!("n:{n1}"));
    push(format!("pp:{p2}"));
    push(format!("nn:{n2}"));
    push(format!("pw:{p1}|{t}"));
    push(format!("wn:{t}|{n1}"));
    push(format!("sh:{}", shape(t)));
    push(if p1.starts_with('<') { "psh:<".into() } else { format!("psh:{}", shape(p1)) });
    push(if n1.starts_with('<') { "nsh:<".into() } else { format!("nsh:{}", shape(n1)) });
    let pos = if toks.len() == 1 {
        "only"
    } else if i == 0 {
        "first"
    } else if i as usize == toks.len() - 1 {
        "last"
    } else {
        "mid"
    };
    push(format!("pos:{pos}"));
    let padded: Vec<char> = std::iter::once('<').chain(t.chars()).chain(std::iter::once('>')).collect();
    for n in 2..=5usize {
        if padded.len() >= n {
            for k in 0..=padded.len() - n {
                push(format!("c{n}:{}", padded[k..k + n].iter().collect::<String>()));
            }
        }
    }
}

/// The role of every word.
pub fn tag(tokens: &[String]) -> Vec<Tag> {
    let m = model();
    let mut idx = Vec::with_capacity(64);
    (0..tokens.len())
        .map(|i| {
            features(tokens, i, m.buckets, &mut idx);
            let mut best = (0usize, f32::NEG_INFINITY);
            for c in 0..m.classes {
                let sum: i32 = idx.iter().map(|&f| m.weights[f * m.classes + c] as i8 as i32).sum();
                let z = sum as f32 * m.scale[c] + m.bias[c];
                if z > best.1 {
                    best = (c, z);
                }
            }
            tag_of(best.0)
        })
        .collect()
}

fn parse_num(tok: &str) -> Option<(i32, i32)> {
    let quoted = tok.starts_with('\'');
    let mut t = tok.trim_start_matches('\'');
    let mut decade = false;
    if let Some(r) = t.strip_suffix("'s") {
        t = r;
        decade = true;
    } else if let Some(r) = t.strip_suffix('s').filter(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_digit())) {
        t = r;
        decade = true;
    }
    if t.is_empty() || !t.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let n: i32 = t.parse().ok()?;
    match (t.len(), decade) {
        (4, false) if (1900..=2100).contains(&n) => Some((n, n)),
        (4, true) if (1900..=2100).contains(&n) && n % 10 == 0 => Some((n, n + 9)),
        (2, true) if n % 10 == 0 => {
            let y = if n >= 30 { 1900 + n } else { 2000 + n };
            Some((y, y + 9))
        }
        (2, false) if quoted => {
            let y = if n >= 30 { 1900 + n } else { 2000 + n };
            Some((y, y))
        }
        _ => None,
    }
}

/// Turns word roles into a plan. A plan needs a kind of item plus a sort order or a year
/// range; anything less ("the longest day", "1999", "radiohead") is an ordinary search.
pub fn assemble(tokens: &[String], tags: &[Tag]) -> Option<QueryPlan> {
    let (mut kind, mut order) = (None, None);
    let mut specs: Vec<((i32, i32), Option<Tag>)> = Vec::new();
    let mut text: Vec<&str> = Vec::new();
    let mut pending: Option<Tag> = None;
    for (tok, tag) in tokens.iter().zip(tags) {
        match *tag {
            Tag::Songs if kind.is_none() => kind = Some(ItemKind::Songs),
            Tag::Albums if kind.is_none() => kind = Some(ItemKind::Albums),
            Tag::Longest if order.is_none() => order = Some(Order::Longest),
            Tag::Shortest if order.is_none() => order = Some(Order::Shortest),
            Tag::MostPlayed if order.is_none() => order = Some(Order::MostPlayed),
            Tag::Newest if order.is_none() => order = Some(Order::Newest),
            Tag::Oldest if order.is_none() => order = Some(Order::Oldest),
            Tag::Before | Tag::After | Tag::Since | Tag::Until => pending = Some(*tag),
            Tag::Decade(y) => specs.push(((y, y + 9), pending.take())),
            Tag::Num => match parse_num(tok) {
                Some(range) => specs.push((range, pending.take())),
                None => text.push(tok),
            },
            Tag::Content => text.push(tok),
            _ => {}
        }
    }
    let years = match specs.as_slice() {
        [] => None,
        [first, _, ..] if first.1.is_none() => {
            Some((specs.iter().map(|s| s.0.0).min()?, specs.iter().map(|s| s.0.1).max()?))
        }
        [((lo, hi), modifier), ..] => Some(match modifier {
            None => (*lo, *hi),
            Some(Tag::Before) => (YEAR_MIN, lo - 1),
            Some(Tag::Until) => (YEAR_MIN, *hi),
            Some(Tag::After) => (hi + 1, YEAR_MAX),
            _ => (*lo, YEAR_MAX),
        }),
    };
    if order.is_none() && years.is_none() {
        return None;
    }
    Some(QueryPlan { kind: kind?, order, years, text: text.join(" ") })
}

/// Reads a typed query; `None` means "just search for the text".
pub fn plan(query: &str) -> Option<QueryPlan> {
    let tokens = tokenize(query);
    if tokens.is_empty() || tokens.len() > 14 {
        return None;
    }
    let tags = tag(&tokens);
    assemble(&tokens, &tags)
}



//! A tiny purpose-built language model for the quick-search bar (about 1 MB, pure Rust,
//! no runtime and no network). It tags every word of a typed query with a role: kind of
//! item, sort order, year, decade, duration, filter, filler, or part of what is being
//! searched for. Those roles are assembled into a [`QueryPlan`] like "albums, longest,
//! from 1990-1999, over 5 minutes".
//!
//! Two stages: the first labels each word from the word itself, its character n-grams and
//! its neighbours; the second re-labels with the first stage's guesses for the neighbours
//! and a summary of the whole query (so "new" in "new order" and "new albums" can differ).
//! It was trained on six languages (en, es, fr, de, pt, it).
//!
//! The weights come from `tools/query-model/train.py`, which generates its own data; no
//! phrase list ships in the app. Hashing and tokenising here must match that script exactly
//! (a golden test checks it).

use std::sync::OnceLock;

use crate::quick_search::{ItemKind, Order};

const MODEL: &[u8] = include_bytes!("../assets/query_model.bin");

pub const YEAR_MIN: i32 = 0;
pub const YEAR_MAX: i32 = 9999;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    Content,
    Filler,
    Songs,
    Albums,
    Artists,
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
    Favorite,
    Unplayed,
    Quantity,
    More,
    Less,
    UnitMin,
    UnitSec,
    UnitHour,
    ThisYear,
    LastYear,
    /// A decade spoken as a word; the value is the first year.
    Decade(i32),
}

fn tag_of(class: usize) -> Tag {
    match class {
        0 => Tag::Content,
        1 => Tag::Filler,
        2 => Tag::Songs,
        3 => Tag::Albums,
        4 => Tag::Artists,
        5 => Tag::Longest,
        6 => Tag::Shortest,
        7 => Tag::MostPlayed,
        8 => Tag::Newest,
        9 => Tag::Oldest,
        10 => Tag::Num,
        11 => Tag::Before,
        12 => Tag::After,
        13 => Tag::Since,
        14 => Tag::Until,
        15 => Tag::Favorite,
        16 => Tag::Unplayed,
        17 => Tag::Quantity,
        18 => Tag::More,
        19 => Tag::Less,
        20 => Tag::UnitMin,
        21 => Tag::UnitSec,
        22 => Tag::UnitHour,
        23 => Tag::ThisYear,
        24 => Tag::LastYear,
        n => Tag::Decade(1920 + 10 * (n as i32 - 25)),
    }
}

/// What the user is asking for, beyond a plain text search.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryPlan {
    pub kind: ItemKind,
    pub order: Option<Order>,
    /// Inclusive year range; open ends are [`YEAR_MIN`] / [`YEAR_MAX`].
    pub years: Option<(i32, i32)>,
    /// Whatever is left over: an artist, album, title or genre to narrow by.
    pub text: String,
    pub favorite: bool,
    pub unplayed: bool,
    pub min_secs: Option<f64>,
    pub max_secs: Option<f64>,
    /// "top 10": how many to keep.
    pub limit: Option<usize>,
}

struct Stage {
    scale: Vec<f32>,
    bias: Vec<f32>,
    weights: &'static [u8],
}

struct Model {
    buckets: usize,
    classes: usize,
    s1: Stage,
    s2: Stage,
}

fn model() -> &'static Model {
    static M: OnceLock<Model> = OnceLock::new();
    M.get_or_init(|| {
        assert_eq!(&MODEL[..4], b"VQM2", "bad query model");
        let u32_at = |o: usize| u32::from_le_bytes(MODEL[o..o + 4].try_into().unwrap());
        let (buckets, classes) = (u32_at(4) as usize, u32_at(8) as usize);
        let f32s = |o: usize, n: usize| -> Vec<f32> { (0..n).map(|i| f32::from_le_bytes(MODEL[o + 4 * i..o + 4 * i + 4].try_into().unwrap())).collect() };
        let stage = |o: usize| {
            let scale = f32s(o, classes);
            let bias = f32s(o + 4 * classes, classes);
            let start = o + 8 * classes;
            (Stage { scale, bias, weights: &MODEL[start..start + buckets * classes] }, start + buckets * classes)
        };
        let (s1, end) = stage(12);
        let (s2, _) = stage(end);
        Model { buckets, classes, s1, s2 }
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

fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

fn shape(t: &str) -> String {
    if all_digits(t) {
        return format!("d{}", t.chars().count());
    }
    let stripped = t.trim_start_matches('\'');
    let r = stripped.strip_suffix("'s").or_else(|| stripped.strip_suffix('s')).unwrap_or(stripped);
    if all_digits(r) && r != stripped {
        return format!("d{}s", r.chars().count());
    }
    if t.starts_with('\'') && all_digits(r) {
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

/// Stage-1 labels of the neighbours plus a summary of what the whole query contains.
fn stage2_features(first: &[usize], i: usize, buckets: usize, out: &mut Vec<usize>) {
    let g = |k: isize| -> String {
        if k < 0 {
            "<s>".into()
        } else {
            first.get(k as usize).map_or("</s>".to_string(), |c| c.to_string())
        }
    };
    let has = |set: &dyn Fn(usize) -> bool| if first.iter().any(|&c| set(c)) { '1' } else { '0' };
    let flags: String = [
        has(&|c| (2..=4).contains(&c)),
        has(&|c| (5..=9).contains(&c)),
        has(&|c| c == 10 || c == 23 || c == 24 || c >= 25),
        has(&|c| (18..=22).contains(&c)),
        has(&|c| c == 17),
        has(&|c| c == 15 || c == 16),
    ]
    .iter()
    .collect();
    let i = i as isize;
    let (here, prev, next) = (g(i), g(i - 1), g(i + 1));
    let mut push = |s: String| out.push(fnv(&s) as usize % buckets);
    push(format!("s:{here}"));
    push(format!("sp:{prev}"));
    push(format!("sn:{next}"));
    push(format!("spp:{}", g(i - 2)));
    push(format!("snn:{}", g(i + 2)));
    push(format!("gf:{flags}"));
    push(format!("gs:{here}|{flags}"));
    push(format!("gp:{prev}|{here}|{next}"));
}

fn best_class(stage: &Stage, idx: &[usize], classes: usize) -> usize {
    let mut best = (0usize, f32::NEG_INFINITY);
    for c in 0..classes {
        let sum: i32 = idx.iter().map(|&f| stage.weights[f * classes + c] as i8 as i32).sum();
        let z = sum as f32 * stage.scale[c] + stage.bias[c];
        if z > best.1 {
            best = (c, z);
        }
    }
    best.0
}

/// The role of every word.
pub fn tag(tokens: &[String]) -> Vec<Tag> {
    let m = model();
    let mut idx = Vec::with_capacity(96);
    let base: Vec<Vec<usize>> = (0..tokens.len())
        .map(|i| {
            features(tokens, i, m.buckets, &mut idx);
            idx.clone()
        })
        .collect();
    let first: Vec<usize> = base.iter().map(|f| best_class(&m.s1, f, m.classes)).collect();
    (0..tokens.len())
        .map(|i| {
            idx.clear();
            idx.extend_from_slice(&base[i]);
            stage2_features(&first, i, m.buckets, &mut idx);
            tag_of(best_class(&m.s2, &idx, m.classes))
        })
        .collect()
}

fn parse_num(tok: &str) -> Option<(i32, i32)> {
    let quoted = tok.starts_with('\'');
    let mut t = tok.trim_start_matches('\'');
    let mut decade = false;
    for suffix in ["'s", "ern", "er", "s"] {
        if let Some(r) = t.strip_suffix(suffix).filter(|r| all_digits(r)) {
            t = r;
            decade = true;
            break;
        }
    }
    if !all_digits(t) {
        return None;
    }
    let n: i32 = t.parse().ok()?;
    let len = t.chars().count();
    if len == 4 && (1900..=2100).contains(&n) {
        return if decade { (n % 10 == 0).then_some((n, n + 9)) } else { Some((n, n)) };
    }
    if len == 2 && n % 10 == 0 {
        let y = if n >= 30 { 1900 + n } else { 2000 + n };
        return Some((y, y + 9));
    }
    if len == 2 && quoted && !decade {
        let y = if n >= 30 { 1900 + n } else { 2000 + n };
        return Some((y, y));
    }
    None
}

/// "5" -> (5, no unit); "5min" -> (5, 60 seconds).
fn parse_quantity(tok: &str) -> Option<(i64, Option<i64>)> {
    for (suffix, mult) in [("min", 60), ("sec", 1), ("hr", 3600), ("h", 3600), ("m", 60), ("s", 1)] {
        if let Some(r) = tok.strip_suffix(suffix).filter(|r| all_digits(r)) {
            return Some((r.parse().ok()?, Some(mult)));
        }
    }
    (all_digits(tok) && tok.len() <= 5).then(|| (tok.parse().ok(), None)).and_then(|(v, u)| v.map(|v| (v, u)))
}

/// Turns word roles into a plan. A plan needs a kind of item plus a sort order, year range
/// or filter; anything less ("the longest day", "1999", "radiohead") is an ordinary search.
/// A bare "favorites" or "never played" means songs.
pub fn assemble(tokens: &[String], tags: &[Tag], now: i32) -> Option<QueryPlan> {
    let (mut kind, mut order) = (None, None);
    let (mut favorite, mut unplayed) = (false, false);
    let mut specs: Vec<((i32, i32), Option<Tag>)> = Vec::new();
    let mut text: Vec<&str> = Vec::new();
    let (mut year_mod, mut dur_mod): (Option<Tag>, Option<Tag>) = (None, None);
    let (mut limit, mut dmin, mut dmax): (Option<usize>, Option<f64>, Option<f64>) = (None, None, None);
    let mut skip = false;
    for (i, (tok, tag)) in tokens.iter().zip(tags).enumerate() {
        if skip {
            skip = false;
            continue;
        }
        match *tag {
            Tag::Songs if kind.is_none() => kind = Some(ItemKind::Songs),
            Tag::Albums if kind.is_none() => kind = Some(ItemKind::Albums),
            Tag::Artists if kind.is_none() => kind = Some(ItemKind::Artists),
            Tag::Longest if order.is_none() => order = Some(Order::Longest),
            Tag::Shortest if order.is_none() => order = Some(Order::Shortest),
            Tag::MostPlayed if order.is_none() => order = Some(Order::MostPlayed),
            Tag::Newest if order.is_none() => order = Some(Order::Newest),
            Tag::Oldest if order.is_none() => order = Some(Order::Oldest),
            Tag::Favorite => favorite = true,
            Tag::Unplayed => unplayed = true,
            Tag::Before | Tag::After | Tag::Since | Tag::Until => year_mod = Some(*tag),
            Tag::More | Tag::Less => dur_mod = Some(*tag),
            Tag::Decade(y) => specs.push(((y, y + 9), year_mod.take())),
            Tag::Num => match parse_num(tok) {
                Some(range) => specs.push((range, year_mod.take())),
                None => text.push(tok),
            },
            Tag::ThisYear | Tag::LastYear => {
                if i == 0 || tags[i - 1] != *tag {
                    let y = if *tag == Tag::ThisYear { now } else { now - 1 };
                    specs.push(((y, y), year_mod.take()));
                }
            }
            Tag::Quantity => {
                let Some((value, mut unit)) = parse_quantity(tok) else {
                    text.push(tok);
                    continue;
                };
                if unit.is_none() {
                    unit = match tags.get(i + 1) {
                        Some(Tag::UnitMin) => Some(60),
                        Some(Tag::UnitSec) => Some(1),
                        Some(Tag::UnitHour) => Some(3600),
                        _ => None,
                    };
                    skip = unit.is_some();
                }
                match unit {
                    Some(unit) => {
                        let secs = (value * unit) as f64;
                        match dur_mod {
                            Some(Tag::More) => dmin = Some(secs),
                            Some(Tag::Less) => dmax = Some(secs),
                            _ => {
                                dmin = Some((secs * 0.85 * 10.0).round() / 10.0);
                                dmax = Some((secs * 1.15 * 10.0).round() / 10.0);
                            }
                        }
                    }
                    None => limit = (value > 0).then(|| value.min(500) as usize),
                }
                dur_mod = None;
            }
            Tag::Content => text.push(tok),
            _ => {}
        }
    }
    let years = match specs.as_slice() {
        [] => None,
        [first, _, ..] if first.1.is_none() => Some((specs.iter().map(|s| s.0.0).min()?, specs.iter().map(|s| s.0.1).max()?)),
        [((lo, hi), modifier), ..] => Some(match modifier {
            None => (*lo, *hi),
            Some(Tag::Before) => (YEAR_MIN, lo - 1),
            Some(Tag::Until) => (YEAR_MIN, *hi),
            Some(Tag::After) => (hi + 1, YEAR_MAX),
            _ => (*lo, YEAR_MAX),
        }),
    };
    let active = order.is_some() || years.is_some() || favorite || unplayed || dmin.is_some() || dmax.is_some();
    let kind = match kind {
        Some(kind) if active => kind,
        None if (favorite || unplayed) && text.is_empty() => ItemKind::Songs,
        _ => return None,
    };
    Some(QueryPlan { kind, order, years, text: text.join(" "), favorite, unplayed, min_secs: dmin, max_secs: dmax, limit })
}

/// Reads a typed query; `None` means "just search for the text".
pub fn plan(query: &str) -> Option<QueryPlan> {
    use chrono::Datelike;
    plan_at(query, chrono::Local::now().year())
}

pub fn plan_at(query: &str, now: i32) -> Option<QueryPlan> {
    let tokens = tokenize(query);
    if tokens.is_empty() || tokens.len() > 16 {
        return None;
    }
    let tags = tag(&tokens);
    assemble(&tokens, &tags, now)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order_name(o: Option<Order>) -> &'static str {
        match o {
            None => "",
            Some(Order::Longest) => "longest",
            Some(Order::Shortest) => "shortest",
            Some(Order::MostPlayed) => "mostplayed",
            Some(Order::Newest) => "newest",
            Some(Order::Oldest) => "oldest",
        }
    }

    #[test]
    fn matches_the_trainer_on_its_golden_queries() {
        let golden: serde_json::Value = serde_json::from_str(include_str!("../assets/query_model_golden.json")).unwrap();
        let cases = golden.as_array().unwrap();
        assert!(cases.len() > 100);
        for case in cases {
            let query = case["query"].as_str().unwrap();
            let want = &case["plan"];
            match (plan_at(query, 2026), want.is_null()) {
                (None, true) => {}
                (Some(p), false) => {
                    let kind = match p.kind {
                        ItemKind::Songs => "songs",
                        ItemKind::Albums => "albums",
                        ItemKind::Artists => "artists",
                    };
                    assert_eq!(kind, want["kind"], "{query}");
                    assert_eq!(order_name(p.order), want["order"].as_str().unwrap_or(""), "{query}");
                    let years = p.years.map(|(a, b)| serde_json::json!([a, b])).unwrap_or(serde_json::Value::Null);
                    assert_eq!(years, want["years"], "{query}");
                    assert_eq!(p.text, want["text"].as_str().unwrap(), "{query}");
                    assert_eq!(p.favorite, want["fav"].as_bool().unwrap(), "{query}");
                    assert_eq!(p.unplayed, want["unplayed"].as_bool().unwrap(), "{query}");
                    assert_eq!(p.min_secs, want["min_secs"].as_f64(), "{query}");
                    assert_eq!(p.max_secs, want["max_secs"].as_f64(), "{query}");
                    assert_eq!(p.limit.map(|l| l as u64), want["limit"].as_u64(), "{query}");
                }
                (got, _) => panic!("{query}: got {got:?}, want {want}"),
            }
        }
    }

    #[test]
    fn plain_searches_stay_plain() {
        for q in ["radiohead", "1999", "the longest day", "new order", "blink 182", ""] {
            assert_eq!(plan_at(q, 2026), None, "{q}");
        }
    }

    #[test]
    fn reads_filters_durations_and_relative_years() {
        let p = plan_at("my favorite songs over 5 minutes from last year", 2026).unwrap();
        assert!(p.favorite && p.kind == ItemKind::Songs);
        assert_eq!((p.min_secs, p.years), (Some(300.0), Some((2025, 2025))));
        let p = plan_at("top 10 albums", 2026).unwrap();
        assert_eq!((p.limit, p.order), (Some(10), Some(Order::MostPlayed)));
    }

    #[test]
    fn reads_other_languages() {
        let p = plan_at("canciones más escuchadas de los 90", 2026).unwrap();
        assert_eq!((p.kind, p.order, p.years), (ItemKind::Songs, Some(Order::MostPlayed), Some((1990, 1999))));
        let p = plan_at("alben aus den 90ern", 2026).unwrap();
        assert_eq!((p.kind, p.years), (ItemKind::Albums, Some((1990, 1999))));
    }
}

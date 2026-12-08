//! Quick-search matching for the Spotlight-style bar: accent- and case-folded text
//! scoring with typo tolerance, popularity boosts, and "quick answer" queries
//! (arithmetic, "songs from 2019", "longest album").

use unicode_normalization::UnicodeNormalization;

/// Lower-cases, strips accents and turns punctuation into single spaces.
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut gap = true;
    for c in text.nfd().filter(|c| !('\u{0300}'..='\u{036f}').contains(c)) {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
            gap = false;
        } else if !gap {
            out.push(' ');
            gap = true;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Optimal-string-alignment distance (insert, delete, substitute, swap), or `None` past `max`.
pub fn edit_distance(a: &str, b: &str, max: usize) -> Option<usize> {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > max {
        return None;
    }
    let mut prev2: Vec<usize> = vec![0; b.len() + 1];
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                cur[j] = cur[j].min(prev2[j - 2] + 1);
            }
        }
        prev2 = prev;
        prev = cur;
    }
    let d = prev[b.len()];
    (d <= max).then_some(d)
}

/// How well `text` matches an already-normalized `query` (0 = not at all, 100 = exactly).
/// Tiers: exact, prefix, word prefix, substring, every word present, then typos.
pub fn text_score(query: &str, text: &str) -> f32 {
    if query.is_empty() {
        return 0.0;
    }
    let t = normalize(text);
    if t.is_empty() {
        return 0.0;
    }
    if t == query {
        return 100.0;
    }
    if t.starts_with(query) {
        return 85.0;
    }
    if t.contains(&format!(" {query}")) {
        return 70.0;
    }
    if t.contains(query) {
        return 55.0;
    }
    let words: Vec<&str> = t.split(' ').collect();
    let tokens: Vec<&str> = query.split(' ').collect();
    if tokens.iter().all(|q| words.iter().any(|w| w.starts_with(q))) {
        return 50.0;
    }
    // Typos: each query word must land on some word's start within a small edit distance.
    let mut total = 0usize;
    for q in &tokens {
        let len = q.chars().count();
        if len < 3 {
            return 0.0;
        }
        let allowed = if len >= 8 { 2 } else { 1 };
        let best = words
            .iter()
            .filter_map(|w| {
                let head: String = w.chars().take(len).collect();
                edit_distance(q, &head, allowed).or_else(|| edit_distance(q, w, allowed))
            })
            .min();
        match best {
            Some(d) => total += d,
            None => return 0.0,
        }
    }
    (36.0 - 8.0 * total as f32).max(8.0)
}

/// Extra points for things you play a lot and love.
pub fn popularity_boost(play_count: Option<f64>, favorite: bool) -> f32 {
    let plays = play_count.unwrap_or(0.0).max(0.0) as f32;
    (plays + 1.0).ln() * 2.5 + if favorite { 6.0 } else { 0.0 }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Songs,
    Albums,
    Artists,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Longest,
    Shortest,
    MostPlayed,
    Newest,
    Oldest,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Intent {
    /// An arithmetic expression and its value.
    Math { value: String },
    /// A request the query model understood (kind, sort order, years, leftover text).
    Plan(crate::query_model::QueryPlan),
}

/// Recognizes a quick-answer query; `None` means "search normally". Arithmetic is
/// evaluated directly; everything else goes through the trained query model.
pub fn parse_intent(query: &str) -> Option<Intent> {
    if let Some(value) = eval_math(query.trim()) {
        return Some(Intent::Math { value });
    }
    crate::query_model::plan(query).map(Intent::Plan)
}

/// Evaluates `2+2*3`, `(1.5 + 2) ^ 2`, `15% * 80`... returns the formatted value.
/// Needs at least one operator, so a bare number still searches.
pub fn eval_math(text: &str) -> Option<String> {
    let src: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    if src.is_empty()
        || !src.iter().any(|c| c.is_ascii_digit())
        || !src.iter().all(|c| c.is_ascii_digit() || "+-*/^().%×÷,".contains(*c))
        || !src.iter().enumerate().any(|(i, c)| "+*/^%×÷".contains(*c) || (*c == '-' && i > 0))
    {
        return None;
    }
    struct P {
        s: Vec<char>,
        i: usize,
    }
    impl P {
        fn peek(&self) -> Option<char> {
            self.s.get(self.i).copied()
        }
        fn expr(&mut self) -> Option<f64> {
            let mut v = self.term()?;
            while let Some(c) = self.peek() {
                match c {
                    '+' => {
                        self.i += 1;
                        v += self.term()?;
                    }
                    '-' => {
                        self.i += 1;
                        v -= self.term()?;
                    }
                    _ => break,
                }
            }
            Some(v)
        }
        fn term(&mut self) -> Option<f64> {
            let mut v = self.power()?;
            while let Some(c) = self.peek() {
                match c {
                    '*' | '×' => {
                        self.i += 1;
                        v *= self.power()?;
                    }
                    '/' | '÷' => {
                        self.i += 1;
                        v /= self.power()?;
                    }
                    _ => break,
                }
            }
            Some(v)
        }
        fn power(&mut self) -> Option<f64> {
            let base = self.unary()?;
            if self.peek() == Some('^') {
                self.i += 1;
                return Some(base.powf(self.power()?));
            }
            Some(base)
        }
        fn unary(&mut self) -> Option<f64> {
            match self.peek()? {
                '-' => {
                    self.i += 1;
                    Some(-self.unary()?)
                }
                '+' => {
                    self.i += 1;
                    self.unary()
                }
                _ => self.atom(),
            }
        }
        fn atom(&mut self) -> Option<f64> {
            let v = if self.peek()? == '(' {
                self.i += 1;
                let v = self.expr()?;
                if self.peek()? != ')' {
                    return None;
                }
                self.i += 1;
                v
            } else {
                let start = self.i;
                while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '.' || c == ',') {
                    self.i += 1;
                }
                self.s[start..self.i].iter().filter(|c| **c != ',').collect::<String>().parse().ok()?
            };
            if self.peek() == Some('%') {
                self.i += 1;
                return Some(v / 100.0);
            }
            Some(v)
        }
    }
    let mut p = P { s: src, i: 0 };
    let v = p.expr()?;
    if p.i != p.s.len() || !v.is_finite() {
        return None;
    }
    Some(format_number(v))
}

fn format_number(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    let s = format!("{v:.8}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoring_tiers_and_typos() {
        let q = |s: &str| normalize(s);
        assert_eq!(text_score(&q("Radiohead"), "Radiohead"), 100.0);
        assert!(text_score(&q("radio"), "Radiohead") > text_score(&q("head"), "Radiohead"));
        assert!(text_score(&q("beatles"), "The Beatles") >= 70.0);
        assert!(text_score(&q("radiohed"), "Radiohead") > 0.0, "a dropped letter still matches");
        assert!(text_score(&q("raidohead"), "Radiohead") > 0.0, "a swap still matches");
        assert_eq!(text_score(&q("zzzz"), "Radiohead"), 0.0);
        assert!(text_score(&q("beyonce"), "Beyoncé") >= 100.0);
        assert!(text_score(&q("ok computer"), "OK Computer") == 100.0);
    }

    #[test]
    fn popularity_lifts_ties() {
        assert!(popularity_boost(Some(500.0), false) > popularity_boost(Some(2.0), false));
        assert!(popularity_boost(None, true) > popularity_boost(None, false));
    }

    #[test]
    fn math() {
        assert_eq!(eval_math("2+2*3").as_deref(), Some("8"));
        assert_eq!(eval_math("(1.5 + 2) ^ 2").as_deref(), Some("12.25"));
        assert_eq!(eval_math("10/4").as_deref(), Some("2.5"));
        assert_eq!(eval_math("50% * 80").as_deref(), Some("40"));
        assert_eq!(eval_math("1/0"), None);
        assert_eq!(eval_math("1999"), None);
        assert_eq!(eval_math("blink-182"), None);
        assert_eq!(eval_math("2 +"), None);
    }

    #[test]
    fn intents() {
        assert_eq!(parse_intent("3+4"), Some(Intent::Math { value: "7".into() }));
        assert!(matches!(parse_intent("songs from 2019"), Some(Intent::Plan(_))));
        assert_eq!(parse_intent("radiohead"), None);
        assert_eq!(parse_intent("1999"), None);
    }
}

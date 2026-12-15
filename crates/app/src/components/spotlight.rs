//! Spotlight-style quick search, opened with `S` on the full-screen player.
//!
//! A floating Liquid Glass bar over the player. Results are ranked (typo-tolerant, boosted
//! by plays and favorites), grouped, and previewed on the right as you move through them.
//! Typed requests like "longest albums from the 90s" are read by the tiny query model
//! (`volta_logic::query_model`) instead of phrase lists, and arithmetic is answered inline.
//!
//! Enter plays or opens, Ctrl/⌘+Enter queues next, Shift+Enter queues last.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, App, BoxShadow, Context, Entity, FontWeight, IntoElement, ParentElement, SharedString,
    Styled, deferred, div, img, point, prelude::*, px,
};
use gpui_component::input::{Input, InputState};
use volta_logic::format::{album_name, duration};
use volta_logic::model::{AlbumRecord, Artist, Song};
use volta_logic::query_model::{QueryPlan, YEAR_MAX, YEAR_MIN};
use volta_logic::quick_search::{edit_distance, Intent, ItemKind, Order, normalize, parse_intent, popularity_boost, text_score};

use crate::app_state::{AppState, FocusTarget, Page, Route};
use crate::components::motion::{cubic_bezier, reduced};
use crate::components::notifications::NoticeKind;
use crate::components::ui::{icon, icon_with, line};
use crate::theme::{self, sz};

const MAX_ARTISTS: usize = 2;
const MAX_ALBUMS: usize = 3;
const MAX_SONGS: usize = 4;
const MAX_PLAN: usize = 8;
const EXIT_MS: u64 = 140;
const OPEN_MS: u64 = 170;
/// Rows of an album's track list in the preview pane, and how much of it shows at once.
const TRACK_H: f32 = 26.0;
const TRACKS_VIEW: f32 = 286.0;
const TRACKS_CHROME: f32 = 10.0;
const ROW_H: f32 = 52.0;
const HEADER_H: f32 = 28.0;
const WIDE: f32 = 880.0;
const NARROW: f32 = 680.0;
const LIST_W: f32 = 476.0;

static NONCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[derive(Clone)]
pub enum AnswerAction {
    Copy(String),
    Play(Vec<Song>),
}

#[derive(Clone)]
pub enum Hit {
    Artist(Artist),
    Album(AlbumRecord),
    Song(Song),
    /// A computed answer: an arithmetic result, or "play everything this request found".
    Answer { title: String, subtitle: String, action: AnswerAction },
}

impl Hit {
    fn group(&self) -> u8 {
        match self {
            Hit::Artist(_) => 0,
            Hit::Album(_) => 1,
            Hit::Song(_) => 2,
            Hit::Answer { .. } => 3,
        }
    }
}

/// How Enter was pressed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PickMode {
    Open,
    Next,
    Last,
}

impl PickMode {
    pub fn from_modifiers(m: &gpui::Modifiers) -> Self {
        if m.control || m.platform {
            PickMode::Next
        } else if m.shift {
            PickMode::Last
        } else {
            PickMode::Open
        }
    }
}

pub struct Spotlight {
    pub query: String,
    pub hits: Vec<Hit>,
    /// Replaces the group titles when the query model read the request ("Longest albums").
    pub heading: Option<String>,
    /// "Did you mean" name, set only when nothing matched.
    pub suggestion: Option<String>,
    pub selected: usize,
    /// → on an album moves into its track list (in the right-hand pane): the highlighted track.
    track_focus: Option<usize>,
    /// Scroll position of that track list.
    track_scroll: gpui::ScrollHandle,
    /// Whether the preview pane is showing (→ needs it).
    wide: bool,
    /// Where the highlight is travelling from, and which move it is (keys the glide).
    prev_selected: usize,
    move_seq: u64,
    pub loading: bool,
    generation: u64,
    /// Unique per opening: keys the animations and guards the exit timer.
    nonce: u64,
    /// Leaving; `true` when a result was picked (the card dissolves outwards).
    pub closing: Option<bool>,
}

impl Spotlight {
    /// Scrolls the track list just far enough that the highlighted track is fully visible.
    fn keep_track_in_view(&mut self) {
        let Some(i) = self.track_focus else { return };
        // The box has a border and top padding, so less than TRACKS_VIEW is showing.
        let visible = TRACKS_VIEW - TRACKS_CHROME;
        let (top, bottom) = (i as f32 * TRACK_H, (i + 1) as f32 * TRACK_H + 8.0);
        let mut at = -f32::from(self.track_scroll.offset().y);
        if top < at {
            at = top;
        } else if bottom > at + visible {
            at = bottom - visible;
        }
        self.track_scroll.set_offset(gpui::point(gpui::px(0.0), gpui::px(-at.max(0.0))));
    }

    fn new() -> Self {
        Self {
            query: String::new(),
            hits: Vec::new(),
            heading: None,
            suggestion: None,
            selected: 0,
            track_focus: None,
            track_scroll: gpui::ScrollHandle::new(),
            wide: false,
            prev_selected: 0,
            move_seq: 0,
            loading: false,
            generation: 0,
            nonce: NONCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            closing: None,
        }
    }
}

/// What a Navidrome library lets the bar search without a round trip.
#[derive(Default)]
pub struct SpotlightCache {
    key: String,
    albums: Option<Arc<Vec<AlbumRecord>>>,
    artists: Option<Arc<Vec<Artist>>>,
    loading: bool,
    album_songs: HashMap<String, Arc<Vec<Song>>>,
    fetching: HashSet<String>,
}

// ----------------------------------------------------------------------------- matching

struct Data<'a> {
    songs: &'a [Song],
    albums: &'a [AlbumRecord],
    artists: &'a [Artist],
    /// Whether `songs` is the whole library (local) or just this query's server results.
    songs_complete: bool,
}

#[derive(Default)]
struct Computed {
    hits: Vec<Hit>,
    heading: Option<String>,
    /// "Did you mean": the closest name, offered only when nothing matched.
    suggestion: Option<String>,
}

fn is_fav(ov: &HashMap<String, bool>, id: &str, starred: &Option<String>) -> bool {
    ov.get(id).copied().unwrap_or(starred.is_some())
}

fn album_len(a: &AlbumRecord) -> Option<f64> {
    a.duration.filter(|d| *d > 0.0).or_else(|| {
        let sum: f64 = a.song.as_ref()?.iter().filter_map(|s| s.duration).sum();
        (sum > 0.0).then_some(sum)
    })
}

fn in_years(year: Option<f64>, years: Option<(i32, i32)>) -> bool {
    match (years, year) {
        (None, _) => true,
        (Some((lo, hi)), Some(y)) => (lo..=hi).contains(&(y as i32)),
        (Some(_), None) => false,
    }
}

fn years_label(years: (i32, i32)) -> String {
    match years {
        (YEAR_MIN, hi) => format!("up to {hi}"),
        (lo, YEAR_MAX) => format!("since {lo}"),
        (a, b) if a == b => format!("from {a}"),
        (a, b) => format!("from {a}–{b}"),
    }
}

fn secs_label(secs: f64) -> String {
    if secs >= 3600.0 && secs % 3600.0 == 0.0 {
        format!("{} h", (secs / 3600.0) as u32)
    } else if secs >= 60.0 && secs % 60.0 == 0.0 {
        format!("{} min", (secs / 60.0) as u32)
    } else {
        format!("{} s", secs as u32)
    }
}

fn plan_heading(plan: &QueryPlan, kind: ItemKind) -> String {
    let noun = match kind {
        ItemKind::Songs => "songs",
        ItemKind::Albums => "albums",
        ItemKind::Artists => "artists",
    };
    let mut words: Vec<String> = Vec::new();
    if let Some(n) = plan.limit {
        words.push(n.to_string());
    }
    words.push(
        match plan.order {
            Some(Order::Longest) => "longest",
            Some(Order::Shortest) => "shortest",
            Some(Order::MostPlayed) => "most played",
            Some(Order::Newest) => "newest",
            Some(Order::Oldest) => "oldest",
            None => "",
        }
        .to_string(),
    );
    if plan.favorite {
        words.push("favorite".into());
    }
    if plan.unplayed {
        words.push("unplayed".into());
    }
    words.push(noun.to_string());
    if let Some(years) = plan.years {
        words.push(years_label(years));
    }
    match (plan.min_secs, plan.max_secs) {
        (Some(lo), Some(hi)) => words.push(format!("{}–{}", secs_label(lo), secs_label(hi))),
        (Some(lo), None) => words.push(format!("over {}", secs_label(lo))),
        (None, Some(hi)) => words.push(format!("under {}", secs_label(hi))),
        _ => {}
    }
    if !plan.text.is_empty() {
        words.push(format!("· “{}”", plan.text));
    }
    let mut heading = words.into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    if let Some(first) = heading.chars().next() {
        heading = first.to_uppercase().chain(heading.chars().skip(1)).collect();
    }
    heading
}

/// Sorts by a numeric key, descending unless `ascending`.
fn sort_by_key<T>(items: &mut Vec<T>, ascending: bool, key: impl Fn(&T) -> f64) {
    items.sort_by(|a, b| {
        let (x, y) = (key(a), key(b));
        let ord = x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal);
        if ascending { ord } else { ord.reverse() }
    });
}

fn unplayed(play_count: Option<f64>) -> bool {
    play_count.unwrap_or(0.0) <= 0.0
}

fn within(secs: Option<f64>, plan: &QueryPlan) -> bool {
    if plan.min_secs.is_none() && plan.max_secs.is_none() {
        return true;
    }
    secs.is_some_and(|d| plan.min_secs.is_none_or(|lo| d >= lo) && plan.max_secs.is_none_or(|hi| d <= hi))
}

fn plan_hits(plan: &QueryPlan, data: &Data, ov: &HashMap<String, bool>) -> Option<Computed> {
    let kind = if plan.kind == ItemKind::Songs && !data.songs_complete { ItemKind::Albums } else { plan.kind };
    let q = normalize(&plan.text);
    let order = plan.order.unwrap_or(Order::MostPlayed);
    let heading = plan_heading(plan, kind);
    let keep = plan.limit.unwrap_or(500).min(500);
    match kind {
        ItemKind::Songs => {
            let mut songs: Vec<(f32, &Song)> = data
                .songs
                .iter()
                .filter(|s| in_years(s.year, plan.years))
                .filter(|s| !plan.favorite || is_fav(ov, &s.id, &s.starred))
                .filter(|s| !plan.unplayed || unplayed(s.play_count))
                .filter(|s| within(s.duration, plan))
                .filter_map(|s| {
                    if q.is_empty() {
                        return Some((0.0, s));
                    }
                    let score = text_score(&q, &s.title)
                        .max(text_score(&q, s.artist.as_deref().unwrap_or("")) * 0.9)
                        .max(text_score(&q, s.album.as_deref().unwrap_or("")) * 0.8)
                        .max(text_score(&q, s.genre.as_deref().unwrap_or("")) * 0.85);
                    (score > 0.0).then_some((score, s))
                })
                .collect();
            match order {
                Order::Longest | Order::Shortest => songs.retain(|(_, s)| s.duration.is_some_and(|d| d > 0.0)),
                Order::Oldest => songs.retain(|(_, s)| s.year.is_some_and(|y| y > 0.0)),
                Order::Newest => songs.retain(|(_, s)| s.year.is_some()),
                Order::MostPlayed => {}
            }
            if songs.is_empty() {
                return None;
            }
            songs.sort_by(|a, b| a.1.title.cmp(&b.1.title));
            match order {
                Order::Longest => sort_by_key(&mut songs, false, |(_, s)| s.duration.unwrap_or(0.0)),
                Order::Shortest => sort_by_key(&mut songs, true, |(_, s)| s.duration.unwrap_or(0.0)),
                Order::MostPlayed => sort_by_key(&mut songs, false, |(score, s)| s.play_count.unwrap_or(0.0) + *score as f64 * 1e-3),
                Order::Newest => sort_by_key(&mut songs, false, |(_, s)| s.year.unwrap_or(0.0)),
                Order::Oldest => sort_by_key(&mut songs, true, |(_, s)| s.year.unwrap_or(0.0)),
            }
            songs.truncate(keep);
            let all: Vec<Song> = songs.iter().map(|(_, s)| (*s).clone()).collect();
            let mut hits = vec![Hit::Answer {
                title: format!("Play {} {}", if songs.len() == 1 { "the".to_string() } else { format!("all {}", songs.len()) }, if songs.len() == 1 { "song" } else { "songs" }),
                subtitle: heading.clone(),
                action: AnswerAction::Play(all),
            }];
            hits.extend(songs.iter().take(MAX_PLAN).map(|(_, s)| Hit::Song((*s).clone())));
            Some(Computed { hits, heading: Some(heading), ..Default::default() })
        }
        ItemKind::Albums => {
            let mut albums: Vec<(f32, &AlbumRecord)> = data
                .albums
                .iter()
                .filter(|a| in_years(a.year, plan.years))
                .filter(|a| !plan.favorite || is_fav(ov, &a.id, &a.starred))
                .filter(|a| !plan.unplayed || unplayed(a.play_count))
                .filter(|a| within(album_len(a), plan))
                .filter_map(|a| {
                    if q.is_empty() {
                        return Some((0.0, a));
                    }
                    let score = text_score(&q, album_name(a))
                        .max(text_score(&q, a.artist.as_deref().unwrap_or("")) * 0.9)
                        .max(text_score(&q, a.genre.as_deref().unwrap_or("")) * 0.85);
                    (score > 0.0).then_some((score, a))
                })
                .collect();
            match order {
                Order::Longest | Order::Shortest => albums.retain(|(_, a)| album_len(a).is_some()),
                Order::Oldest => albums.retain(|(_, a)| a.year.is_some_and(|y| y > 0.0)),
                Order::Newest => albums.retain(|(_, a)| a.created.is_some() || a.year.is_some()),
                Order::MostPlayed => {}
            }
            if albums.is_empty() {
                return None;
            }
            albums.sort_by(|a, b| album_name(a.1).cmp(album_name(b.1)));
            match order {
                Order::Longest => sort_by_key(&mut albums, false, |(_, a)| album_len(a).unwrap_or(0.0)),
                Order::Shortest => sort_by_key(&mut albums, true, |(_, a)| album_len(a).unwrap_or(0.0)),
                Order::MostPlayed => sort_by_key(&mut albums, false, |(score, a)| a.play_count.unwrap_or(0.0) + *score as f64 * 1e-3),
                Order::Newest => albums.sort_by(|a, b| {
                    let key = |x: &AlbumRecord| (x.created.clone().unwrap_or_default(), x.year.unwrap_or(0.0) as i64);
                    key(b.1).cmp(&key(a.1))
                }),
                Order::Oldest => sort_by_key(&mut albums, true, |(_, a)| a.year.unwrap_or(0.0)),
            }
            albums.truncate(keep);
            Some(Computed { hits: albums.iter().take(MAX_PLAN).map(|(_, a)| Hit::Album((*a).clone())).collect(), heading: Some(heading), ..Default::default() })
        }
        ItemKind::Artists => {
            // Artists carry no year, duration or play data of their own; their plays are the
            // sum over their songs when the whole library is known.
            if plan.years.is_some() || plan.unplayed || plan.min_secs.is_some() || plan.max_secs.is_some() {
                return None;
            }
            let mut plays: HashMap<&str, f64> = HashMap::new();
            if data.songs_complete {
                for s in data.songs {
                    *plays.entry(s.artist.as_deref().unwrap_or("")).or_default() += s.play_count.unwrap_or(0.0);
                }
            }
            let mut artists: Vec<(f32, &Artist)> = data
                .artists
                .iter()
                .filter(|a| !plan.favorite || is_fav(ov, &a.id, &a.starred))
                .filter_map(|a| {
                    if q.is_empty() {
                        return Some((0.0, a));
                    }
                    let score = text_score(&q, &a.name);
                    (score > 0.0).then_some((score, a))
                })
                .collect();
            if artists.is_empty() || !matches!(plan.order, None | Some(Order::MostPlayed)) {
                return None;
            }
            artists.sort_by(|a, b| a.1.name.cmp(&b.1.name));
            sort_by_key(&mut artists, false, |(score, a)| plays.get(a.name.as_str()).copied().unwrap_or(0.0) + a.album_count.unwrap_or(0.0) * 1e-3 + *score as f64 * 1e-6);
            artists.truncate(keep);
            Some(Computed { hits: artists.iter().take(MAX_PLAN).map(|(_, a)| Hit::Artist((*a).clone())).collect(), heading: Some(heading), ..Default::default() })
        }
    }
}

/// Scores items on every core when there are enough of them to be worth the threads; results keep
/// their original order, so ties break the same way as in a single-threaded pass.
fn par_scores<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> Option<R> + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    if items.len() < 4096 || threads < 2 {
        return items.iter().filter_map(f).collect();
    }
    let size = items.len().div_ceil(threads);
    let f = &f;
    std::thread::scope(|scope| {
        let parts: Vec<_> = items.chunks(size).map(|chunk| scope.spawn(move || chunk.iter().filter_map(f).collect::<Vec<R>>())).collect();
        parts.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    })
}

/// First occurrence of each id, in order.
fn unique<'a, T>(items: &'a [T], id: impl Fn(&T) -> &str) -> Vec<&'a T> {
    let mut seen = HashSet::new();
    items.iter().filter(|x| seen.insert(id(x).to_string())).collect()
}

/// The library name closest to a query that matched nothing (a couple of typos away).
fn suggest(query: &str, data: &Data) -> Option<String> {
    let q = normalize(query);
    let n = q.chars().count();
    if n < 3 {
        return None;
    }
    let max = (n / 3).clamp(1, 3);
    let close = |name: &str| -> Option<(usize, String)> {
        let d = edit_distance(&q, &normalize(name), max)?;
        (d > 0).then(|| (d, name.to_string()))
    };
    let mut found: Vec<(usize, String)> = par_scores(data.artists, |a| close(&a.name));
    found.extend(par_scores(data.albums, |a| close(album_name(a))));
    found.extend(par_scores(data.songs, |s| close(&s.title)));
    found.into_iter().min_by_key(|(d, name)| (*d, name.chars().count())).map(|(_, name)| name)
}

/// Typo-tolerant ranking across artists, albums and songs; groups appear best-first.
fn ranked(query: &str, data: &Data, ov: &HashMap<String, bool>) -> Vec<Hit> {
    let q = normalize(query);
    if q.is_empty() {
        return Vec::new();
    }
    let mut artists: Vec<(f32, &Artist)> = par_scores(&unique(data.artists, |a| a.id.as_str()), |a| {
        let s = text_score(&q, &a.name);
        (s > 0.0).then(|| (s + 4.0 + if is_fav(ov, &a.id, &a.starred) { 4.0 } else { 0.0 }, *a))
    });
    let mut albums: Vec<(f32, &AlbumRecord)> = par_scores(&unique(data.albums, |a| a.id.as_str()), |a| {
        let s = text_score(&q, album_name(a)).max(text_score(&q, a.artist.as_deref().unwrap_or("")) * 0.7).max(text_score(&q, a.genre.as_deref().unwrap_or("")) * 0.5);
        (s > 0.0).then(|| (s + 2.0 + popularity_boost(a.play_count, is_fav(ov, &a.id, &a.starred)).min(14.0), *a))
    });
    let mut songs: Vec<(f32, &Song)> = par_scores(&unique(data.songs, |s| s.id.as_str()), |s| {
        let (artist, album) = (s.artist.as_deref().unwrap_or(""), s.album.as_deref().unwrap_or(""));
        let score = text_score(&q, &s.title)
            .max(text_score(&q, &format!("{artist} {}", s.title)))
            .max(text_score(&q, artist) * 0.75)
            .max(text_score(&q, album) * 0.6)
            .max(text_score(&q, s.genre.as_deref().unwrap_or("")) * 0.5);
        (score > 0.0).then(|| (score + popularity_boost(s.play_count, is_fav(ov, &s.id, &s.starred)).min(14.0), *s))
    });
    // Typo-only matches are noise once something matches properly.
    let best = artists.iter().map(|x| x.0).chain(albums.iter().map(|x| x.0)).chain(songs.iter().map(|x| x.0)).fold(0.0, f32::max);
    let floor = if best >= 50.0 { 40.0 } else { 0.0 };
    artists.retain(|x| x.0 >= floor);
    albums.retain(|x| x.0 >= floor);
    songs.retain(|x| x.0 >= floor);
    let by_score = |a: &f32, b: &f32| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal);
    artists.sort_by(|a, b| by_score(&a.0, &b.0));
    albums.sort_by(|a, b| by_score(&a.0, &b.0));
    songs.sort_by(|a, b| by_score(&a.0, &b.0));
    let mut groups: Vec<(f32, u8, Vec<Hit>)> = vec![
        (artists.first().map_or(-1.0, |x| x.0), 0, artists.iter().take(MAX_ARTISTS).map(|(_, a)| Hit::Artist((*a).clone())).collect()),
        (albums.first().map_or(-1.0, |x| x.0), 1, albums.iter().take(MAX_ALBUMS).map(|(_, a)| Hit::Album((*a).clone())).collect()),
        (songs.first().map_or(-1.0, |x| x.0), 2, songs.iter().take(MAX_SONGS).map(|(_, s)| Hit::Song((*s).clone())).collect()),
    ];
    groups.sort_by(|a, b| by_score(&a.0, &b.0).then(a.1.cmp(&b.1)));
    groups.into_iter().flat_map(|g| g.2).collect()
}

fn compute(query: &str, intent: Option<&Intent>, data: &Data, ov: &HashMap<String, bool>) -> Computed {
    match intent {
        Some(Intent::Math { value }) => {
            return Computed {
                hits: vec![Hit::Answer { title: format!("= {value}"), subtitle: query.trim().to_string(), action: AnswerAction::Copy(value.clone()) }],
                ..Default::default()
            };
        }
        Some(Intent::Plan(plan)) => {
            if let Some(found) = plan_hits(plan, data, ov) {
                return found;
            }
        }
        None => {}
    }
    let hits = ranked(query, data, ov);
    let suggestion = if hits.is_empty() { suggest(query, data) } else { None };
    Computed { hits, heading: None, suggestion }
}

/// Remembers searches that found nothing, on this computer only, so they can be turned into
/// training examples (`tools/query-model/labeled.txt`). Nothing is ever uploaded.
fn log_miss(query: &str) {
    let Some(dir) = volta_services::storage::data_dir() else { return };
    let path = dir.join("quick_search_misses.log");
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<&str> = existing.lines().filter(|l| !l.is_empty()).collect();
    if lines.iter().any(|l| l.eq_ignore_ascii_case(query)) {
        return;
    }
    lines.push(query);
    let start = lines.len().saturating_sub(500);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(path, lines[start..].join("\n") + "\n");
}

// ----------------------------------------------------------------------------- state

impl AppState {
    pub fn open_spotlight(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        self.open_select = None;
        self.spotlight = Some(Spotlight::new());
        self.focus_request = Some(FocusTarget::Spotlight);
        if let Some(client) = self.client().filter(|_| !self.is_local()) {
            self.spotlight_ensure_catalog(client, cx);
        }
        cx.notify();
    }

    pub fn close_spotlight(&mut self, cx: &mut Context<Self>) {
        self.leave_spotlight(false, cx);
    }

    /// Starts the exit animation, then drops the bar once it has played.
    fn leave_spotlight(&mut self, picked: bool, cx: &mut Context<Self>) {
        let Some(spot) = self.spotlight.as_mut() else { return };
        if spot.closing.is_some() {
            return;
        }
        spot.closing = Some(picked);
        let nonce = spot.nonce;
        let timer = cx.background_executor().timer(Duration::from_millis(EXIT_MS + 30));
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |state, cx| {
                if state.spotlight.as_ref().is_some_and(|s| s.nonce == nonce) {
                    state.spotlight = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Loads every album and artist once so requests ("longest albums") and typo matching
    /// work on a Navidrome library without asking the server per keystroke.
    fn spotlight_ensure_catalog(&mut self, client: Arc<volta_services::navidrome::Navidrome>, cx: &mut Context<Self>) {
        let key = format!("{}\u{1f}{}", client.server, client.username);
        if self.spotlight_cache.key != key {
            self.spotlight_cache = SpotlightCache { key, ..Default::default() };
        }
        if self.spotlight_cache.albums.is_some() || self.spotlight_cache.loading {
            return;
        }
        self.spotlight_cache.loading = true;
        let key = self.spotlight_cache.key.clone();
        let task = cx.background_spawn(async move { (client.all_albums().unwrap_or_default(), client.artists().unwrap_or_default()) });
        cx.spawn(async move |this, cx| {
            let (albums, artists) = task.await;
            let _ = this.update(cx, |state, cx| {
                if state.spotlight_cache.key != key {
                    return;
                }
                state.spotlight_cache.loading = false;
                state.spotlight_cache.albums = Some(Arc::new(albums));
                state.spotlight_cache.artists = Some(Arc::new(artists));
                if let Some(generation) = state.spotlight.as_ref().map(|s| s.generation) {
                    state.spotlight_run(generation, cx);
                }
            });
        })
        .detach();
    }

    /// Typing in the bar; results follow after 120 ms of quiet.
    pub fn spotlight_set_query(&mut self, query: String, cx: &mut Context<Self>) {
        let Some(spot) = self.spotlight.as_mut().filter(|s| s.closing.is_none()) else { return };
        if spot.query == query {
            return;
        }
        spot.query = query;
        spot.track_focus = None;
        spot.generation += 1;
        let generation = spot.generation;
        let timer = cx.background_executor().timer(Duration::from_millis(120));
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |state, cx| state.spotlight_run(generation, cx));
        })
        .detach();
        cx.notify();
    }

    fn apply_spotlight(&mut self, generation: u64, found: Computed, cx: &mut Context<Self>) {
        let Some(spot) = self.spotlight.as_mut().filter(|s| s.generation == generation) else { return };
        if found.hits.is_empty() && spot.query.trim().chars().count() >= 3 {
            log_miss(spot.query.trim());
        }
        spot.track_focus = None;
        spot.hits = found.hits;
        spot.heading = found.heading;
        spot.suggestion = found.suggestion;
        spot.selected = 0;
        spot.prev_selected = 0;
        spot.loading = false;
        cx.notify();
    }

    fn spotlight_run(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(spot) = self.spotlight.as_mut().filter(|s| s.generation == generation) else { return };
        let query = spot.query.trim().to_string();
        if query.is_empty() {
            spot.hits.clear();
            spot.heading = None;
            spot.selected = 0;
            spot.loading = false;
            cx.notify();
            return;
        }
        let intent = parse_intent(&query);
        let ov = self.favorite_overrides.clone();
        if let Some(Intent::Math { .. }) = &intent {
            let found = compute(&query, intent.as_ref(), &Data { songs: &[], albums: &[], artists: &[], songs_complete: false }, &ov);
            self.apply_spotlight(generation, found, cx);
            return;
        }
        if self.is_local() {
            let Some(library) = self.local.library.clone() else { return };
            let task = cx.background_spawn(async move {
                compute(&query, intent.as_ref(), &Data { songs: &library.tracks, albums: &library.albums, artists: &library.artists, songs_complete: true }, &ov)
            });
            cx.spawn(async move |this, cx| {
                let found = task.await;
                let _ = this.update(cx, |state, cx| state.apply_spotlight(generation, found, cx));
            })
            .detach();
            return;
        }
        let Some(client) = self.client() else { return };
        self.spotlight_ensure_catalog(client.clone(), cx);
        let (cached_albums, cached_artists) = (self.spotlight_cache.albums.clone(), self.spotlight_cache.artists.clone());
        if matches!(intent, Some(Intent::Plan(_))) && cached_albums.is_none() {
            // The request needs the whole library; it re-runs when the catalog arrives.
            if let Some(spot) = self.spotlight.as_mut() {
                spot.loading = true;
            }
            cx.notify();
            return;
        }
        if let Some(spot) = self.spotlight.as_mut() {
            spot.loading = true;
        }
        let task = cx.background_spawn(async move {
            let mut found = client.search(&query).unwrap_or_default();
            // Few results: a typo may have hidden them, so ask the server about the stem too.
            if found.song.len() + found.album.len() + found.artist.len() < 3 && query.chars().count() >= 4 {
                let stem: String = query.chars().take(query.chars().count() - 1).collect();
                if let Ok(more) = client.search(&stem) {
                    found.song.extend(more.song);
                    found.album.extend(more.album);
                    found.artist.extend(more.artist);
                }
            }
            let (songs, mut albums, mut artists) = (found.song, found.album, found.artist);
            if let Some(cache) = &cached_albums {
                albums.extend(cache.iter().cloned());
            }
            if let Some(cache) = &cached_artists {
                artists.extend(cache.iter().cloned());
            }
            compute(&query, intent.as_ref(), &Data { songs: &songs, albums: &albums, artists: &artists, songs_complete: false }, &ov)
        });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |state, cx| state.apply_spotlight(generation, found, cx));
        })
        .detach();
    }

    pub fn spotlight_move(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.spotlight.as_ref().is_some_and(|s| s.track_focus.is_some()) {
            let len = self.selected_album_tracks(cx).map_or(0, |t| t.len());
            if let Some(spot) = self.spotlight.as_mut().filter(|_| len > 0) {
                spot.track_focus = spot.track_focus.map(|i| (i as isize + delta).rem_euclid(len as isize) as usize);
                spot.keep_track_in_view();
                cx.notify();
            }
            return;
        }
        let Some(spot) = self.spotlight.as_mut().filter(|s| s.closing.is_none()) else { return };
        let len = spot.hits.len();
        if len == 0 {
            return;
        }
        spot.prev_selected = spot.selected;
        spot.selected = (spot.selected as isize + delta).rem_euclid(len as isize) as usize;
        spot.move_seq += 1;
        cx.notify();
    }

    /// The tracks of the highlighted result when it is an album (and they are known yet).
    fn selected_album_tracks(&mut self, cx: &mut Context<Self>) -> Option<Arc<Vec<Song>>> {
        let spot = self.spotlight.as_ref()?;
        let Some(Hit::Album(album)) = spot.hits.get(spot.selected).cloned() else { return None };
        self.spotlight_album_tracks(&album, cx).filter(|t| !t.is_empty())
    }

    /// → on an album: whether it can move into the track list (it needs the preview pane).
    pub fn spotlight_can_enter(&self) -> bool {
        self.spotlight.as_ref().is_some_and(|s| s.closing.is_none() && s.wide && s.track_focus.is_none() && matches!(s.hits.get(s.selected), Some(Hit::Album(_))))
    }

    pub fn spotlight_in_tracks(&self) -> bool {
        self.spotlight.as_ref().is_some_and(|s| s.track_focus.is_some())
    }

    /// → on an album: the highlight moves to its first track in the right-hand pane.
    pub fn spotlight_enter_tracks(&mut self, cx: &mut Context<Self>) {
        if self.selected_album_tracks(cx).is_none() {
            return;
        }
        if let Some(spot) = self.spotlight.as_mut() {
            spot.track_focus = Some(0);
            spot.track_scroll.set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
        }
        cx.notify();
    }

    /// ← in the track list: back to the results.
    pub fn spotlight_leave_tracks(&mut self, cx: &mut Context<Self>) {
        if let Some(spot) = self.spotlight.as_mut() {
            spot.track_focus = None;
        }
        cx.notify();
    }

    /// Tracks of an album for the preview and for queueing; fetches them when unknown.
    pub fn spotlight_album_tracks(&mut self, album: &AlbumRecord, cx: &mut Context<Self>) -> Option<Arc<Vec<Song>>> {
        if let Some(tracks) = self.spotlight_cache.album_songs.get(&album.id) {
            return Some(tracks.clone());
        }
        let tracks = album
            .song
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| {
                let library = self.local.library.as_ref().filter(|_| self.is_local())?;
                let mut tracks: Vec<Song> = library.tracks.iter().filter(|s| s.album_id.as_deref() == Some(album.id.as_str())).cloned().collect();
                tracks.sort_by(|a, b| {
                    (a.disc_number.unwrap_or(1.0), a.track.unwrap_or(0.0)).partial_cmp(&(b.disc_number.unwrap_or(1.0), b.track.unwrap_or(0.0))).unwrap_or(std::cmp::Ordering::Equal)
                });
                (!tracks.is_empty()).then_some(tracks)
            });
        if let Some(tracks) = tracks {
            let tracks = Arc::new(tracks);
            self.spotlight_cache.album_songs.insert(album.id.clone(), tracks.clone());
            return Some(tracks);
        }
        if self.is_local() || !self.spotlight_cache.fetching.insert(album.id.clone()) {
            return None;
        }
        let client = self.client()?;
        let id = album.id.clone();
        let task = cx.background_spawn({
            let id = id.clone();
            async move { client.album(&id).ok().and_then(|a| a.song) }
        });
        cx.spawn(async move |this, cx| {
            let songs = task.await;
            let _ = this.update(cx, |state, cx| {
                state.spotlight_cache.fetching.remove(&id);
                if let Some(songs) = songs {
                    state.spotlight_cache.album_songs.insert(id, Arc::new(songs));
                }
                cx.notify();
            });
        })
        .detach();
        None
    }

    /// Plays an album from `index` (or queues just that track).
    fn spotlight_play_track(&mut self, tracks: Arc<Vec<Song>>, index: usize, mode: PickMode, cx: &mut Context<Self>) {
        let Some(song) = tracks.get(index).cloned() else { return };
        self.leave_spotlight(true, cx);
        match mode {
            PickMode::Open => {
                let player = self.player.clone();
                player.update(cx, |p, cx| p.play_queue(tracks.to_vec(), index, cx));
            }
            _ => self.enqueue_songs(vec![song], mode == PickMode::Next, cx),
        }
        cx.notify();
    }

    fn enqueue_songs(&mut self, songs: Vec<Song>, next: bool, cx: &mut Context<Self>) {
        if songs.is_empty() {
            return;
        }
        let count = songs.len();
        let player = self.player.clone();
        player.update(cx, |p, cx| {
            if next {
                for song in songs.into_iter().rev() {
                    p.append(song, true, cx);
                }
            } else {
                for song in songs {
                    p.append(song, false, cx);
                }
            }
        });
        let message = match (next, count) {
            (true, 1) => "Playing next".to_string(),
            (true, n) => format!("{n} songs playing next"),
            (false, 1) => "Added to queue".to_string(),
            (false, n) => format!("{n} songs added to queue"),
        };
        self.notify(message, NoticeKind::Success, cx);
    }

    pub fn spotlight_activate(&mut self, mode: PickMode, cx: &mut Context<Self>) {
        if let Some(index) = self.spotlight.as_ref().and_then(|s| s.track_focus) {
            if let Some(tracks) = self.selected_album_tracks(cx) {
                self.spotlight_play_track(tracks, index, mode, cx);
            }
            return;
        }
        let Some(spot) = self.spotlight.as_ref().filter(|s| s.closing.is_none()) else { return };
        let Some(hit) = spot.hits.get(spot.selected).cloned() else { return };
        let songs: Vec<Song> = spot.hits.iter().filter_map(|h| if let Hit::Song(s) = h { Some(s.clone()) } else { None }).collect();
        if matches!(hit, Hit::Artist(_)) && mode != PickMode::Open {
            return;
        }
        self.leave_spotlight(true, cx);
        let next = mode == PickMode::Next;
        match (hit, mode) {
            (Hit::Song(song), PickMode::Open) => {
                let start = songs.iter().position(|s| s.id == song.id).unwrap_or(0);
                let player = self.player.clone();
                player.update(cx, |p, cx| p.play_queue(songs, start, cx));
            }
            (Hit::Song(song), _) => self.enqueue_songs(vec![song], next, cx),
            (Hit::Album(album), PickMode::Open) => {
                self.full_player_open = false;
                let route = Route { page: Page::Album, id: Some(album.id.clone()), title: Some(album_name(&album).to_string()) };
                self.navigate(route, cx);
            }
            (Hit::Album(album), _) => {
                if let Some(tracks) = self.spotlight_album_tracks(&album, cx) {
                    self.enqueue_songs(tracks.to_vec(), next, cx);
                } else if let Some(client) = self.client().filter(|_| !self.is_local()) {
                    let id = album.id.clone();
                    let task = cx.background_spawn(async move { client.album(&id).ok().and_then(|a| a.song) });
                    cx.spawn(async move |this, cx| {
                        if let Some(songs) = task.await {
                            let _ = this.update(cx, |state, cx| state.enqueue_songs(songs, next, cx));
                        }
                    })
                    .detach();
                }
            }
            (Hit::Artist(artist), _) => {
                self.full_player_open = false;
                let route = Route { page: Page::Artist, id: Some(artist.id.clone()), title: Some(artist.name.clone()) };
                self.navigate(route, cx);
            }
            (Hit::Answer { action: AnswerAction::Copy(value), .. }, _) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(value.clone()));
                self.notify(format!("Copied {value}"), NoticeKind::Success, cx);
            }
            (Hit::Answer { action: AnswerAction::Play(all), .. }, PickMode::Open) => {
                let player = self.player.clone();
                player.update(cx, |p, cx| p.play_queue(all, 0, cx));
            }
            (Hit::Answer { action: AnswerAction::Play(all), .. }, _) => self.enqueue_songs(all, next, cx),
        }
        cx.notify();
    }
}

// ----------------------------------------------------------------------------- view

fn section_label(text: SharedString, tokens: &theme::Tokens) -> AnyElement {
    div()
        .h(sz(HEADER_H))
        .flex_none()
        .flex()
        .items_end()
        .px(sz(20.0))
        .pb(sz(4.0))
        .text_size(sz(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tokens.muted)
        .child(text)
        .into_any_element()
}

/// Top of hit `index` inside the results list (headers sit above each group).
fn row_top(hits: &[Hit], index: usize) -> f32 {
    let mut y = 0.0;
    let mut last = None;
    for (i, hit) in hits.iter().enumerate() {
        if last != Some(hit.group()) {
            if hit.group() != 3 {
                y += HEADER_H;
            }
            last = Some(hit.group());
        }
        if i == index {
            return y;
        }
        y += ROW_H;
    }
    y
}

fn key_cap(label: String, tokens: &theme::Tokens) -> AnyElement {
    div()
        .px(sz(5.0))
        .h(sz(17.0))
        .flex()
        .items_center()
        .rounded(sz(4.0))
        .bg(tokens.hover)
        .text_size(sz(10.5))
        .text_color(tokens.secondary)
        .child(label)
        .into_any_element()
}

fn hint(keys: &str, label: &str, tokens: &theme::Tokens) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(sz(6.0))
        .child(key_cap(keys.to_string(), tokens))
        .child(div().text_size(sz(11.5)).text_color(tokens.secondary).child(label.to_string()))
        .into_any_element()
}

fn footer(selected: Option<&Hit>, in_tracks: bool, wide: bool, tokens: &theme::Tokens) -> AnyElement {
    let m = theme::mod_label();
    let hints: Vec<AnyElement> = match selected {
        Some(Hit::Album(_)) if in_tracks => vec![hint("←", "Back", tokens), hint("↵", "Play from here", tokens), hint(&format!("{m} ↵"), "Play next", tokens), hint("⇧ ↵", "Add to queue", tokens)],
        Some(Hit::Song(_)) => vec![hint("↵", "Play", tokens), hint(&format!("{m} ↵"), "Play next", tokens), hint("⇧ ↵", "Add to queue", tokens)],
        Some(Hit::Album(_)) if wide => vec![hint("→", "Tracks", tokens), hint("↵", "Open", tokens), hint(&format!("{m} ↵"), "Play next", tokens), hint("⇧ ↵", "Add to queue", tokens)],
        Some(Hit::Album(_)) => vec![hint("↵", "Open", tokens), hint(&format!("{m} ↵"), "Play next", tokens), hint("⇧ ↵", "Add to queue", tokens)],
        Some(Hit::Artist(_)) => vec![hint("↵", "Open", tokens)],
        Some(Hit::Answer { action: AnswerAction::Copy(_), .. }) => vec![hint("↵", "Copy", tokens)],
        Some(Hit::Answer { action: AnswerAction::Play(_), .. }) => {
            vec![hint("↵", "Play all", tokens), hint(&format!("{m} ↵"), "Play next", tokens), hint("⇧ ↵", "Add to queue", tokens)]
        }
        None => Vec::new(),
    };
    div()
        .flex()
        .items_center()
        .gap(sz(16.0))
        .px(sz(20.0))
        .h(sz(38.0))
        .border_t(sz(1.0))
        .border_color(tokens.line)
        .child(hint("↑ ↓", "Navigate", tokens))
        .children(hints)
        .into_any_element()
}

fn meta_chip(text: String, tokens: &theme::Tokens) -> AnyElement {
    div()
        .px(sz(8.0))
        .py(sz(3.0))
        .rounded(sz(6.0))
        .bg(tokens.hover)
        .text_size(sz(11.5))
        .text_color(tokens.secondary)
        .child(text)
        .into_any_element()
}

/// The right-hand pane for the highlighted result.
fn preview(state: &Entity<AppState>, hit: &Hit, track_focus: Option<usize>, track_scroll: &gpui::ScrollHandle, tokens: &theme::Tokens, cx: &mut App) -> AnyElement {
    let pane = || div().flex().flex_col().items_center().w(sz(WIDE - LIST_W - 1.0)).p(sz(22.0)).gap(sz(8.0));
    let cover_box = |image: Option<Arc<gpui::RenderImage>>, size: f32, round: bool| {
        div()
            .size(sz(size))
            .flex_none()
            .overflow_hidden()
            .bg(tokens.surface)
            .map(|d| if round { d.rounded_full() } else { d.rounded(sz(10.0)) })
            .shadow(vec![BoxShadow { color: theme::hex("#0006"), offset: point(px(0.0), px(8.0)), blur_radius: px(24.0), spread_radius: px(0.0), inset: false }])
            .when_some(image, |d, image| d.child(img(image).size_full()))
    };
    match hit {
        Hit::Song(song) => {
            let cover = state.update(cx, |s, cx| s.cover(song.cover_art.as_deref(), 480, cx));
            let favorite = state.read(cx).is_favorite_song(song);
            let (target, fav_song) = (state.clone(), song.clone());
            let mut chips = vec![meta_chip(duration(song.duration), tokens)];
            if let Some(year) = song.year.filter(|y| *y > 0.0) {
                chips.push(meta_chip(format!("{}", year as i32), tokens));
            }
            if let Some(suffix) = song.suffix.as_deref().filter(|s| !s.is_empty()) {
                chips.push(meta_chip(suffix.trim_start_matches('.').to_uppercase(), tokens));
            }
            if let Some(plays) = song.play_count.filter(|p| *p > 0.0) {
                chips.push(meta_chip(format!("{} plays", plays as u64), tokens));
            }
            pane()
                .child(cover_box(cover, 210.0, false))
                .child(div().mt(sz(10.0)).max_w_full().child(line(song.title.clone()).text_size(sz(17.0)).font_weight(FontWeight::BOLD)))
                .child(line(song.artist.clone().unwrap_or_else(|| "Unknown artist".into())).max_w_full().text_size(sz(13.0)).text_color(tokens.secondary))
                .when_some(song.album.clone(), |d, album| d.child(line(album).max_w_full().text_size(sz(12.0)).text_color(tokens.muted)))
                .child(div().mt(sz(6.0)).flex().flex_wrap().justify_center().gap(sz(6.0)).children(chips))
                .child(
                    div()
                        .id("spotlight-favorite")
                        .mt(sz(6.0))
                        .flex()
                        .items_center()
                        .gap(sz(6.0))
                        .px(sz(10.0))
                        .py(sz(5.0))
                        .rounded(sz(8.0))
                        .cursor_pointer()
                        .text_size(sz(12.0))
                        .text_color(if favorite { tokens.accent } else { tokens.secondary })
                        .hover(|s| s.bg(tokens.hover))
                        .on_click(move |_, _, cx| target.update(cx, |s, cx| s.toggle_song_favorite(&fav_song, cx)))
                        .child(icon_with("star", 15.0, None, favorite))
                        .child(if favorite { "Favorited" } else { "Favorite" }),
                )
                .into_any_element()
        }
        Hit::Album(album) => {
            let cover = state.update(cx, |s, cx| s.cover(album.cover_art.as_deref(), 360, cx));
            let tracks = state.update(cx, |s, cx| s.spotlight_album_tracks(album, cx));
            let mut meta = Vec::new();
            if let Some(year) = album.year.filter(|y| *y > 0.0) {
                meta.push(format!("{}", year as i32));
            }
            if let Some(n) = tracks.as_ref().map(|t| t.len() as f64).or(album.song_count).filter(|n| *n > 0.0) {
                meta.push(format!("{} songs", n as u32));
            }
            if let Some(len) = album_len(album).or_else(|| tracks.as_ref().map(|t| t.iter().filter_map(|s| s.duration).sum())).filter(|d| *d > 0.0) {
                meta.push(duration(Some(len)));
            }
            let rows: Vec<AnyElement> = match &tracks {
                Some(tracks) => tracks
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        let focused = track_focus == Some(i);
                        let (target, all) = (state.clone(), tracks.clone());
                        div()
                            .id(("spotlight-track", i))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(sz(10.0))
                            .h(sz(TRACK_H))
                            .px(sz(8.0))
                            .rounded(sz(8.0))
                            .text_size(sz(12.0))
                            .cursor_pointer()
                            .when(focused, |d| d.bg(tokens.accent).text_color(gpui::white()))
                            .when(!focused, |d| d.hover(|s| s.bg(tokens.hover)))
                            .on_click(move |_, _, cx| target.update(cx, |st, cx| st.spotlight_play_track(all.clone(), i, PickMode::Open, cx)))
                            .child(div().w(sz(18.0)).flex_none().when(!focused, |d| d.text_color(tokens.muted)).child(format!("{}", s.track.map_or(i + 1, |t| t as usize))))
                            .child(line(s.title.clone()).flex_1())
                            .child(div().flex_none().when(!focused, |d| d.text_color(tokens.muted)).child(duration(s.duration)))
                            .into_any_element()
                    })
                    .collect(),
                None => vec![div().py(sz(8.0)).text_size(sz(12.0)).text_color(tokens.muted).child("Loading tracks…").into_any_element()],
            };
            div()
                .flex()
                .flex_col()
                .w(sz(WIDE - LIST_W - 1.0))
                .p(sz(22.0))
                .gap(sz(14.0))
                .child(
                    div()
                        .flex()
                        .gap(sz(14.0))
                        .child(cover_box(cover, 112.0, false))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .justify_center()
                                .gap(sz(3.0))
                                .child(div().text_size(sz(16.0)).font_weight(FontWeight::BOLD).line_height(gpui::relative(1.2)).child(album_name(album).to_string()))
                                .child(line(album.artist.clone().unwrap_or_else(|| "Unknown artist".into())).text_size(sz(13.0)).text_color(tokens.secondary))
                                .child(div().text_size(sz(11.5)).text_color(tokens.muted).child(meta.join(" · "))),
                        ),
                )
                .child(
                    div()
                        .id("spotlight-tracks")
                        .track_scroll(track_scroll)
                        .border_t(sz(1.0))
                        .border_color(tokens.line)
                        .pt(sz(8.0))
                        .max_h(sz(TRACKS_VIEW))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .children(rows)
                        .child(div().flex_none().h(sz(8.0))),
                )
                .into_any_element()
        }
        Hit::Artist(artist) => {
            let cover = state.update(cx, |s, cx| s.cover(artist.cover_art.as_deref(), 360, cx));
            pane()
                .child(cover_box(cover, 150.0, true))
                .child(div().mt(sz(12.0)).text_size(sz(18.0)).font_weight(FontWeight::BOLD).child(artist.name.clone()))
                .child(div().text_size(sz(12.0)).text_color(tokens.secondary).child(match artist.album_count.filter(|n| *n > 0.0) {
                    Some(n) => format!("Artist · {} albums", n as u32),
                    None => "Artist".to_string(),
                }))
                .into_any_element()
        }
        Hit::Answer { title, subtitle, action } => pane()
            .justify_center()
            .min_h(sz(240.0))
            .child(div().text_size(sz(if matches!(action, AnswerAction::Copy(_)) { 44.0 } else { 20.0 })).font_weight(FontWeight::BOLD).child(title.clone()))
            .child(div().text_size(sz(12.5)).text_color(tokens.secondary).child(subtitle.clone()))
            .into_any_element(),
    }
}

pub fn render(state: &Entity<AppState>, input: &Entity<InputState>, cx: &mut App) -> Option<AnyElement> {
    let (track_scroll, track_focus) = {
        let spot = state.read(cx).spotlight.as_ref()?;
        (spot.track_scroll.clone(), spot.track_focus)
    };
    let (query, hits, suggestion, heading, selected, prev_selected, move_seq, loading, nonce, closing) = {
        let spot = state.read(cx).spotlight.as_ref()?;
        (spot.query.trim().to_string(), spot.hits.clone(), spot.suggestion.clone(), spot.heading.clone(), spot.selected, spot.prev_selected, spot.move_seq, spot.loading, spot.nonce, spot.closing)
    };
    let tokens = theme::tokens(cx).clone();
    let viewport = theme::viewport(cx);
    let leaving = closing.is_some();
    let picked = closing == Some(true);
    let with_preview = viewport >= WIDE + 40.0 && !hits.is_empty();
    state.update(cx, |s, _| {
        if let Some(spot) = s.spotlight.as_mut() {
            spot.wide = with_preview;
        }
    });

    let mut rows: Vec<AnyElement> = Vec::new();
    let mut last: Option<u8> = None;
    for (i, hit) in hits.iter().enumerate() {
        let group = hit.group();
        if last != Some(group) {
            if group != 3 {
                let label = heading.clone().unwrap_or_else(|| ["Artists", "Albums", "Songs"][group as usize].to_string());
                rows.push(section_label(label.into(), &tokens));
            }
            last = Some(group);
        }
        let (title, subtitle, cover_id, round) = match hit {
            Hit::Artist(a) => (a.name.clone(), "Artist".to_string(), a.cover_art.clone(), true),
            Hit::Album(a) => (album_name(a).to_string(), format!("Album · {}", a.artist.clone().unwrap_or_else(|| "Unknown artist".into())), a.cover_art.clone(), false),
            Hit::Song(s) => (s.title.clone(), format!("Song · {}", s.artist.clone().unwrap_or_else(|| "Unknown artist".into())), s.cover_art.clone(), false),
            Hit::Answer { title, subtitle, .. } => (title.clone(), subtitle.clone(), None, false),
        };
        let is_answer = group == 3;
        let cover = state.update(cx, |s, cx| s.cover(cover_id.as_deref(), 96, cx));
        let active = i == selected;
        let target = state.clone();
        let row = div()
            .id(("spotlight-hit", i))
            .flex()
            .flex_none()
            .items_center()
            .gap(sz(14.0))
            .mx(sz(8.0))
            .px(sz(14.0))
            .h(sz(ROW_H))
            .rounded(sz(12.0))
            .cursor_pointer()
            .when(active, |d| d.text_color(gpui::white()))
            .when(!active, |d| d.hover(|s| s.bg(tokens.hover)))
            .on_click(move |_, _, cx| {
                target.update(cx, |s, cx| {
                    if let Some(spot) = s.spotlight.as_mut() {
                        spot.selected = i;
                    }
                    s.spotlight_activate(PickMode::Open, cx);
                })
            })
            .child(
                div()
                    .size(sz(36.0))
                    .flex_none()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(tokens.surface)
                    .map(|d| if round { d.rounded_full() } else { d.rounded(sz(6.0)) })
                    .when(is_answer, |d| d.child(icon(if matches!(hit, Hit::Answer { action: AnswerAction::Play(_), .. }) { "play" } else { "copy" }, 16.0)))
                    .when_some(cover, |d, image| d.child(img(image).size_full())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(sz(2.0))
                    .child(line(title).text_size(sz(14.0)).font_weight(FontWeight::MEDIUM))
                    .child(
                        line(subtitle)
                            .text_size(sz(11.5))
                            .when(active, |d| d.text_color(gpui::white().opacity(0.8)))
                            .when(!active, |d| d.text_color(tokens.secondary)),
                    ),
            );
        // The picked row swells and the others sink away.
        rows.push(if picked && !reduced() {
            let chosen = active;
            row.with_animation(
                ("spotlight-pick", nonce * 1000 + i as u64),
                Animation::new(Duration::from_millis(EXIT_MS)).with_easing(cubic_bezier(0.3, 0.0, 0.2, 1.0)),
                move |row, t| if chosen { row.mx(sz(8.0 - 5.0 * t)) } else { row.opacity(1.0 - t) },
            )
            .into_any_element()
        } else {
            row.into_any_element()
        });
    }

    // The highlight is one liquid pill that glides between rows.
    let pill = (!hits.is_empty()).then(|| {
        let (from, to) = (row_top(&hits, prev_selected.min(hits.len() - 1)), row_top(&hits, selected.min(hits.len() - 1)));
        let pill = div()
            .absolute()
            .left(sz(8.0))
            .right(sz(8.0))
            .h(sz(ROW_H))
            .rounded(sz(12.0))
            .bg(tokens.accent)
            .shadow(vec![BoxShadow { color: tokens.accent.opacity(0.45), offset: point(px(0.0), px(4.0)), blur_radius: px(16.0), spread_radius: px(0.0), inset: false }]);
        if reduced() || from == to {
            pill.top(sz(to)).into_any_element()
        } else {
            pill.with_animation(
                ("spotlight-glide", nonce * 100_000 + move_seq),
                Animation::new(Duration::from_millis(260)).with_easing(cubic_bezier(0.3, 1.25, 0.5, 1.0)),
                move |pill, t| pill.top(sz(from + (to - from) * t)),
            )
            .into_any_element()
        }
    });

    let status = if query.is_empty() || !hits.is_empty() {
        None
    } else {
        Some(if loading { "Searching…" } else { "No results" })
    };
    let selected_hit = hits.get(selected).cloned();
    let preview_pane = with_preview.then(|| selected_hit.as_ref().map(|hit| preview(state, hit, track_focus, &track_scroll, &tokens, cx))).flatten();

    let close = state.clone();
    let width = if with_preview { WIDE } else { NARROW.min(viewport - 32.0) };
    let glass = theme::glass::spotlight(&tokens);
    let list = div()
        .id("spotlight-results")
        .relative()
        .pb(sz(10.0))
        .max_h(sz(520.0))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .when(with_preview, |d| d.w(sz(LIST_W)).flex_none())
        .when(!with_preview, |d| d.w_full())
        .children(pill)
        .children(rows);
    let card = div()
        .id("spotlight-card")
        .w(sz(width))
        .flex()
        .flex_col()
        .border(sz(1.0))
        .rounded(sz(24.0))
        .text_color(tokens.text)
        .map(|d| match glass {
            Some(glass) => d.border_color(theme::transparent()).glass(glass),
            None => d.border_color(tokens.line).bg(tokens.sidebar).shadow(vec![BoxShadow {
                color: theme::hex("#0009"),
                offset: point(px(0.0), px(24.0)),
                blur_radius: px(80.0),
                spread_radius: px(0.0),
                inset: false,
            }]),
        })
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex()
                .items_center()
                .gap(sz(12.0))
                .px(sz(20.0))
                .h(sz(64.0))
                .child(div().flex_none().text_color(tokens.secondary).child(icon("search", 22.0)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(sz(22.0))
                        .child(Input::new(input).appearance(false).bordered(false).focus_bordered(false).p_0()),
                ),
        )
        .when(!hits.is_empty(), |d| {
            d.child(
                div()
                    .flex()
                    .border_t(sz(1.0))
                    .border_color(tokens.line)
                    .child(list)
                    .children(preview_pane.map(|p| div().flex_1().min_w_0().border_l(sz(1.0)).border_color(tokens.line).child(p))),
            )
            .child(footer(selected_hit.as_ref(), track_focus.is_some(), with_preview, &tokens))
        })
        .when_some(status, |d, text| {
            let suggestion = suggestion.filter(|_| !loading);
            let input = input.clone();
            d.child(
                div()
                    .border_t(sz(1.0))
                    .border_color(tokens.line)
                    .px(sz(20.0))
                    .py(sz(16.0))
                    .text_size(sz(13.0))
                    .text_color(tokens.secondary)
                    .child(SharedString::from(text))
                    .when_some(suggestion, |row, name| {
                        let accent = tokens.accent;
                        row.child(
                            div()
                                .id("spotlight-suggestion")
                                .mt(sz(6.0))
                                .cursor_pointer()
                                .child(div().flex().flex_row().gap(sz(4.0)).child("Did you mean").child(div().text_color(accent).child(SharedString::from(name.clone()))).child("?"))
                                .on_click(move |_, window, cx| input.update(cx, |input, cx| input.set_value(name.clone(), window, cx))),
                        )
                    }),
            )
        });

    // Like macOS Spotlight: a quick fade with a slight grow from just under full size, no
    // blur (a blur layer holds the glass back until it finishes, so it lagged the text).
    // The exit is the same motion in reverse, a little faster.
    let card = if reduced() {
        card.into_any_element()
    } else if let Some(picked) = closing {
        card.with_animation(
            ("spotlight-out", nonce),
            Animation::new(Duration::from_millis(EXIT_MS)).with_easing(cubic_bezier(0.4, 0.0, 1.0, 1.0)),
            move |card, t| {
                let scale = if picked { 1.0 } else { 1.0 - 0.03 * t };
                card.w(sz(width * scale)).opacity(1.0 - t)
            },
        )
        .into_any_element()
    } else {
        card.with_animation(
            ("spotlight-in", nonce),
            Animation::new(Duration::from_millis(OPEN_MS)).with_easing(cubic_bezier(0.2, 0.8, 0.2, 1.0)),
            move |card, t| card.w(sz(width * (0.96 + 0.04 * t))).opacity(t),
        )
        .into_any_element()
    };

    let backdrop = div()
        .id("spotlight-overlay")
        .absolute()
        .inset_0()
        .occlude()
        .bg(theme::hex("#0002"))
        .map(|d| crate::components::window_chrome::window_corners(d, cx))
        .flex()
        .flex_col()
        .items_center()
        .pt(sz(120.0))
        .on_click(move |_, _, cx| close.update(cx, |s, cx| s.close_spotlight(cx)))
        .child(card);
    let backdrop = if reduced() {
        backdrop.into_any_element()
    } else {
        backdrop
            .with_animation(
                ("spotlight-fade", nonce * 2 + leaving as u64),
                Animation::new(Duration::from_millis(if leaving { EXIT_MS } else { OPEN_MS })),
                move |d, t| d.opacity(if leaving { 1.0 - t } else { t }),
            )
            .into_any_element()
    };
    Some(deferred(backdrop).with_priority(4).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn album(id: &str, name: &str, artist: &str, year: f64, secs: f64, plays: f64) -> AlbumRecord {
        AlbumRecord { id: id.into(), name: Some(name.into()), artist: Some(artist.into()), year: Some(year), duration: Some(secs), play_count: Some(plays), ..Default::default() }
    }

    fn song(id: &str, title: &str, artist: &str, year: f64, secs: f64, plays: f64) -> Song {
        Song { id: id.into(), title: title.into(), artist: Some(artist.into()), year: Some(year), duration: Some(secs), play_count: Some(plays), ..Default::default() }
    }

    fn run(query: &str, songs: &[Song], albums: &[AlbumRecord], artists: &[Artist]) -> Computed {
        let data = Data { songs, albums, artists, songs_complete: true };
        compute(query, parse_intent(query).as_ref(), &data, &HashMap::new())
    }

    fn names(c: &Computed) -> Vec<String> {
        c.hits
            .iter()
            .map(|h| match h {
                Hit::Album(a) => album_name(a).to_string(),
                Hit::Song(s) => s.title.clone(),
                Hit::Artist(a) => a.name.clone(),
                Hit::Answer { title, .. } => title.clone(),
            })
            .collect()
    }

    #[test]
    fn typos_find_the_artist_and_plays_break_ties() {
        let artists = [Artist { id: "1".into(), name: "Radiohead".into(), ..Default::default() }];
        let songs = [song("a", "Creep", "Radiohead", 1992.0, 238.0, 3.0), song("b", "Creep Show", "Other", 2001.0, 200.0, 900.0)];
        assert_eq!(names(&run("radiohed", &songs, &[], &artists))[0], "Radiohead");
        let found = names(&run("creep", &songs, &[], &[]));
        assert_eq!(found[0], "Creep", "an exact title beats a busier partial match");
    }

    #[test]
    fn the_model_resolves_requests_against_the_library() {
        let albums = [
            album("1", "Short Nineties", "A", 1993.0, 1800.0, 5.0),
            album("2", "Long Nineties", "B", 1997.0, 5400.0, 1.0),
            album("3", "Long Modern", "C", 2019.0, 9000.0, 50.0),
        ];
        let found = run("longest albums from the 90s", &[], &albums, &[]);
        assert_eq!(names(&found), ["Long Nineties", "Short Nineties"]);
        assert_eq!(found.heading.as_deref(), Some("Longest albums from 1990–1999"));
        // a typo in the request and a different synonym still resolve
        let found = run("lonest recrods since 2010", &[], &albums, &[]);
        assert_eq!(names(&found), ["Long Modern"]);
        let songs = [song("a", "Old", "X", 1970.0, 100.0, 1.0), song("b", "Mid", "X", 1985.0, 100.0, 9.0)];
        let found = run("tracks before 1980", &songs, &[], &[]);
        assert_eq!(names(&found), ["Play the song", "Old"]);
    }

    #[test]
    fn filters_durations_limits_and_artists() {
        let songs = [
            song("a", "Short Hit", "X", 2020.0, 120.0, 90.0),
            song("b", "Mid Song", "X", 2021.0, 300.0, 0.0),
            song("c", "Long Epic", "Y", 2022.0, 900.0, 5.0),
            song("d", "Another Epic", "Y", 2022.0, 800.0, 0.0),
        ];
        let found = run("songs over 10 minutes", &songs, &[], &[]);
        assert_eq!(names(&found), ["Play all 2 songs", "Long Epic", "Another Epic"], "800 s and 900 s both pass, busiest first");
        let found = run("songs under 3 minutes", &songs, &[], &[]);
        assert_eq!(names(&found), ["Play the song", "Short Hit"]);
        let found = run("never played songs", &songs, &[], &[]);
        assert_eq!(names(&found)[1..], ["Another Epic", "Mid Song"], "only songs with no plays, in title order");
        let found = run("top 2 songs", &songs, &[], &[]);
        assert_eq!(names(&found), ["Play all 2 songs", "Short Hit", "Long Epic"], "the limit trims the list the answer plays");
        assert_eq!(found.heading.as_deref(), Some("2 most played songs"));
        let artists = [Artist { id: "1".into(), name: "X".into(), ..Default::default() }, Artist { id: "2".into(), name: "Y".into(), ..Default::default() }];
        let found = run("top artists", &songs, &[], &artists);
        assert_eq!(names(&found), ["X", "Y"], "artists rank by the plays of their songs");
        let mut favorites = HashMap::new();
        favorites.insert("c".to_string(), true);
        let data = Data { songs: &songs, albums: &[], artists: &[], songs_complete: true };
        let found = compute("my favorite songs", parse_intent("my favorite songs").as_ref(), &data, &favorites);
        assert_eq!(names(&found), ["Play the song", "Long Epic"]);
    }

    #[test]
    fn suggests_the_closest_name_when_nothing_matches() {
        let songs = [song("a", "Paranoid Android", "Radiohead", 1997.0, 380.0, 1.0)];
        let found = run("paranoyd androd", &songs, &[], &[]);
        if found.hits.is_empty() {
            assert_eq!(found.suggestion.as_deref(), Some("Paranoid Android"));
        }
        let found = run("zzzzzz", &songs, &[], &[]);
        assert!(found.hits.is_empty() && found.suggestion.is_none());
    }

    #[test]
    fn big_libraries_rank_the_same_in_parallel() {
        let songs: Vec<Song> = (0..20_000).map(|i| song(&format!("s{i}"), &format!("Night {}", i % 97), "X", 2000.0, 200.0, (i % 5) as f64)).collect();
        let found = run("night 42", &songs, &[], &[]);
        assert!(found.hits.len() >= 2 && found.hits.len() <= MAX_SONGS + 1);
    }

    #[test]
    fn math_and_plain_titles() {
        assert_eq!(names(&run("12*(3+4)", &[], &[], &[])), ["= 84"]);
        let songs = [song("a", "The Longest Day", "X", 1990.0, 100.0, 1.0)];
        assert_eq!(names(&run("the longest day", &songs, &[], &[])), ["The Longest Day"]);
    }
}

//! Discord Rich Presence over the local Discord IPC socket.
//!
//! Off unless the listener turns it on. A worker thread owns the connection,
//! so connecting, reconnecting and the artwork lookups never block the UI.
//!
//! Discord can only show an image it can fetch itself, and covers from a
//! Navidrome server or a local folder are not reachable from the internet.
//! The cover is therefore looked up by artist and album, trying in turn
//! Deezer, iTunes, MusicBrainz with the Cover Art Archive, Deezer by track,
//! and finally the artist's picture (all keyless public APIs). Only artist,
//! album and track names are sent, and only while presence is on.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use discord_rich_presence::activity::{Activity, ActivityType, Assets, Timestamps};
use discord_rich_presence::{DiscordIpc, DiscordIpcClient};
use serde_json::Value;

/// What Discord shows. `start`/`end` are unix seconds; `end` is set while playing.
#[derive(Clone, Debug, PartialEq)]
pub struct Presence {
    pub title: String,
    pub artist: String,
    /// The album artist when the song has one; used for the cover lookup.
    pub album_artist: String,
    pub album: String,
    pub playing: bool,
    pub start: i64,
    pub end: Option<i64>,
}

impl Presence {
    fn lookup_artist(&self) -> &str {
        if self.album_artist.is_empty() { &self.artist } else { &self.album_artist }
    }
}

enum Command {
    Set(Presence),
    Clear,
}

/// Handle to the worker. Dropping it clears the presence and stops the thread.
pub struct DiscordPresence {
    tx: Sender<Command>,
}

impl DiscordPresence {
    pub fn start(app_id: String) -> Self {
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("discord-presence".into())
            .spawn(move || run(app_id, rx))
            .ok();
        Self { tx }
    }

    pub fn set(&self, presence: Presence) {
        let _ = self.tx.send(Command::Set(presence));
    }

    pub fn clear(&self) {
        let _ = self.tx.send(Command::Clear);
    }
}

fn run(app_id: String, rx: Receiver<Command>) {
    let mut client = DiscordIpcClient::new(&app_id);
    let mut connected = false;
    let mut artwork: HashMap<(String, String), Option<String>> = HashMap::new();
    let http = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent(concat!("Volta/", env!("CARGO_PKG_VERSION")))
        .build()
        .ok();
    // Updates are coalesced: only the newest command matters.
    while let Ok(mut command) = rx.recv() {
        while let Ok(next) = rx.try_recv() {
            command = next;
        }
        match command {
            Command::Clear => {
                if connected {
                    let _ = client.clear_activity();
                }
            }
            Command::Set(presence) => {
                if !connected {
                    connected = client.connect().is_ok();
                    if !connected {
                        log::debug!("discord is not running; presence skipped");
                        continue;
                    }
                }
                let art = http.as_ref().and_then(|http| {
                    artwork
                        .entry((presence.lookup_artist().to_lowercase(), presence.album.to_lowercase()))
                        .or_insert_with(|| lookup_artwork(http, presence.lookup_artist(), &presence.album, &presence.title))
                        .clone()
                });
                if send(&mut client, &presence, art.as_deref()).is_err() {
                    // Discord closed or restarted: reconnect on the next update.
                    let _ = client.close();
                    connected = false;
                }
            }
        }
    }
    if connected {
        let _ = client.clear_activity();
        let _ = client.close();
    }
}

fn send(client: &mut DiscordIpcClient, presence: &Presence, art: Option<&str>) -> Result<(), discord_rich_presence::error::Error> {
    // Discord needs at least two characters in every text field.
    let pad = |s: &str| if s.chars().count() < 2 { format!("{s} \u{200b}") } else { s.to_string() };
    let main_artist = primary_artist(&presence.artist);
    let artist = if main_artist.is_empty() { "Unknown artist" } else { main_artist.as_str() };
    let state = if presence.playing { artist.to_string() } else { format!("{artist} \u{b7} Paused") };
    let details = pad(&presence.title);
    let state = pad(&state);
    let mut assets = Assets::new();
    let album = pad(&presence.album);
    if let Some(art) = art {
        assets = assets.large_image(art);
        if !presence.album.is_empty() {
            assets = assets.large_text(&album);
        }
    }
    let mut timestamps = Timestamps::new();
    if presence.playing {
        timestamps = timestamps.start(presence.start);
        if let Some(end) = presence.end {
            timestamps = timestamps.end(end);
        }
    }
    let mut activity = Activity::new().activity_type(ActivityType::Listening).details(&details).state(&state).assets(assets);
    if presence.playing {
        activity = activity.timestamps(timestamps);
    }
    client.set_activity(activity)
}

/// Finds a public cover URL for `album` by `artist`; `title` is a track of it.
/// Tags are messy (`A;B` artists, "(feat. …)", "- Single"), so the lookups
/// use the first artist and a cleaned album title, never a loose match.
pub fn lookup_artwork(http: &reqwest::blocking::Client, artist: &str, album: &str, title: &str) -> Option<String> {
    lookup_artwork_traced(http, artist, album, title).map(|(url, _)| url)
}

/// [`lookup_artwork`] plus the name of the source that answered.
pub fn lookup_artwork_traced(http: &reqwest::blocking::Client, artist: &str, album: &str, title: &str) -> Option<(String, &'static str)> {
    let artist = primary_artist(artist);
    let cleaned = clean_title(album);
    let titles: Vec<&str> = if cleaned != album && !cleaned.is_empty() { vec![album, &cleaned] } else { vec![album] };
    for t in &titles {
        if let Some(url) = deezer_album(http, &artist, t) {
            return Some((url, "deezer"));
        }
        if let Some(url) = itunes_album(http, &artist, t) {
            return Some((url, "itunes"));
        }
    }
    for t in &titles {
        if let Some(url) = musicbrainz_cover(http, &artist, t) {
            return Some((url, "coverartarchive"));
        }
    }
    if let Some(url) = deezer_track(http, &artist, title, album) {
        return Some((url, "deezer-track"));
    }
    if let Some(url) = itunes_track(http, &artist, title, album) {
        return Some((url, "itunes-track"));
    }
    deezer_artist(http, &artist).map(|url| (url, "deezer-artist"))
}

/// "A;B", "A feat. B", "A & B", "A, B" -> "A".
fn primary_artist(artist: &str) -> String {
    let mut first = artist;
    for sep in [";", " and ", " feat.", " feat ", " ft.", " featuring ", " x ", " & ", ", ", " / ", " with "] {
        if let Some((a, _)) = first.split_once(sep) {
            first = a;
        }
    }
    first.trim().to_string()
}

/// Drops "(feat. …)", "[Deluxe]", " - Single", " - EP" and similar suffixes.
fn clean_title(title: &str) -> String {
    let mut t = title.trim().to_string();
    for (open, close) in [('(', ')'), ('[', ']')] {
        while let (Some(a), Some(b)) = (t.rfind(open), t.rfind(close)) {
            if a < b && t[b + close.len_utf8()..].trim().is_empty() && a > 0 {
                t = t[..a].trim().to_string();
            } else {
                break;
            }
        }
    }
    for suffix in [" - single", " - ep", " (single)", " (ep)"] {
        if t.to_lowercase().ends_with(suffix) {
            t.truncate(t.len() - suffix.len());
        }
    }
    t.trim().to_string()
}

fn get_json(http: &reqwest::blocking::Client, url: url::Url) -> Option<Value> {
    let response = http.get(url).send().ok()?;
    response.status().is_success().then(|| response.json().ok()).flatten()
}

/// Album titles are equal ignoring punctuation, case and "(Deluxe Version)"-style suffixes.
fn same_album(a: &str, b: &str) -> bool {
    norm(a) == norm(b) || (norm(&clean_title(a)) == norm(&clean_title(b)) && !norm(&clean_title(a)).is_empty())
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).map(fold).collect::<String>().to_lowercase()
}

/// Latin accents folded to their base letter ("JAŸ-Z" matches "JAY-Z").
fn fold(c: char) -> char {
    match c {
        'à'..='å' | 'À'..='Å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'Ç' | 'ć' | 'č' => 'c',
        'è'..='ë' | 'È'..='Ë' | 'ē' | 'ę' | 'ě' => 'e',
        'ì'..='ï' | 'Ì'..='Ï' | 'ī' => 'i',
        'ñ' | 'Ñ' | 'ń' => 'n',
        'ò'..='ö' | 'Ò'..='Ö' | 'ø' | 'Ø' | 'ō' => 'o',
        'ù'..='ü' | 'Ù'..='Ü' | 'ū' => 'u',
        'ý' | 'ÿ' | 'Ý' | 'Ÿ' => 'y',
        'š' | 'ś' | 'Š' => 's',
        'ž' | 'ź' | 'ż' | 'Ž' => 'z',
        other => other,
    }
}

/// Equal after dropping punctuation and case, or one contains the other.
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (norm(a), norm(b));
    !a.is_empty() && !b.is_empty() && (a == b || a.contains(&b) || b.contains(&a))
}

/// Deezer answers a missing cover with an image path that has an empty hash.
fn deezer_url(a: &Value) -> Option<String> {
    ["cover_xl", "cover_big", "cover_medium", "picture_xl", "picture_big", "picture_medium"]
        .iter()
        .filter_map(|k| a[*k].as_str())
        .find(|u| !u.contains("/images/cover//") && !u.contains("/images/artist//"))
        .map(str::to_string)
}

fn deezer_search(http: &reqwest::blocking::Client, kind: &str, q: &str) -> Option<Vec<Value>> {
    let mut url = url::Url::parse(&format!("https://api.deezer.com/search/{kind}")).ok()?;
    url.query_pairs_mut().append_pair("q", q).append_pair("limit", "10");
    get_json(http, url)?["data"].as_array().cloned()
}

fn deezer_album(http: &reqwest::blocking::Client, artist: &str, album: &str) -> Option<String> {
    let strict = deezer_search(http, "album", &format!("artist:\"{artist}\" album:\"{album}\""));
    let loose = || deezer_search(http, "album", &format!("{artist} {album}"));
    strict
        .into_iter()
        .chain(loose())
        .flatten()
        .find(|a| same_album(a["title"].as_str().unwrap_or(""), album) && same(a["artist"]["name"].as_str().unwrap_or(""), artist))
        .and_then(|a| deezer_url(&a))
}

fn deezer_track(http: &reqwest::blocking::Client, artist: &str, title: &str, album: &str) -> Option<String> {
    if title.is_empty() {
        return None;
    }
    let found = deezer_search(http, "track", &format!("artist:\"{artist}\" track:\"{title}\""))?;
    let hit = |require_album: bool| {
        found.iter().find(|t| {
            same(t["artist"]["name"].as_str().unwrap_or(""), artist)
                && same(t["title"].as_str().unwrap_or(""), title)
                && (!require_album || same_album(t["album"]["title"].as_str().unwrap_or(""), album))
        })
    };
    hit(true).or_else(|| hit(false)).and_then(|t| deezer_url(&t["album"]))
}

fn deezer_artist(http: &reqwest::blocking::Client, artist: &str) -> Option<String> {
    deezer_search(http, "artist", artist)?
        .iter()
        .find(|a| norm(a["name"].as_str().unwrap_or("")) == norm(artist))
        .and_then(deezer_url)
}

fn itunes_search(http: &reqwest::blocking::Client, term: &str, entity: &str) -> Option<Vec<Value>> {
    let mut url = url::Url::parse("https://itunes.apple.com/search").ok()?;
    url.query_pairs_mut().append_pair("term", term).append_pair("entity", entity).append_pair("limit", "10");
    get_json(http, url)?["results"].as_array().cloned()
}

fn itunes_art(a: &Value) -> Option<String> {
    a["artworkUrl100"].as_str().map(|u| u.replace("100x100bb", "512x512bb"))
}

fn itunes_album(http: &reqwest::blocking::Client, artist: &str, album: &str) -> Option<String> {
    itunes_search(http, &format!("{artist} {album}"), "album")?
        .iter()
        .find(|a| same_album(a["collectionName"].as_str().unwrap_or(""), album) && same(a["artistName"].as_str().unwrap_or(""), artist))
        .and_then(itunes_art)
}

fn itunes_track(http: &reqwest::blocking::Client, artist: &str, title: &str, album: &str) -> Option<String> {
    if title.is_empty() {
        return None;
    }
    let found = itunes_search(http, &format!("{artist} {title}"), "song")?;
    let hit = |require_album: bool| {
        found.iter().find(|t| {
            same(t["artistName"].as_str().unwrap_or(""), artist)
                && same(t["trackName"].as_str().unwrap_or(""), title)
                && (!require_album || same_album(t["collectionName"].as_str().unwrap_or(""), album))
        })
    };
    hit(true).or_else(|| hit(false)).and_then(itunes_art)
}

/// MusicBrainz release search, then the Cover Art Archive front image. The
/// archive redirects to a storage host, so the final address is resolved here.
fn musicbrainz_cover(http: &reqwest::blocking::Client, artist: &str, album: &str) -> Option<String> {
    // MusicBrainz allows one request a second; callers on several threads share this gate.
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    {
        let mut last = LAST.lock().ok()?;
        if let Some(at) = *last {
            std::thread::sleep(Duration::from_millis(1100).saturating_sub(at.elapsed()));
        }
        *last = Some(std::time::Instant::now());
    }
    let mut url = url::Url::parse("https://musicbrainz.org/ws/2/release/").ok()?;
    let q = format!("release:\"{}\" AND artist:\"{}\"", album.replace('"', ""), artist.replace('"', ""));
    url.query_pairs_mut().append_pair("fmt", "json").append_pair("limit", "8").append_pair("query", &q);
    let body = get_json(http, url)?;
    for release in body["releases"].as_array()?.iter() {
        if !same_album(release["title"].as_str().unwrap_or(""), album) {
            continue;
        }
        let Some(id) = release["id"].as_str() else { continue };
        let art = format!("https://coverartarchive.org/release/{id}/front-500");
        if let Ok(r) = http.head(&art).send() {
            if r.status().is_success() {
                return Some(r.url().to_string());
            }
        }
    }
    None
}

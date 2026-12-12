//! Discord Rich Presence: mirrors the current song to Discord while the
//! "Discord Rich Presence" setting is on (it is off by default). The IPC and
//! artwork lookups live in `volta_services::discord`.
//!
//! Discord needs an application ID. Create one at
//! <https://discord.com/developers/applications>; its name is what Discord shows
//! after "Listening to". Set it in `DEFAULT_APP_ID`, or override it at run time
//! with the `VOLTA_DISCORD_APP_ID` environment variable.

use std::time::{SystemTime, UNIX_EPOCH};

use volta_logic::storage as keys;
use volta_services::discord::{DiscordPresence, Presence};

use crate::app_state::AppState;

const DEFAULT_APP_ID: &str = "1550425673837846558";

#[derive(Default)]
pub struct Discord {
    handle: Option<DiscordPresence>,
    /// (song id, playing, start second) last sent, so unchanged state is not resent.
    sent: Option<(String, bool, i64)>,
}

fn app_id() -> Option<String> {
    let id = std::env::var("VOLTA_DISCORD_APP_ID").unwrap_or_else(|_| DEFAULT_APP_ID.to_string());
    let id = id.trim();
    (!id.is_empty()).then(|| id.to_string())
}

impl AppState {
    /// Starts or stops presence to match the setting, then publishes the
    /// current song when it, the play state, or the position (a seek) changed.
    pub fn sync_discord_presence(&mut self, cx: &mut gpui::Context<Self>) {
        let enabled = self.storage.get(keys::DISCORD_PRESENCE_KEY) == "true";
        if !enabled {
            // Dropping the handle clears the presence and stops its thread.
            if let Some(handle) = self.discord.handle.take() {
                handle.clear();
            }
            self.discord.sent = None;
            return;
        }
        if self.discord.handle.is_none() {
            let Some(id) = app_id() else {
                log::warn!("discord presence is on but no application id is set (VOLTA_DISCORD_APP_ID)");
                return;
            };
            self.discord.handle = Some(DiscordPresence::start(id));
            self.discord.sent = None;
        }
        let (song, playing, position, duration) = {
            let p = self.player.read(cx);
            (p.current_song().cloned(), p.playing, p.position, p.duration)
        };
        let Some(handle) = self.discord.handle.as_ref() else { return };
        // Nothing playing, or paused: no status at all.
        let song = song.filter(|_| playing);
        let Some(song) = song else {
            if self.discord.sent.take().is_some() {
                handle.clear();
            }
            return;
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let start = now - position.max(0.0) as i64;
        let unchanged = self
            .discord
            .sent
            .as_ref()
            .is_some_and(|(id, was_playing, was_start)| *id == song.id && *was_playing == playing && (!playing || (start - was_start).abs() <= 2));
        if unchanged {
            return;
        }
        self.discord.sent = Some((song.id.clone(), playing, start));
        handle.set(Presence {
            title: song.title.clone(),
            artist: song.artist.clone().unwrap_or_default(),
            album_artist: song.album_artist.clone().unwrap_or_default(),
            album: song.album.clone().unwrap_or_default(),
            playing,
            start,
            end: (duration > 0.0).then(|| start + duration as i64),
        });
    }
}

//! Music: the media session (any app that publishes to Windows' media
//! controls — browsers, Spotify, media players), its timeline, and the panel.

pub mod empty;
pub mod lyrics;
pub mod open;
pub mod panel;
pub mod row;
pub mod session;
pub mod song;
pub mod timeline;

/// What the music panel needs to know about the session being shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaSnapshot {
    pub app_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub playing: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    /// When `position_ms` was true, in `GetTickCount64` milliseconds.
    pub updated_at_ms: u64,
    pub rate: f64,
    /// Encoded thumbnail (PNG/JPEG), present when the track has art.
    pub art: Option<std::sync::Arc<Vec<u8>>>,
    /// The player said it can't jump to another place in the track.
    pub no_seek: bool,
    /// Which of the open players this is (`Player::key`).
    pub player: u32,
}

/// One open player, as it stands in the list to choose from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Player {
    /// Its number for as long as it is open; never given to another.
    pub key: u32,
    pub app_id: String,
    pub title: String,
    pub playing: bool,
    /// Stopped and hidden, until it plays again.
    pub closed: bool,
}

/// Things the music panel can ask the session to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MusicAction {
    PlayPause,
    Next,
    Prev,
    /// Seek to a fraction (0..=1) of the track.
    Seek(f32),
    /// Shows that one of the open players.
    Pick(u32),
    /// Silences it and takes it out of Listen until it plays again.
    Close(u32),
    /// Brings back the one just closed; `play`: it was playing.
    Undo { key: u32, play: bool },
    /// Never shows that one's app again.
    Hide(u32),
    /// Goes to the website, or opens it.
    Site(open::Site),
    /// Opens or closes the list of players.
    Players,
    /// Goes to the window, and the tab, it plays in.
    Open,
}

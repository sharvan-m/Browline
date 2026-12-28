//! The Adjust tab: two thick sliders with their names inside them, every
//! switch at once as round buttons, and the sound's device, the battery and
//! Windows' settings underneath. The work
//! runs in lanes (`lanes`) that exist only while the tab is open. A control
//! whose lane has not answered yet stands in its place, still and pale.

use std::sync::Arc;

use windows::Win32::System::SystemInformation::GetTickCount64;

use super::access::AccessItem;
use super::bluetooth;
use super::lanes::{Lane, Service, Shared};
use super::project::{self, ProjectMode};
use super::service::{ControlAction, ControlsState, DetailKind};
use super::system::KEYS_CAST;
use crate::i18n::{tr, trf};
use crate::config::{Rgba, Theme};
use crate::events::AppEvent;
use crate::layout::RectF;
use crate::panels::{Ctx, Panel, PanelId};
use crate::ui::hit::{Action, HitRegion};
use crate::popups::level_color;
use crate::ui::painter::{Align, Painter, TextStyle};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Slider {
    Volume,
    Brightness,
    /// The level of the app in that row of the apps list.
    App(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TileId {
    Wifi,
    Bluetooth,
    Airplane,
    Accessibility,
    EnergySaver,
    LiveCaptions,
    NightLight,
    Hotspot,
    Nearby,
    Cast,
    Project,
    Mic,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CtlAction {
    /// A slider's region; dragging it reports `Slide`.
    Slider(Slider),
    /// Dragged to a fraction; `true` when released.
    Slide(Slider, f32, bool),
    SpeakerMute,
    /// The brightness card's screen chip: the next screen.
    SwitchScreen,
    ShowOutputs,
    PickOutput(usize),
    /// Opens or closes the list of apps with their own levels.
    ShowApps,
    /// Mutes or unmutes one app in the per-app volume list.
    AppMute(usize),
    /// The tile's switch.
    Toggle(TileId),
    /// The tile's › part, or a tile that opens something.
    More(TileId),
    Settings,
    /// Back from an in-island page to the tiles.
    Back,
    Rescan,
    /// The page's "More … settings" link.
    MoreSettings,
    /// The button under an empty page's text (see `detail_help`).
    Help,
    WifiRow(usize),
    BtRow(usize),
    AccessRow(AccessItem),
    ProjectRow(ProjectMode),
    CastRow,
}

/// What sits at the right end of a page row.
#[derive(Clone, Debug, PartialEq)]
pub enum RowControl {
    None,
    Switch(bool),
    Button(&'static str),
}

/// One row of an in-island page (a network, a device, a switch).
#[derive(Clone, Debug, PartialEq)]
pub struct DetailRow {
    pub glyph: char,
    pub title: String,
    pub sub: Option<String>,
    /// Highlighted like Windows' connected or current row.
    pub selected: bool,
    pub control: RowControl,
    pub action: Option<CtlAction>,
}

const WIFI_BARS: [char; 5] = ['\u{E871}', '\u{E872}', '\u{E873}', '\u{E874}', '\u{E701}'];

fn row(glyph: char, title: &str, sub: Option<String>, selected: bool, control: RowControl, action: Option<CtlAction>) -> DetailRow {
    DetailRow { glyph, title: title.to_string(), sub, selected, control, action }
}

fn wifi_rows(st: &ControlsState, pending: Option<&str>) -> Vec<DetailRow> {
    st.networks
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let sub = match (pending == Some(n.ssid.as_str()), n.connected, n.secure) {
                (true, _, _) => tr("Working on it…"),
                (_, true, true) => tr("Connected, secured"),
                (_, true, false) => tr("Connected"),
                (_, false, true) => tr("Secured"),
                (_, false, false) => tr("Open network"),
            };
            let button = if n.connected { tr("Disconnect") } else { tr("Connect") };
            let glyph = WIFI_BARS[usize::from(n.bars.min(4))];
            row(glyph, &n.ssid, Some(sub.into()), n.connected, RowControl::Button(button), Some(CtlAction::WifiRow(i)))
        })
        .collect()
}

fn bt_rows(st: &ControlsState, pending: Option<&str>) -> Vec<DetailRow> {
    st.bt_devices
        .iter()
        .enumerate()
        .map(|(i, d)| {
            // The connected device's battery, when it says.
            // By its address; by name only when no other has the same one.
            let alone = st.bt_devices.iter().filter(|o| o.name == d.name).count() == 1;
            let named = st.bt_connected.as_ref().filter(|(name, _)| alone && *name == d.name).and_then(|(_, pct)| *pct);
            let battery = super::batteries::percent(&d.address).or(named).filter(|_| d.connected);
            let sub = if pending == Some(d.address.as_str()) {
                tr("Working on it…").to_string()
            } else if let Some(pct) = battery {
                format!("{} \u{00B7} {pct}%", tr("Connected"))
            } else if d.connected {
                tr("Connected").to_string()
            } else {
                tr("Paired").to_string()
            };
            let glyph = if d.audio { '\u{E7F6}' } else { '\u{E702}' };
            let (control, action) = if d.audio {
                (RowControl::Button(if d.connected { tr("Disconnect") } else { tr("Connect") }), Some(CtlAction::BtRow(i)))
            } else {
                (RowControl::None, None)
            };
            row(glyph, &d.name, Some(sub), d.connected, control, action)
        })
        .collect()
}

fn access_rows(st: &ControlsState) -> Vec<DetailRow> {
    let a = &st.access;
    [
        (AccessItem::Magnifier, '\u{E71E}', tr("Magnifier"), a.magnifier),
        (AccessItem::ColorFilters, '\u{E790}', tr("Color filters"), a.color_filters),
        (AccessItem::Narrator, '\u{ED1E}', tr("Narrator"), a.narrator),
        (AccessItem::MonoAudio, '\u{E767}', tr("Mono audio"), a.mono_audio),
        (AccessItem::LiveCaptions, '\u{ED1E}', tr("Live captions"), a.live_captions),
        (AccessItem::StickyKeys, '\u{E765}', tr("Sticky keys"), a.sticky_keys),
        (AccessItem::VoiceAccess, '\u{E720}', tr("Voice access"), a.voice_access),
    ]
    .into_iter()
    .filter_map(|(item, glyph, title, on)| {
        let on = on?;
        Some(row(glyph, title, None, false, RowControl::Switch(on), Some(CtlAction::AccessRow(item))))
    })
    .collect()
}

fn project_rows(st: &ControlsState) -> Vec<DetailRow> {
    project::ALL
        .into_iter()
        .map(|m| {
            let glyph = match m {
                ProjectMode::PcOnly => '\u{E7F8}',
                ProjectMode::Duplicate => '\u{EBC6}',
                ProjectMode::Extend => '\u{E7F4}',
                ProjectMode::SecondOnly => '\u{E7F4}',
            };
            row(glyph, project::label(m), None, st.project == Some(m), RowControl::None, Some(CtlAction::ProjectRow(m)))
        })
        .collect()
}

fn cast_rows(st: &ControlsState) -> Vec<DetailRow> {
    st.cast_targets.iter().map(|n| row('\u{EC15}', n, None, false, RowControl::None, Some(CtlAction::CastRow))).collect()
}

/// The rows of an in-island page for the current state.
pub fn detail_rows(kind: DetailKind, st: &ControlsState, pending: Option<&str>) -> Vec<DetailRow> {
    match kind {
        DetailKind::Wifi => wifi_rows(st, pending),
        DetailKind::Bluetooth => bt_rows(st, pending),
        DetailKind::Accessibility => access_rows(st),
        DetailKind::Project => project_rows(st),
        DetailKind::Cast => cast_rows(st),
    }
}

fn detail_title(kind: DetailKind) -> &'static str {
    match kind {
        DetailKind::Wifi => tr("Wi-Fi"),
        DetailKind::Bluetooth => tr("Bluetooth"),
        DetailKind::Accessibility => tr("Accessibility"),
        DetailKind::Project => tr("Project"),
        DetailKind::Cast => tr("Cast"),
    }
}

/// (link text, Windows page) for the page's footer.
fn detail_link(kind: DetailKind) -> (&'static str, &'static str) {
    match kind {
        DetailKind::Wifi => (tr("More Wi-Fi settings"), "ms-settings:network-wifi"),
        DetailKind::Bluetooth => (tr("More Bluetooth settings"), "ms-settings:bluetooth"),
        DetailKind::Accessibility => (tr("More accessibility settings"), "ms-settings:easeofaccess"),
        DetailKind::Project | DetailKind::Cast => (tr("More display settings"), "ms-settings:display"),
    }
}

/// What the page says when it has no rows.
fn detail_empty(kind: DetailKind, st: &ControlsState) -> &'static str {
    match kind {
        DetailKind::Bluetooth if !st.list_ready && st.list_slow => {
            tr("Windows hasn't found your Bluetooth devices. If its own Bluetooth page keeps searching too, Windows can look for the problem.")
        }
        DetailKind::Wifi if !st.list_ready => tr("Looking… Windows may ask for your location first"),
        _ if !st.list_ready => tr("Looking…"),
        DetailKind::Wifi if st.wifi == Some(false) => tr("Wi-Fi is off"),
        DetailKind::Wifi => tr("No networks found"),
        DetailKind::Bluetooth if st.bluetooth == Some(false) => tr("Bluetooth is off"),
        DetailKind::Bluetooth => tr("No paired devices"),
        DetailKind::Cast => tr("No wireless displays found"),
        DetailKind::Accessibility | DetailKind::Project => tr("Not available"),
    }
}

/// Windows' troubleshooters, offered when Windows itself is stuck.
const TROUBLESHOOT: &str = "ms-settings:troubleshoot";

/// A button under the empty page's text: (label, Windows page).
fn detail_help(kind: DetailKind, st: &ControlsState) -> Option<(&'static str, &'static str)> {
    (kind == DetailKind::Bluetooth && !st.list_ready && st.list_slow).then_some((tr("Troubleshoot"), TROUBLESHOOT))
}

fn detail_kind_of(id: TileId) -> Option<DetailKind> {
    Some(match id {
        TileId::Wifi => DetailKind::Wifi,
        TileId::Bluetooth => DetailKind::Bluetooth,
        TileId::Accessibility => DetailKind::Accessibility,
        TileId::Project => DetailKind::Project,
        TileId::Cast => DetailKind::Cast,
        _ => return None,
    })
}

/// How a tile looks: on (accent), off, not on this PC (greyed), or not
/// known yet (in its place, but pale).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TileState {
    On,
    Off,
    Missing,
    Waiting,
}

/// What clicking a tile does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TileKind {
    /// The whole tile switches.
    Switch,
    /// Left part switches, › opens more (Wi-Fi, Bluetooth).
    Split,
    /// Opens something; `true` draws a ›.
    Open(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TileSpec {
    pub id: TileId,
    pub glyph: char,
    pub label: String,
    pub state: TileState,
    pub kind: TileKind,
}

/// Slider updates go out at most this often while dragging (~30 Hz).
const SEND_EVERY_MS: u64 = 33;
const GAP: f32 = 10.0;
/// Between the buttons underneath.
const TILE_GAP: f32 = 8.0;
/// A thick slider, and its corners.
const PILL_H: f32 = 44.0;
const PILL_R: f32 = 16.0;
/// Room for its picture, which mutes or changes the screen.
const PILL_FACE: f32 = 40.0;
/// Room for "100%" at its end.
const PERCENT_W: f32 = 46.0;
/// The round buttons: how many in a row, how large, and the name's line.
const TILE_COLUMNS: usize = 6;
const TILE_ROUND: f32 = 37.0;
const TILE_NAME_H: f32 = 16.0;
const TILE_NAME_GAP: f32 = 3.0;
/// From a long name's first line to its second.
const TILE_NAME_2: f32 = 12.0;
/// No further apart than this, so that a big island keeps them together.
const TILE_MAX_H: f32 = 74.0;
/// The sound's device, the battery and Windows' settings under the tiles.
const FOOT_H: f32 = 30.0;
/// A battery's ring there.
const RING: f32 = 26.0;
/// The button under an empty page's text.
const HELP_W: f32 = 120.0;
const HELP_H: f32 = 28.0;
const ROW_H: f32 = 28.0;
const OUTPUT_ROW_H: f32 = 25.0;
const OUTPUT_GAP: f32 = 2.0;
/// An app's row in the apps list: its name over its slider.
const APP_ROW_H: f32 = 38.0;
/// The button beside the output's that opens the apps list.
const APPS_BTN: f32 = 38.0;
/// The output's button at its widest.
const OUTPUT_W: f32 = 176.0;
const DETAIL_ROW_H: f32 = 42.0;
const HEAD_H: f32 = 30.0;
const WHEEL_STEP: f32 = 42.0;
const DANGER: Rgba = Rgba(0xFF, 0x45, 0x3A, 0xFF);
const ON_ICON: Rgba = Rgba(0x10, 0x10, 0x12, 0xFF);
const GLYPH_MUTE: char = '\u{E74F}';
const GLYPH_VOLUME: [char; 4] = ['\u{E992}', '\u{E993}', '\u{E994}', '\u{E995}'];
const GLYPH_SUN: char = '\u{E706}';
const GLYPH_SWITCH: char = '\u{E8AB}';
const GLYPH_SPEAKERS: char = '\u{E7F5}';
const GLYPH_CHEVRON: char = '\u{E76C}';
const GLYPH_BACK: char = '\u{E72B}';
const GLYPH_APPS: char = '\u{E71D}';
const GLYPH_CHECK: char = '\u{E73E}';
const GLYPH_GEAR: char = '\u{E713}';
const GLYPH_REFRESH: char = '\u{E72C}';
const GLYPH_BOLT: char = '\u{E945}';
const GLYPH_LAPTOP: char = '\u{E7F8}';
const GLYPH_BLUETOOTH: char = '\u{E702}';
const GLYPH_BATTERY_FULL: char = '\u{E83F}';
const GLYPH_BATTERY_0: u32 = 0xE850;
const GLYPH_CHARGING_0: u32 = 0xE85A;
const GLYPH_CHARGING_9: char = '\u{E83E}';
const GLYPH_CHARGING_FULL: char = '\u{EA93}';
/// A charging battery is green, as on a phone; darker on a light theme,
/// where the bright one would be faint.
const CHARGING: Rgba = Rgba(0x34, 0xC7, 0x59, 0xFF);
const CHARGING_ON_LIGHT: Rgba = Rgba(0x24, 0x8A, 0x3D, 0xFF);

/// Whether a slider value goes out now: always on release, otherwise at
/// most every `SEND_EVERY_MS`.
pub fn should_send(last: Option<u64>, now: u64, done: bool) -> bool {
    done || last.is_none_or(|t| now.saturating_sub(t) >= SEND_EVERY_MS)
}

/// How much a notch of the wheel is, as over the dock.
const TURN_STEP: f32 = 0.02;
/// Turns closer together than this are one, and the devices' news wait so
/// long.
const TURN_MS: u64 = 700;

fn whole(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

/// A slider's value after a turn of the wheel: whole notches go from even
/// step to even step, a touchpad's small ones as far as the fingers do.
fn after_turn(v: f32, delta: i32) -> f32 {
    let to = if delta % 120 == 0 {
        let at = v / TURN_STEP;
        let from = if delta > 0 { (at + 0.01).floor() } else { (at - 0.01).ceil() };
        (from + (delta / 120) as f32) * TURN_STEP
    } else {
        v + delta as f32 / 120.0 * TURN_STEP
    };
    to.clamp(0.0, 1.0)
}

/// A fresh state from the service, keeping the value under the pointer so a
/// slider being dragged doesn't jump back.
pub fn merged(mut incoming: ControlsState, dragging: Option<(Slider, f32)>) -> ControlsState {
    match dragging {
        Some((Slider::Volume, v)) => incoming.volume = incoming.volume.map(|(_, m)| (v, m)),
        Some((Slider::Brightness, v)) => incoming.brightness = incoming.brightness.map(|_| v),
        Some((Slider::App(i), v)) => {
            if let Some(a) = incoming.apps.get_mut(i) {
                a.level = v;
            }
        }
        None => {}
    }
    incoming
}

fn switch(v: Option<bool>, waiting: bool) -> TileState {
    match v {
        Some(true) => TileState::On,
        Some(false) => TileState::Off,
        None if waiting => TileState::Waiting,
        None => TileState::Missing,
    }
}

/// The tiles in Windows' order (Microphone last), as the state shows them.
pub fn tiles(st: &ControlsState) -> Vec<TileSpec> {
    // Its battery is the ring under the tiles.
    let named = st.bt_connected.as_ref().map(|(name, _)| (name.clone(), None));
    let t = |id, glyph, label: &str, state, kind| TileSpec { id, glyph, label: label.to_string(), state, kind };
    let wifi_label = st.wifi_name.as_deref().filter(|_| st.wifi == Some(true)).unwrap_or(tr("Wi-Fi"));
    let switch = |v, lane| switch(v, st.waiting.has(lane));
    let captions = Some(st.live_captions).filter(|_| !st.waiting.has(Lane::Switches));
    vec![
        t(TileId::Wifi, '\u{E701}', wifi_label, switch(st.wifi, Lane::Radios), TileKind::Split),
        t(TileId::Bluetooth, '\u{E702}', &bluetooth::tile_label(st.bluetooth, named.as_ref(), tr("Bluetooth")), switch(st.bluetooth, Lane::Radios), TileKind::Split),
        t(TileId::Airplane, '\u{E709}', tr("Airplane mode"), switch(st.airplane, Lane::Radios), TileKind::Switch),
        t(TileId::Accessibility, '\u{E776}', tr("Accessibility"), TileState::Off, TileKind::Open(true)),
        t(TileId::EnergySaver, '\u{EC0A}', tr("Energy saver"), switch(st.energy_saver, Lane::Switches), TileKind::Switch),
        t(TileId::LiveCaptions, '\u{ED1E}', tr("Live captions"), switch(captions, Lane::Switches), TileKind::Switch),
        t(TileId::NightLight, '\u{E708}', tr("Night light"), switch(st.night_light, Lane::Switches), TileKind::Switch),
        t(TileId::Hotspot, '\u{E704}', tr("Mobile hotspot"), switch(st.hotspot, Lane::Hotspot), TileKind::Switch),
        t(TileId::Nearby, '\u{E72D}', tr("Nearby sharing"), switch(st.nearby, Lane::Switches), TileKind::Switch),
        t(TileId::Cast, '\u{EC15}', tr("Cast"), TileState::Off, TileKind::Open(true)),
        t(TileId::Project, '\u{EBC6}', tr("Project"), TileState::Off, TileKind::Open(true)),
        t(TileId::Mic, if st.mic_muted == Some(true) { '\u{EC54}' } else { '\u{E720}' }, tr("Microphone"), switch(st.mic_muted.map(|m| !m), Lane::Sound), TileKind::Switch),
    ]
}

/// What this PC doesn't have goes to the end; the rest keeps its order.
fn present_first(mut all: Vec<TileSpec>) -> Vec<TileSpec> {
    all.sort_by_key(|t| t.state == TileState::Missing);
    all
}

/// The service call for flipping a tile, and the new value to show. None:
/// the PC doesn't have it, or its value isn't known yet.
fn flip(st: &mut ControlsState, id: TileId) -> Option<ControlAction> {
    fn toggle(v: &mut Option<bool>) -> Option<bool> {
        let on = !(*v)?;
        *v = Some(on);
        Some(on)
    }
    Some(match id {
        TileId::Wifi => ControlAction::Wifi(toggle(&mut st.wifi)?),
        TileId::Bluetooth => ControlAction::Bluetooth(toggle(&mut st.bluetooth)?),
        TileId::Airplane => ControlAction::Airplane(toggle(&mut st.airplane)?),
        TileId::NightLight => ControlAction::NightLight(toggle(&mut st.night_light)?),
        TileId::Hotspot => ControlAction::Hotspot(toggle(&mut st.hotspot)?),
        TileId::Nearby => ControlAction::Nearby(toggle(&mut st.nearby)?),
        TileId::EnergySaver => ControlAction::EnergySaver(toggle(&mut st.energy_saver)?),
        TileId::Mic => ControlAction::MicMute(toggle(&mut st.mic_muted)?),
        TileId::LiveCaptions if st.waiting.has(Lane::Switches) => return None,
        TileId::LiveCaptions => {
            st.live_captions = !st.live_captions;
            ControlAction::LiveCaptions(st.live_captions)
        }
        TileId::Accessibility | TileId::Cast | TileId::Project => return None,
    })
}

fn percent(v: f32) -> String {
    format!("{}%", (v.clamp(0.0, 1.0) * 100.0).round() as i32)
}

pub(crate) fn volume_glyph(level: f32, muted: bool) -> char {
    if muted || level <= 0.0 {
        return GLYPH_MUTE;
    }
    GLYPH_VOLUME[((level * 3.0).ceil() as usize).min(3)]
}

pub(crate) fn battery_glyph(pct: u8, charging: bool) -> char {
    let tenth = ((f32::from(pct) / 10.0).round() as u32).min(10);
    let pick = |base: u32| char::from_u32(base + tenth).unwrap_or(GLYPH_BATTERY_FULL);
    match (charging, tenth) {
        (false, 10) => GLYPH_BATTERY_FULL,
        (false, _) => pick(GLYPH_BATTERY_0),
        (true, 10) => GLYPH_CHARGING_FULL,
        (true, 9) => GLYPH_CHARGING_9,
        (true, _) => pick(GLYPH_CHARGING_0),
    }
}

/// The battery icon's colour: green while it charges, else the text's.
pub(crate) fn battery_color(charging: bool, theme: &Theme) -> Rgba {
    let Rgba(r, g, b, _) = theme.text;
    // Dark text means a light theme.
    let on_light = 0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b) < 128.0;
    match (charging, on_light) {
        (false, _) => theme.text,
        (true, false) => CHARGING,
        (true, true) => CHARGING_ON_LIGHT,
    }
}

fn tick_ms() -> u64 {
    unsafe { GetTickCount64() }
}

fn fade(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

pub struct ControlsPanel {
    shared: Arc<Shared>,
    service: Option<Service>,
    open: bool,
    state: ControlsState,
    /// It opened before everything was known: what turns out to be missing
    /// stays in its place until the next time, rather than making the
    /// others jump.
    still: bool,
    dragging: Option<(Slider, f32)>,
    last_send: Option<u64>,
    /// Volume and brightness as they stand now, for the wheel.
    pills: Vec<(RectF, Slider)>,
    /// What the wheel turns, how far it is (finer than what goes out), and
    /// when it last did.
    turning: Option<(Slider, f32, u64)>,
    outputs_open: bool,
    outputs_scroll: f32,
    apps_open: bool,
    apps_scroll: f32,
    detail: Option<DetailKind>,
    detail_scroll: f32,
    /// A network or device being connected (cleared by the next state).
    pending: Option<String>,
}

impl ControlsPanel {
    pub fn new() -> Self {
        Self::with(Shared::global())
    }

    pub fn with(shared: Arc<Shared>) -> Self {
        ControlsPanel {
            shared,
            service: None,
            open: false,
            state: ControlsState::unknown(),
            still: false,
            dragging: None,
            last_send: None,
            pills: Vec::new(),
            turning: None,
            outputs_open: false,
            outputs_scroll: 0.0,
            apps_open: false,
            apps_scroll: 0.0,
            detail: None,
            detail_scroll: 0.0,
            pending: None,
        }
    }

    fn act(&self, a: ControlAction) {
        if let Some(s) = &self.service {
            s.act(a);
        }
    }

    fn slide(&mut self, s: Slider, f: f32, done: bool) -> bool {
        let st = &mut self.state;
        let action = match s {
            Slider::Volume => match st.volume {
                Some((_, muted)) => {
                    st.volume = Some((f, muted && f <= 0.0));
                    ControlAction::Volume(f)
                }
                None => return false,
            },
            Slider::Brightness if st.brightness.is_none() => return false,
            Slider::Brightness => {
                st.brightness = Some(f);
                ControlAction::Brightness(f)
            }
            Slider::App(i) => {
                let Some(a) = st.apps.get_mut(i) else { return false };
                (a.level, a.muted) = (f, a.muted && f <= 0.0);
                ControlAction::AppVolume(a.key.clone(), f)
            }
        };
        self.dragging = (!done).then_some((s, f));
        let now = tick_ms();
        if should_send(self.last_send, now, done) {
            self.act(action);
            self.last_send = if done { None } else { Some(now) };
        }
        true
    }

    /// The wheel turned by `delta` (positive: more) at a point; None when
    /// neither volume nor brightness is there. True: draw again.
    pub fn turn(&mut self, x: f32, y: f32, delta: i32) -> Option<bool> {
        let s = self.pills.iter().find(|(r, _)| r.contains(x, y))?.1;
        Some(self.turn_slider(s, delta, tick_ms()))
    }

    fn turn_slider(&mut self, s: Slider, delta: i32, now: u64) -> bool {
        let (level, muted) = match s {
            Slider::Volume => self.state.volume,
            _ => self.state.brightness.map(|b| (b, false)),
        }
        .unwrap_or_default();
        if self.dragging.is_some() || delta == 0 {
            return false;
        }
        let from = self.turning.filter(|t| t.0 == s && now.saturating_sub(t.2) < TURN_MS).map_or(level, |t| t.1);
        let to = after_turn(from, delta);
        self.turning = Some((s, to, now));
        // Whole percents go out, and only new ones; the lane takes the last
        // of those that came while it was busy.
        let to = whole(to);
        if to == whole(level) && !(muted && delta > 0) {
            return false;
        }
        self.slide(s, to, true)
    }

    /// The slider in someone's hand, and its value: news of the devices are
    /// older than that.
    fn held(&self, now: u64) -> Option<(Slider, f32)> {
        self.dragging.or_else(|| self.turning.filter(|t| now.saturating_sub(t.2) < TURN_MS).map(|t| (t.0, whole(t.1))))
    }

    fn pick_output(&mut self, i: usize) -> bool {
        self.outputs_open = false;
        let st = &mut self.state;
        let Some(id) = st.outputs.get(i).map(|o| o.id.clone()) else { return true };
        for (n, o) in st.outputs.iter_mut().enumerate() {
            o.default = n == i;
        }
        self.act(ControlAction::OutputDevice(id));
        true
    }

    fn draw_volume(&self, p: &mut Painter, r: RectF, st: &ControlsState, hits: &mut Vec<HitRegion>) {
        let (level, muted) = st.volume.unwrap_or((0.0, false));
        let has = st.volume.is_some();
        // Not known yet: no value, but its room is kept.
        let waiting = !has && st.waiting.has(Lane::Sound);
        let glyph = if waiting { GLYPH_VOLUME[3] } else { volume_glyph(level, muted) };
        let value = if waiting { Some(String::new()) } else { has.then(|| percent(level)) };
        let words = Pill { glyph, name: tr("Volume"), more: None, value };
        draw_pill(p, r, level, has && !muted, &words);
        if has {
            slider_hit(r, Slider::Volume, hits);
            hits.push(HitRegion { rect: RectF { w: PILL_FACE, ..r }, action: Action::Ctl(CtlAction::SpeakerMute), drag: false });
        }
    }

    fn draw_brightness(&self, p: &mut Painter, r: RectF, st: &ControlsState, hits: &mut Vec<HitRegion>) {
        let has = st.brightness.is_some();
        // With more than one screen it names the one it changes; a click on
        // that goes on to the next.
        let screen = st.screen.filter(|_| st.screens > 1).map(screen_name);
        let waiting = !has && st.waiting.has(Lane::Screen);
        let name = if has || waiting { tr("Brightness") } else { tr("Not adjustable on this screen") };
        let words = Pill { glyph: GLYPH_SUN, name, more: screen.as_deref(), value: if waiting { Some(String::new()) } else { st.brightness.map(percent) } };
        draw_pill(p, r, st.brightness.unwrap_or(0.0), true, &words);
        if has {
            slider_hit(r, Slider::Brightness, hits);
        }
        if screen.is_some() {
            hits.push(HitRegion { rect: screen_part(r), action: Action::Ctl(CtlAction::SwitchScreen), drag: false });
        }
    }

    fn draw_outputs(&mut self, p: &mut Painter, r: RectF, st: &ControlsState, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        card(p, r);
        let head = RectF { x: r.x + 8.0, y: r.y + 5.0, w: r.w - 16.0, h: 24.0 };
        p.icon(GLYPH_BACK, RectF { w: 24.0, ..head }, 11.0, theme.text);
        let t = TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() };
        p.text(tr("Sound output"), RectF { x: head.x + 28.0, w: head.w - 28.0, ..head }, &t);
        hits.push(HitRegion { rect: head, action: Action::Ctl(CtlAction::ShowOutputs), drag: false });
        let list_y = head.y + head.h + 3.0;
        let list = RectF { x: r.x + 6.0, y: list_y, w: r.w - 12.0, h: (r.y + r.h - 4.0 - list_y).max(0.0) };
        let step = OUTPUT_ROW_H + OUTPUT_GAP;
        let total = if st.outputs.is_empty() { 0.0 } else { st.outputs.len() as f32 * step - OUTPUT_GAP };
        self.outputs_scroll = self.outputs_scroll.clamp(0.0, (total - list.h).max(0.0));
        crate::ui::scroll::report(list, self.outputs_scroll, total, false, WHEEL_STEP);
        let first_hit = hits.len();
        p.push_clip(list);
        let mut y = list.y - self.outputs_scroll;
        for (i, o) in st.outputs.iter().enumerate() {
            let row = RectF { x: list.x, y, w: list.w, h: OUTPUT_ROW_H };
            if row.y + row.h >= list.y && row.y <= list.y + list.h {
                if o.default {
                    p.round_rect(row, 9.0, fade(theme.accent, 0x30));
                }
                let s = TextStyle { size: 12.5, weight: if o.default { 600 } else { 400 }, color: theme.text, ..TextStyle::default() };
                p.text(&o.name, RectF { x: row.x + 10.0, w: row.w - 38.0, ..row }, &s);
                if o.default {
                    p.icon(GLYPH_CHECK, RectF { x: row.x + row.w - 28.0, w: 24.0, ..row }, 11.0, theme.accent);
                }
                hits.push(HitRegion { rect: row, action: Action::Ctl(CtlAction::PickOutput(i)), drag: false });
            }
            y += step;
        }
        p.pop_clip();
        clip_hits(hits, first_hit, list);
    }

    /// Each app playing sound, with its own level (in place of the cards).
    fn draw_apps(&mut self, p: &mut Painter, r: RectF, st: &ControlsState, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        card(p, r);
        let head = RectF { x: r.x + 8.0, y: r.y + 6.0, w: r.w - 16.0, h: 26.0 };
        p.icon(GLYPH_BACK, RectF { w: 24.0, ..head }, 11.0, theme.text);
        let t = TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() };
        p.text(tr("Volume per app"), RectF { x: head.x + 28.0, w: head.w - 28.0, ..head }, &t);
        hits.push(HitRegion { rect: head, action: Action::Ctl(CtlAction::ShowApps), drag: false });
        let body = RectF { x: r.x + 14.0, y: head.y + head.h + 4.0, w: r.w - 28.0, h: (r.h - head.h - 14.0).max(0.0) };
        if st.apps.is_empty() && !st.waiting.has(Lane::Sound) {
            let t = TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() };
            return p.text(tr("No app is playing sound"), RectF { h: ROW_H, ..body }, &t);
        }
        let total = st.apps.len() as f32 * APP_ROW_H;
        self.apps_scroll = self.apps_scroll.clamp(0.0, (total - body.h).max(0.0));
        crate::ui::scroll::report(RectF { x: r.x + 4.0, w: r.w - 8.0, ..body }, self.apps_scroll, total, false, WHEEL_STEP);
        let name = TextStyle { size: 11.0, color: theme.text, ..TextStyle::default() };
        let first_hit = hits.len();
        p.push_clip(RectF { x: r.x + 4.0, w: r.w - 8.0, ..body });
        let mut y = body.y - self.apps_scroll;
        for (i, a) in st.apps.iter().enumerate() {
            if y + APP_ROW_H >= body.y && y <= body.y + body.h {
                p.text(&a.name, RectF { x: body.x, y, w: body.w, h: 16.0 }, &name);
                let (mute, bar) = app_row_rects(body, y);
                let tint = if a.muted { theme.subtext } else { theme.text };
                p.icon(volume_glyph(a.level, a.muted), mute, 12.0, tint);
                hits.push(HitRegion { rect: mute, action: Action::Ctl(CtlAction::AppMute(i)), drag: false });
                draw_slider(p, bar, a.level, !a.muted, Slider::App(i), true, hits);
            }
            y += APP_ROW_H;
        }
        p.pop_clip();
        clip_hits(hits, first_hit, body);
    }

    /// Under the tiles: where the sound goes and the levels of the apps at the
    /// left, the battery and Windows' settings at the right.
    fn draw_footer(&self, p: &mut Painter, r: RectF, st: &ControlsState, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let ground = fade(theme.text, 0x14);
        let none = if st.waiting.has(Lane::Sound) { "" } else { tr("No output device") };
        let name = st.outputs.iter().find(|o| o.default).map_or(none, |o| o.name.as_str());
        let t = TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() };
        let more = st.outputs.len() > 1;
        let side = 36.0 + if more { 26.0 } else { 14.0 };
        // Drawn before the name was known, it keeps its width.
        let w = if self.still { OUTPUT_W } else { (p.text_width(name, &t).ceil() + side).min(OUTPUT_W) };
        let out = RectF { w, ..r };
        p.round_rect(out, r.h / 2.0, ground);
        p.icon(GLYPH_SPEAKERS, RectF { x: out.x + 10.0, w: 20.0, ..out }, 13.0, theme.subtext);
        p.text(name, RectF { x: out.x + 36.0, w: out.w - side, ..out }, &t);
        if more {
            p.icon(GLYPH_CHEVRON, RectF { x: out.x + out.w - 24.0, w: 16.0, ..out }, 9.0, theme.subtext);
            hits.push(HitRegion { rect: out, action: Action::Ctl(CtlAction::ShowOutputs), drag: false });
        }
        let apps = RectF { x: out.x + out.w + TILE_GAP, w: APPS_BTN, ..r };
        p.round_rect(apps, r.h / 2.0, ground);
        p.icon(GLYPH_APPS, apps, 13.0, theme.text);
        hits.push(HitRegion { rect: apps, action: Action::Ctl(CtlAction::ShowApps), drag: false });

        let gear = RectF { x: r.x + r.w - APPS_BTN, w: APPS_BTN, ..r };
        p.round_rect(gear, r.h / 2.0, ground);
        p.icon(GLYPH_GEAR, gear, 14.0, theme.text);
        hits.push(HitRegion { rect: gear, action: Action::Ctl(CtlAction::Settings), drag: false });
        let mut end = gear.x - TILE_GAP;
        // Batteries as rings: the PC's, and the connected device's.
        let mine = st.battery.map(|(pct, plugged)| (if plugged { GLYPH_BOLT } else { GLYPH_LAPTOP }, pct, plugged));
        let theirs = st.bt_connected.as_ref().filter(|_| st.bluetooth == Some(true)).and_then(|(_, pct)| *pct).map(|pct| (GLYPH_BLUETOOTH, pct, false));
        for (glyph, pct, plugged) in [mine, theirs].into_iter().flatten() {
            let words = format!("{pct}%");
            let w = p.text_width(&words, &t).ceil() + 2.0;
            let color = level_color(pct, plugged, theme.accent, &theme);
            end -= w + RING + 7.0;
            let ring = RectF { x: end, y: r.y + (r.h - RING) / 2.0, w: RING, h: RING };
            p.ring(ring, f32::from(pct) / 100.0, 2.6, color);
            p.icon(glyph, ring, 11.0, if plugged { color } else { theme.text });
            p.text(&words, RectF { x: end + RING + 7.0, w, ..r }, &t);
            end -= 12.0;
        }
        if let Some(e) = &st.error {
            let x = apps.x + apps.w + 12.0;
            p.text(tr(e), RectF { x, w: (end - 8.0 - x).max(0.0), ..r }, &TextStyle { size: 11.0, color: DANGER, ..TextStyle::default() });
        }
    }

    fn open_detail(&mut self, kind: DetailKind) -> bool {
        self.detail = Some(kind);
        self.detail_scroll = 0.0;
        self.pending = None;
        self.act(ControlAction::Detail(Some(kind)));
        true
    }

    fn close_detail(&mut self) -> bool {
        self.detail = None;
        self.pending = None;
        self.act(ControlAction::Detail(None));
        true
    }

    fn toggle_app_mute(&mut self, i: usize) -> bool {
        let st = &mut self.state;
        let Some(app) = st.apps.get_mut(i) else { return false };
        app.muted = !app.muted;
        let a = ControlAction::AppMute(app.key.clone(), app.muted);
        self.act(a);
        true
    }

    /// A row click on an in-island page.
    fn row_action(&mut self, a: &CtlAction) -> bool {
        let st = &mut self.state;
        let out = match a {
            CtlAction::WifiRow(i) => st.networks.get(*i).map(|n| {
                self.pending = Some(n.ssid.clone());
                if n.connected { ControlAction::WifiDisconnect } else { ControlAction::WifiConnect(n.clone()) }
            }),
            CtlAction::BtRow(i) => st.bt_devices.get(*i).filter(|d| d.audio).map(|d| {
                self.pending = Some(d.address.clone());
                ControlAction::BtConnect(d.address.clone(), !d.connected)
            }),
            CtlAction::AccessRow(item) => {
                let a = &mut st.access;
                let slot = match item {
                    AccessItem::Magnifier => &mut a.magnifier,
                    AccessItem::ColorFilters => &mut a.color_filters,
                    AccessItem::Narrator => &mut a.narrator,
                    AccessItem::MonoAudio => &mut a.mono_audio,
                    AccessItem::LiveCaptions => &mut a.live_captions,
                    AccessItem::StickyKeys => &mut a.sticky_keys,
                    AccessItem::VoiceAccess => &mut a.voice_access,
                };
                slot.map(|on| {
                    *slot = Some(!on);
                    ControlAction::Access(*item, !on)
                })
            }
            CtlAction::ProjectRow(m) => {
                st.project = Some(*m);
                Some(ControlAction::Project(*m))
            }
            CtlAction::CastRow => Some(ControlAction::Keys(KEYS_CAST)),
            _ => None,
        };
        match out {
            Some(c) => {
                self.act(c);
                true
            }
            None => false,
        }
    }

    fn draw_detail(&mut self, p: &mut Painter, area: RectF, kind: DetailKind, st: &ControlsState, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let head = RectF { h: HEAD_H, ..area };
        let back = RectF { w: 30.0, ..head };
        p.round_rect(back, 10.0, fade(theme.text, 0x10));
        p.icon(GLYPH_BACK, back, 11.0, theme.text);
        hits.push(HitRegion { rect: back, action: Action::Ctl(CtlAction::Back), drag: false });
        let t = TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() };
        p.text(detail_title(kind), RectF { x: head.x + 40.0, w: 200.0, ..head }, &t);
        let radio = match kind {
            DetailKind::Wifi => Some((TileId::Wifi, st.wifi)),
            DetailKind::Bluetooth => Some((TileId::Bluetooth, st.bluetooth)),
            _ => None,
        };
        if let Some((id, Some(on))) = radio {
            let sw = RectF { x: head.x + head.w - 44.0, y: head.y + 5.0, w: 40.0, h: 20.0 };
            draw_switch(p, sw, on);
            hits.push(HitRegion { rect: sw, action: Action::Ctl(CtlAction::Toggle(id)), drag: false });
        }

        let foot = RectF { y: area.y + area.h - FOOT_H, h: FOOT_H, ..area };
        let (link, _) = detail_link(kind);
        let lt = TextStyle { size: 12.5, color: theme.text, ..TextStyle::default() };
        let lr = RectF { x: foot.x + 4.0, w: (p.text_width(link, &lt).ceil() + 4.0).min(foot.w * 0.6), ..foot };
        p.text(link, lr, &lt);
        hits.push(HitRegion { rect: lr, action: Action::Ctl(CtlAction::MoreSettings), drag: false });
        if let Some(e) = &st.error {
            let et = TextStyle { size: 11.0, color: DANGER, align: Align::Right, ..TextStyle::default() };
            let x = lr.x + lr.w + 12.0;
            p.text(tr(e), RectF { x, w: foot.x + foot.w - 36.0 - x, ..foot }, &et);
        }
        if matches!(kind, DetailKind::Wifi | DetailKind::Bluetooth | DetailKind::Cast) {
            let rr = RectF { x: foot.x + foot.w - 26.0, w: 26.0, ..foot };
            p.icon(GLYPH_REFRESH, rr, 12.0, theme.subtext);
            hits.push(HitRegion { rect: rr, action: Action::Ctl(CtlAction::Rescan), drag: false });
        }

        let list = RectF { y: head.y + head.h + 8.0, h: foot.y - head.y - head.h - 14.0, ..area };
        let rows = detail_rows(kind, st, self.pending.as_deref());
        if rows.is_empty() {
            let et = TextStyle { size: 12.5, color: theme.subtext, align: Align::Center, ellipsis: false, ..TextStyle::default() };
            let Some((label, _)) = detail_help(kind, st) else { return p.text(detail_empty(kind, st), list, &et) };
            let words = RectF { x: list.x + 24.0, w: list.w - 48.0, h: list.h - HELP_H - 8.0, ..list };
            p.text(detail_empty(kind, st), words, &et);
            let help = TextStyle { size: 12.5, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
            let w = (p.text_width(label, &help).ceil() + 32.0).clamp(HELP_W, list.w);
            let b = RectF { x: list.x + (list.w - w) / 2.0, y: words.y + words.h, w, h: HELP_H };
            p.round_rect(b, HELP_H / 2.0, fade(theme.text, 0x18));
            p.text(label, b, &help);
            hits.push(HitRegion { rect: b, action: Action::Ctl(CtlAction::Help), drag: false });
            return;
        }
        let total = rows.len() as f32 * (DETAIL_ROW_H + 4.0);
        self.detail_scroll = self.detail_scroll.clamp(0.0, (total - list.h).max(0.0));
        crate::ui::scroll::report(list, self.detail_scroll, total, false, WHEEL_STEP);
        let first_hit = hits.len();
        p.push_clip(list);
        let mut y = list.y - self.detail_scroll;
        for r in &rows {
            let rr = RectF { x: list.x, y, w: list.w, h: DETAIL_ROW_H };
            if rr.y + rr.h >= list.y && rr.y <= list.y + list.h {
                draw_row(p, rr, r, hits);
            }
            y += DETAIL_ROW_H + 4.0;
        }
        p.pop_clip();
        // Rows scrolled out of view must not take clicks.
        let tail: Vec<HitRegion> = hits.split_off(first_hit);
        hits.extend(tail.into_iter().filter(|h| h.rect.y + h.rect.h > list.y && h.rect.y < list.y + list.h));
    }

    /// How high it is beside the dock (`draw_tall`): two sliders one over
    /// the other, three rows of four switches and the foot.
    pub const TALL: f32 = 2.0 * PILL_H + GAP + 14.0 + 3.0 * TILE_MAX_H + 12.0 + FOOT_H;

    /// The height it needs now: an open list only that of its rows.
    pub fn tall(&self) -> f32 {
        if self.detail.is_some() {
            return Self::TALL;
        }
        let st = &self.state;
        let list = if self.apps_open {
            40.0 + if st.apps.is_empty() { ROW_H } else { st.apps.len() as f32 * APP_ROW_H + 6.0 }
        } else if self.outputs_open {
            40.0 + st.outputs.len().max(1) as f32 * (OUTPUT_ROW_H + OUTPUT_GAP)
        } else {
            return Self::TALL;
        };
        (list + GAP + FOOT_H).min(Self::TALL)
    }

    /// The same as the tab, for a narrow panel.
    pub fn draw_tall(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        if self.detail.is_some() || self.apps_open || self.outputs_open {
            return self.draw_all(p, area, hits);
        }
        let st = self.state.clone();
        let volume = RectF { h: PILL_H, ..area };
        let brightness = RectF { y: volume.y + PILL_H + GAP, ..volume };
        self.pills = pills(volume, brightness, &st);
        self.draw_volume(p, volume, &st, hits);
        self.draw_brightness(p, brightness, &st, hits);
        let foot = RectF { y: area.y + area.h - FOOT_H, h: FOOT_H, ..area };
        let y = brightness.y + PILL_H + 14.0;
        self.draw_tiles(p, RectF { y, h: foot.y - 12.0 - y, ..area }, &st, 4, hits);
        self.draw_footer(p, foot, &st, hits);
    }

    /// Looks at the devices from now on; the news come as `AppEvent::Controls`.
    pub fn start(&mut self, tx: &crate::events::EventSender) {
        self.open = true;
        if self.service.is_none() {
            self.state = self.shared.state();
            self.still = self.state.waiting.any();
            self.service = Some(Service::start(&self.shared, tx));
        }
    }

    fn draw_tiles(&self, p: &mut Painter, r: RectF, st: &ControlsState, columns: usize, hits: &mut Vec<HitRegion>) {
        let all = if self.still { tiles(st) } else { present_first(tiles(st)) };
        for (t, cell) in all.iter().zip(tile_cells(r, all.len(), columns)) {
            draw_tile(p, cell, t, hits);
        }
    }
}

/// An on/off switch: a block at one end of a frame.
fn draw_switch(p: &mut Painter, r: RectF, on: bool) {
    let theme = p.theme.clone();
    let w = r.w / 2.0;
    if on {
        p.round_rect(r, r.h / 2.0, fade(theme.accent, 0x50));
        p.round_rect(RectF { x: r.x + w, w, ..r }, r.h / 2.0, theme.accent);
    } else {
        p.round_rect(r, r.h / 2.0, fade(theme.text, 0x1C));
        p.round_rect(RectF { w, ..r }, r.h / 2.0, theme.subtext);
    }
}

fn draw_row(p: &mut Painter, r: RectF, row: &DetailRow, hits: &mut Vec<HitRegion>) {
    let theme = p.theme.clone();
    let bg = if row.selected { fade(theme.text, 0x18) } else { fade(theme.text, 0x0C) };
    p.round_rect(r, 10.0, bg);
    if row.selected {
        p.round_rect(RectF { x: r.x + 2.0, y: r.y + 8.0, w: 3.0, h: r.h - 16.0 }, 1.5, theme.accent);
    }
    p.icon(row.glyph, RectF { x: r.x + 8.0, w: 30.0, ..r }, 14.0, theme.text);
    let right_w = match row.control {
        RowControl::None => 0.0,
        RowControl::Switch(_) => 52.0,
        RowControl::Button(label) => button_w(p, label, r) + 8.0,
    };
    let text_x = r.x + 44.0;
    let text_w = r.w - 44.0 - right_w - 8.0;
    let title = TextStyle { size: 12.5, weight: if row.selected { 700 } else { 600 }, color: theme.text, ..TextStyle::default() };
    match &row.sub {
        Some(sub) => {
            p.text(&row.title, RectF { x: text_x, y: r.y + 4.0, w: text_w, h: 18.0 }, &title);
            let st = TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() };
            p.text(sub, RectF { x: text_x, y: r.y + 21.0, w: text_w, h: 16.0 }, &st);
        }
        None => p.text(&row.title, RectF { x: text_x, w: text_w, ..r }, &title),
    }
    if row.selected && row.control == RowControl::None {
        p.icon(GLYPH_CHECK, RectF { x: r.x + r.w - 30.0, w: 24.0, ..r }, 11.0, theme.accent);
    }
    let Some(action) = &row.action else { return };
    let hit = match row.control {
        RowControl::None => r,
        RowControl::Switch(on) => {
            let sw = RectF { x: r.x + r.w - 50.0, y: r.y + r.h / 2.0 - 10.0, w: 40.0, h: 20.0 };
            draw_switch(p, sw, on);
            r
        }
        RowControl::Button(label) => {
            let w = button_w(p, label, r);
            let b = RectF { x: r.x + r.w - w - 8.0, y: r.y + r.h / 2.0 - 13.0, w, h: 26.0 };
            p.round_rect(b, 8.0, fade(theme.text, 0x1C));
            let bt = button_style(theme.text);
            p.text(label, b, &bt);
            b
        }
    };
    hits.push(HitRegion { rect: hit, action: Action::Ctl(action.clone()), drag: false });
}

fn card(p: &mut Painter, r: RectF) {
    p.card(r);
}

/// Clamps scrolled hit regions vertically to `view` and drops any scrolled out
/// of sight, so rows never steal clicks from the header or footer outside it.
fn clip_hits(hits: &mut Vec<HitRegion>, from: usize, view: RectF) {
    let tail: Vec<HitRegion> = hits.split_off(from);
    hits.extend(tail.into_iter().filter_map(|mut h| {
        let top = h.rect.y.max(view.y);
        let bot = (h.rect.y + h.rect.h).min(view.y + view.h);
        (bot - top >= 6.0).then(|| {
            h.rect.y = top;
            h.rect.h = bot - top;
            h
        })
    }));
}

fn button_style(c: Rgba) -> TextStyle {
    TextStyle { size: 11.0, weight: 600, color: c, align: Align::Center, ..TextStyle::default() }
}

/// A row's button: wide enough for its word, at least 88.
fn button_w(p: &Painter, label: &str, r: RectF) -> f32 {
    (p.text_width(label, &button_style(p.theme.text)).ceil() + 24.0).clamp(88.0, (r.w * 0.4).max(88.0))
}

/// The part of the brightness slider that names the screen.
fn screen_part(r: RectF) -> RectF {
    let w = ((r.w - PILL_FACE - PERCENT_W) * 0.5).max(0.0);
    RectF { x: r.x + r.w - PERCENT_W - w, w, ..r }
}

/// "Built-in screen", "Screen 1", "Screen 2"...
fn screen_name(s: crate::controls::display::Screen) -> String {
    use crate::controls::display::Screen;
    match s {
        Screen::BuiltIn => tr("Built-in screen").into(),
        Screen::External(i) => trf("Screen {}", &[&(i + 1)]),
    }
}

/// Where `n` round buttons go in `r`, each with the room for its name.
fn tile_cells(r: RectF, n: usize, columns: usize) -> Vec<RectF> {
    let rows = n.div_ceil(columns).max(1) as f32;
    let (w, h) = (r.w / columns as f32, (r.h / rows).min(TILE_MAX_H));
    let top = r.y + (r.h - rows * h) / 2.0;
    (0..n).map(|i| RectF { x: r.x + (i % columns) as f32 * w, y: top + (i / columns) as f32 * h, w, h }).collect()
}

/// A name that doesn't fit gets smaller letters, down to a size that can
/// still be read.
fn tile_name(p: &Painter, s: &str, w: f32, st: TextStyle) -> TextStyle {
    let wide = p.text_width(s, &st);
    if wide <= w { st } else { TextStyle { size: (st.size * w / wide).max(9.5), ..st } }
}

/// A name too long for one line, cut at the space that leaves the shortest
/// lines.
fn two_lines<'a>(p: &Painter, s: &'a str, w: f32, st: &TextStyle) -> (&'a str, Option<&'a str>) {
    if p.text_width(s, st) <= w {
        return (s, None);
    }
    let wider = |(a, b): (&str, &str)| p.text_width(a, st).max(p.text_width(b, st));
    let cut = s.match_indices(' ').map(|(i, _)| (&s[..i], s[i + 1..].trim_start())).min_by(|a, b| wider(*a).total_cmp(&wider(*b)));
    cut.map_or((s, None), |(a, b)| (a, Some(b)))
}

/// Volume and brightness side by side.
fn top_pills(top: RectF) -> (RectF, RectF) {
    let w = (top.w - GAP) / 2.0;
    (RectF { w, ..top }, RectF { x: top.x + w + GAP, w, ..top })
}

/// Those of the two that can be changed here.
fn pills(volume: RectF, brightness: RectF, st: &ControlsState) -> Vec<(RectF, Slider)> {
    let all = [(st.volume.is_some(), volume, Slider::Volume), (st.brightness.is_some(), brightness, Slider::Brightness)];
    all.into_iter().filter(|a| a.0).map(|a| (a.1, a.2)).collect()
}

/// What stands inside a thick slider.
struct Pill<'a> {
    glyph: char,
    name: &'a str,
    /// The screen it changes.
    more: Option<&'a str>,
    value: Option<String>,
}

/// A thick slider: filled up to its value, its words in the colour that
/// reads on what is behind them.
fn draw_pill(p: &mut Painter, r: RectF, value: f32, live: bool, words: &Pill) {
    let theme = p.theme.clone();
    p.round_rect(r, PILL_R, fade(theme.text, 0x1C));
    let write = |p: &mut Painter, ink: Rgba| {
        p.icon(words.glyph, RectF { x: r.x + 4.0, w: PILL_FACE - 4.0, ..r }, 16.0, ink);
        let st = TextStyle { size: 12.5, weight: 600, color: ink, ..TextStyle::default() };
        let part = screen_part(r);
        let end = if words.more.is_some() { part.x - 6.0 } else if words.value.is_some() { r.x + r.w - PERCENT_W } else { r.x + r.w - 10.0 };
        let x = r.x + PILL_FACE + 4.0;
        let room = RectF { x, w: (end - x).max(0.0), ..r };
        let st = tile_name(p, words.name, room.w, st);
        p.text(words.name, room, &st);
        if let Some(more) = words.more {
            p.icon(GLYPH_SWITCH, RectF { x: part.x, w: 14.0, ..r }, 10.0, ink);
            p.text(more, RectF { x: part.x + 18.0, w: (part.w - 18.0).max(0.0), ..r }, &TextStyle { size: 11.0, weight: 400, ..st });
        }
        if let Some(v) = &words.value {
            p.text(v, RectF { x: r.x + r.w - PERCENT_W, w: PERCENT_W - 12.0, ..r }, &TextStyle { size: 12.5, weight: 600, color: ink, align: Align::Right, ..TextStyle::default() });
        }
    };
    let off = if words.value.as_ref().is_some_and(|v| !v.is_empty()) { theme.text } else { theme.subtext };
    let split = (r.w * value.clamp(0.0, 1.0)).round();
    p.push_clip(RectF { x: r.x + split, w: r.w - split, ..r });
    write(p, off);
    p.pop_clip();
    if split > 0.0 {
        // Muted, it is only a shade.
        let c = if live { theme.accent } else { fade(theme.text, 0x30) };
        p.push_clip(RectF { w: split, ..r });
        p.round_rect(r, PILL_R, c);
        let ink = if live { p.ink_on(c) } else { theme.text };
        write(p, ink);
        p.pop_clip();
    }
}

fn slider_hit(r: RectF, which: Slider, hits: &mut Vec<HitRegion>) {
    hits.push(HitRegion { rect: r, action: Action::Ctl(CtlAction::Slider(which)), drag: true });
}

fn draw_slider(p: &mut Painter, bar: RectF, value: f32, live: bool, which: Slider, enabled: bool, hits: &mut Vec<HitRegion>) {
    let c = if live { p.theme.accent } else { p.theme.subtext };
    p.slider(bar, value, c);
    if enabled {
        // A taller grab area than the bar; x and width must match the bar.
        let grab = RectF { y: bar.y - 6.0, h: bar.h + 12.0, ..bar };
        hits.push(HitRegion { rect: grab, action: Action::Ctl(CtlAction::Slider(which)), drag: true });
    }
}

/// A round button, filled when it is on, with its name under it. One that
/// opens a page has an arrow after its name; for Wi-Fi and Bluetooth the
/// button switches and the name opens the page.
fn draw_tile(p: &mut Painter, cell: RectF, t: &TileSpec, hits: &mut Vec<HitRegion>) {
    let theme = p.theme.clone();
    let live = matches!(t.state, TileState::On | TileState::Off);
    const ARROW: f32 = 11.0;
    // Its arrow comes with it, so that the name keeps its place.
    let arrow = t.state != TileState::Missing && matches!(t.kind, TileKind::Split | TileKind::Open(true));
    let st = TextStyle { size: 11.0, weight: if t.state == TileState::On { 600 } else { 400 }, ..TextStyle::default() };
    let room = cell.w - 4.0 - if arrow { ARROW } else { 0.0 };
    // A long name goes on in a second line where there is height for one.
    let one = TILE_ROUND + TILE_NAME_GAP + TILE_NAME_H;
    // Its room is kept free in every button, so that a row stays level.
    let spare = if cell.h >= one + TILE_NAME_2 { TILE_NAME_2 } else { 0.0 };
    let (first, rest) = if spare > 0.0 { two_lines(p, &t.label, room, &st) } else { (t.label.as_str(), None) };
    let top = cell.y + ((cell.h - one - spare) / 2.0).max(0.0);
    let face = RectF { x: cell.x + (cell.w - TILE_ROUND) / 2.0, y: top, w: TILE_ROUND, h: TILE_ROUND };
    let (bg, fg) = match t.state {
        TileState::On => (theme.accent, p.ink_on(theme.accent)),
        TileState::Off => (fade(theme.text, 0x1C), theme.text),
        TileState::Waiting => (fade(theme.text, 0x14), fade(theme.subtext, 0x80)),
        TileState::Missing => (fade(theme.text, 0x0A), fade(theme.subtext, 0x60)),
    };
    p.round_rect(face, TILE_ROUND / 2.0, bg);
    if live {
        p.light_as(face, TILE_ROUND / 2.0);
    }
    p.icon(t.glyph, face, 17.0, fg);
    let color = match t.state {
        TileState::On => theme.text,
        TileState::Off => theme.subtext,
        TileState::Waiting => fade(theme.subtext, 0xA0),
        TileState::Missing => fade(theme.subtext, 0x70),
    };
    let longest = match rest {
        Some(r) if p.text_width(r, &st) > p.text_width(first, &st) => r,
        _ => first,
    };
    let st = TextStyle { color, ..tile_name(p, longest, room, st) };
    // The name and its arrow are centred as one.
    let last = rest.unwrap_or(first);
    let w = (p.text_width(last, &st).ceil() + 1.0).min(room);
    let mut line = RectF { x: cell.x + (cell.w - w - if arrow { ARROW } else { 0.0 }) / 2.0, y: face.y + face.h + TILE_NAME_GAP, w, h: TILE_NAME_H };
    let words = line.y;
    if rest.is_some() {
        p.text(first, RectF { x: cell.x, w: cell.w, ..line }, &TextStyle { align: Align::Center, ..st });
        line.y += TILE_NAME_2;
    }
    p.text(last, line, &st);
    if arrow {
        p.icon(GLYPH_CHEVRON, RectF { x: line.x + w + 1.0, w: ARROW - 1.0, ..line }, 7.5, theme.subtext);
    }
    let mut hit = |rect, a| hits.push(HitRegion { rect, action: Action::Ctl(a), drag: false });
    let upper = RectF { x: cell.x + 2.0, y: cell.y, w: cell.w - 4.0, h: words - cell.y };
    let lower = RectF { y: words, h: cell.y + cell.h - words, ..upper };
    let whole = RectF { h: cell.h, ..upper };
    match t.kind {
        TileKind::Split if live => {
            hit(upper, CtlAction::Toggle(t.id));
            hit(lower, CtlAction::More(t.id));
        }
        TileKind::Open(_) => hit(whole, CtlAction::More(t.id)),
        TileKind::Switch if live => hit(whole, CtlAction::Toggle(t.id)),
        _ => {}
    }
}

impl ControlsPanel {
    fn draw_all(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        self.pills.clear();
        let st = self.state.clone();
        if let Some(kind) = self.detail {
            return self.draw_detail(p, area, kind, &st, hits);
        }
        let foot = RectF { y: area.y + area.h - FOOT_H, h: FOOT_H, ..area };
        let body = RectF { h: area.h - FOOT_H - GAP, ..area };
        // An open list has the whole tab to itself.
        if self.apps_open {
            self.draw_apps(p, body, &st, hits);
        } else if self.outputs_open {
            self.draw_outputs(p, body, &st, hits);
        } else {
            let top = RectF { h: PILL_H, ..body };
            let (volume, brightness) = top_pills(top);
            self.pills = pills(volume, brightness, &st);
            self.draw_volume(p, volume, &st, hits);
            self.draw_brightness(p, brightness, &st, hits);
            let y = top.y + top.h + GAP;
            self.draw_tiles(p, RectF { y, h: body.y + body.h - y, ..body }, &st, TILE_COLUMNS, hits);
        }
        self.draw_footer(p, foot, &st, hits);
    }

    /// Does what a click asks; true: draw again.
    pub fn act_on(&mut self, a: &CtlAction) -> bool {
        match a {
            CtlAction::Slider(_) => false,
            CtlAction::Slide(s, f, done) => self.slide(*s, *f, *done),
            CtlAction::ShowOutputs => {
                self.outputs_open = !self.outputs_open;
                if self.outputs_open {
                    // Bring a default device far down the list into view immediately.
                    let idx = self.state.outputs.iter().position(|o| o.default).unwrap_or(0);
                    let step = OUTPUT_ROW_H + OUTPUT_GAP;
                    self.outputs_scroll = if idx >= 5 { (idx.saturating_sub(3)) as f32 * step } else { 0.0 };
                }
                true
            }
            CtlAction::ShowApps => {
                self.apps_open = !self.apps_open;
                self.apps_scroll = 0.0;
                self.outputs_open = false;
                true
            }
            CtlAction::AppMute(i) => self.toggle_app_mute(*i),
            CtlAction::PickOutput(i) => self.pick_output(*i),
            CtlAction::SwitchScreen => {
                self.act(ControlAction::SwitchScreen);
                false
            }
            CtlAction::SpeakerMute => {
                let st = &mut self.state;
                let Some(v) = st.volume.as_mut() else { return false };
                v.1 = !v.1;
                let a = ControlAction::SpeakerMute(v.1);
                self.act(a);
                true
            }
            CtlAction::Toggle(id) => {
                let st = &mut self.state;
                let Some(a) = flip(st, *id) else { return false };
                self.act(a);
                true
            }
            CtlAction::More(id) => {
                match detail_kind_of(*id) {
                    Some(kind) => self.open_detail(kind),
                    None => false,
                }
            }
            CtlAction::Back => self.close_detail(),
            CtlAction::Rescan => {
                self.act(ControlAction::Rescan);
                false
            }
            CtlAction::MoreSettings => {
                if let Some(kind) = self.detail {
                    self.act(ControlAction::Open(detail_link(kind).1));
                }
                false
            }
            CtlAction::Help => {
                let help = self.detail.and_then(|kind| detail_help(kind, &self.state));
                if let Some((_, page)) = help {
                    self.act(ControlAction::Open(page));
                }
                false
            }
            CtlAction::WifiRow(_) | CtlAction::BtRow(_) | CtlAction::AccessRow(_) | CtlAction::ProjectRow(_) | CtlAction::CastRow => {
                self.row_action(a)
            }
            CtlAction::Settings => {
                self.act(ControlAction::Open("ms-settings:"));
                false
            }
        }
    }

    pub fn wheel(&mut self, delta: i32) -> bool {
        let step = delta as f32 / 120.0 * WHEEL_STEP;
        if self.detail.is_some() {
            self.detail_scroll = (self.detail_scroll - step).max(0.0);
            return true;
        }
        if self.outputs_open {
            self.outputs_scroll = (self.outputs_scroll - step).max(0.0);
            return true;
        }
        if self.apps_open {
            self.apps_scroll = (self.apps_scroll - step).max(0.0);
            return true;
        }
        false
    }

    /// News of the devices; true: draw again.
    pub fn take(&mut self, e: &AppEvent) -> bool {
        match e {
            AppEvent::Controls(s) => {
                let before = (self.state.clone(), self.pending.is_some());
                let mut new = self.state.clone();
                for l in Lane::ALL {
                    if !self.service.as_ref().is_some_and(|v| v.is_old(s, l)) {
                        new.take_lane(l, s.clone());
                        if l == Lane::Pages {
                            self.pending = None;
                        }
                    }
                }
                new.error = s.error.clone();
                self.state = merged(new, self.held(tick_ms()));
                self.open && before != (self.state.clone(), self.pending.is_some())
            }
            AppEvent::Volume { level, muted, .. } => {
                self.shared.note(|st| st.volume = Some((*level, *muted)));
                if !matches!(self.held(tick_ms()), Some((Slider::Volume, _))) {
                    self.state.volume = Some((*level, *muted));
                }
                true
            }
            AppEvent::MicMuted(m) => {
                self.shared.note(|st| st.mic_muted = Some(*m));
                self.state.mic_muted = Some(*m);
                true
            }
            AppEvent::Brightness(b) => {
                let level = f32::from(*b) / 100.0;
                self.shared.note(|st| st.brightness = Some(level));
                if !matches!(self.held(tick_ms()), Some((Slider::Brightness, _))) {
                    self.state.brightness = Some(level);
                }
                true
            }
            _ => false,
        }
    }
}

impl Panel for ControlsPanel {
    fn id(&self) -> PanelId {
        PanelId::Controls
    }

    #[cfg(test)]
    fn waits(&self) -> bool {
        self.state.waiting.any()
    }

    /// The first look, if it hasn't been taken yet; openings show what was
    /// there last until something new comes.
    fn on_near(&mut self, ctx: &mut Ctx) {
        self.shared.first_look(ctx.tx);
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.start(ctx.tx);
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        // Dropping the service ends its lanes.
        self.service = None;
        self.open = false;
        self.still = false;
        self.dragging = None;
        self.last_send = None;
        self.pills.clear();
        self.turning = None;
        self.outputs_open = false;
        self.outputs_scroll = 0.0;
        self.apps_open = false;
        self.apps_scroll = 0.0;
        self.detail = None;
        self.pending = None;
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        self.draw_all(p, area, hits);
    }

    fn on_action(&mut self, a: &Action, _ctx: &mut Ctx) -> bool {
        matches!(a, Action::Ctl(a) if self.act_on(a))
    }

    fn smooth_wheel(&self) -> bool {
        true
    }

    fn set_scroll(&mut self, offset: f32) {
        if self.detail.is_some() {
            self.detail_scroll = offset;
        } else if self.apps_open {
            self.apps_scroll = offset;
        } else if self.outputs_open {
            self.outputs_scroll = offset;
        }
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        self.wheel(delta)
    }

    fn on_turn(&mut self, x: f32, y: f32, delta: i32) -> Option<bool> {
        self.turn(x, y, delta)
    }

    fn on_event(&mut self, e: &AppEvent, _ctx: &mut Ctx) -> bool {
        self.take(e)
    }
}

/// Mute glyph and volume slider rects for one row in the per-app volume list.
fn app_row_rects(body: RectF, y: f32) -> (RectF, RectF) {
    let mute = RectF { x: body.x, y: y + 15.0, w: 20.0, h: 20.0 };
    let bar = RectF { x: body.x + 24.0, y: y + 17.0, w: (body.w - 24.0).max(0.0), h: 16.0 };
    (mute, bar)
}

#[cfg(test)]
impl ControlsPanel {
    pub fn now(&self) -> &ControlsState {
        &self.state
    }

    /// With made-up devices, for the pictures.
    pub fn made_up() -> Self {
        let mut c = ControlsPanel::new();
        c.state = ControlsState {
            volume: Some((0.62, false)),
            brightness: Some(0.8),
            bluetooth: Some(true),
            airplane: Some(false),
            energy_saver: Some(false),
            night_light: Some(true),
            hotspot: Some(false),
            nearby: Some(false),
            battery: Some((84, false)),
            bt_connected: Some(("Headphones".into(), Some(72))),
            outputs: [("Speakers", true), ("Headphones", false)].map(|(n, d)| crate::controls::audio::Output { id: n.into(), name: n.into(), default: d }).to_vec(),
            mic_muted: Some(false),
            wifi: Some(true),
            wifi_name: Some("Home".into()),
            apps: [("Browser", 0.8), ("Music", 0.55), ("Chat", 0.3)].map(|(n, l)| crate::controls::audio::AppVolume { key: n.into(), name: n.into(), level: l, muted: false, active: true }).to_vec(),
            ..ControlsState::default()
        };
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_switch_is_there_at_once_in_even_rows() {
        for (w, h) in [(482.0, 124.0), (500.0, 260.0)] {
            let r = super::RectF { x: 14.0, y: 40.0, w, h };
            let cells = super::tile_cells(r, 12, super::TILE_COLUMNS);
            assert_eq!((cells.len(), cells[6].x), (12, cells[0].x));
            for c in &cells {
                assert!(c.h >= super::TILE_ROUND + super::TILE_NAME_GAP + super::TILE_NAME_H && c.h <= super::TILE_MAX_H, "{}", c.h);
                assert!(c.x >= r.x && c.x + c.w <= r.x + r.w + 0.01 && c.y >= r.y && c.y + c.h <= r.y + r.h + 0.01);
            }
        }
    }

    #[test]
    fn a_bluetooth_list_windows_never_gives_offers_its_troubleshooter() {
        let asked = ControlsState { list_ready: false, ..state() };
        assert_eq!(detail_empty(DetailKind::Bluetooth, &asked), "Looking…");
        assert_eq!(detail_help(DetailKind::Bluetooth, &asked), None);
        let slow = ControlsState { list_slow: true, ..asked.clone() };
        assert!(detail_empty(DetailKind::Bluetooth, &slow).starts_with("Windows hasn't found"));
        assert_eq!(detail_help(DetailKind::Bluetooth, &slow), Some(("Troubleshoot", "ms-settings:troubleshoot")));
        // Wi-Fi waits for the location question instead.
        assert_eq!(detail_help(DetailKind::Wifi, &slow), None);
        // A late list replaces it.
        let late = ControlsState { list_ready: true, ..slow };
        assert_eq!(detail_help(DetailKind::Bluetooth, &late), None);
    }

    fn state() -> ControlsState {
        ControlsState {
            volume: Some((0.2, false)),
            mic_muted: Some(false),
            brightness: Some(0.5),
            wifi: Some(true),
            wifi_name: Some("Home".into()),
            bluetooth: Some(false),
            ..ControlsState::default()
        }
    }

    #[test]
    fn slider_values_go_out_at_most_every_33ms_but_always_on_release() {
        assert!(should_send(None, 1000, false));
        assert!(!should_send(Some(1000), 1020, false));
        assert!(should_send(Some(1000), 1033, false));
        assert!(should_send(Some(1000), 1001, true));
    }

    #[test]
    fn incoming_state_keeps_the_value_being_dragged() {
        let got = merged(state(), Some((Slider::Volume, 0.8)));
        assert_eq!(got.volume, Some((0.8, false)));
        assert_eq!(got.brightness, Some(0.5));
        let got = merged(state(), Some((Slider::Brightness, 0.1)));
        assert_eq!(got.brightness, Some(0.1));
        assert_eq!(merged(state(), None), state());
    }

    #[test]
    fn volume_icon_follows_level_and_mute() {
        assert_eq!(volume_glyph(0.5, true), GLYPH_MUTE);
        assert_eq!(volume_glyph(0.0, false), GLYPH_MUTE);
        assert_eq!(volume_glyph(0.1, false), GLYPH_VOLUME[1]);
        assert_eq!(volume_glyph(1.0, false), GLYPH_VOLUME[3]);
    }

    #[test]
    fn tiles_follow_windows_order_without_power_mode() {
        let t = tiles(&state());
        let ids: Vec<TileId> = t.iter().map(|t| t.id).collect();
        assert_eq!(
            ids,
            [
                TileId::Wifi,
                TileId::Bluetooth,
                TileId::Airplane,
                TileId::Accessibility,
                TileId::EnergySaver,
                TileId::LiveCaptions,
                TileId::NightLight,
                TileId::Hotspot,
                TileId::Nearby,
                TileId::Cast,
                TileId::Project,
                TileId::Mic,
            ]
        );
    }

    #[test]
    fn wifi_tile_shows_the_network_name_only_while_on() {
        assert_eq!(tiles(&state())[0].label, "Home");
        let off = ControlsState { wifi: Some(false), ..state() };
        assert_eq!(tiles(&off)[0].label, "Wi-Fi");
        assert_eq!(tiles(&off)[0].state, TileState::Off);
    }

    #[test]
    fn missing_hardware_is_greyed_and_a_flip_does_nothing() {
        let mut st = state();
        assert_eq!(tiles(&st)[7].state, TileState::Missing);
        assert_eq!(flip(&mut st, TileId::Hotspot), None);
        assert_eq!(flip(&mut st, TileId::Bluetooth), Some(ControlAction::Bluetooth(true)));
        assert_eq!(st.bluetooth, Some(true));
        assert_eq!(flip(&mut st, TileId::Mic), Some(ControlAction::MicMute(true)));
    }

    #[test]
    fn wifi_page_puts_the_connected_network_first_with_disconnect() {
        use super::super::wifi::WifiNet;
        let st = ControlsState {
            networks: vec![
                WifiNet { ssid: "Home".into(), bars: 4, secure: true, connected: true },
                WifiNet { ssid: "Cafe".into(), bars: 2, secure: false, connected: false },
            ],
            ..state()
        };
        let rows = detail_rows(DetailKind::Wifi, &st, Some("Cafe"));
        assert_eq!(rows[0].control, RowControl::Button("Disconnect"));
        assert_eq!(rows[0].sub.as_deref(), Some("Connected, secured"));
        assert!(rows[0].selected);
        assert_eq!(rows[1].control, RowControl::Button("Connect"));
        assert_eq!(rows[1].sub.as_deref(), Some("Working on it…"));
        assert_eq!(rows[1].action, Some(CtlAction::WifiRow(1)));
    }

    #[test]
    fn a_connected_bluetooth_device_shows_its_battery_beside_connected() {
        use super::super::bluetooth::BtDevice;
        let dev = |name: &str, connected| BtDevice { address: name.into(), name: name.into(), connected, audio: true };
        let st = ControlsState { bt_devices: vec![dev("Buds", true), dev("Speaker", false)], bt_connected: Some(("Buds".into(), Some(80))), ..state() };
        let rows = detail_rows(DetailKind::Bluetooth, &st, None);
        assert_eq!(rows[0].sub.as_deref(), Some("Connected \u{00B7} 80%"));
        assert_eq!(rows[1].sub.as_deref(), Some("Paired"));
        // Not known yet: just connected.
        let unknown = ControlsState { bt_connected: Some(("Buds".into(), None)), ..st };
        assert_eq!(detail_rows(DetailKind::Bluetooth, &unknown, None)[0].sub.as_deref(), Some("Connected"));
    }

    #[test]
    fn project_page_lists_four_modes_and_marks_the_current_one() {
        let st = ControlsState { project: Some(ProjectMode::Extend), ..state() };
        let rows = detail_rows(DetailKind::Project, &st, None);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows.iter().filter(|r| r.selected).map(|r| r.title.as_str()).collect::<Vec<_>>(), ["Extend"]);
    }

    #[test]
    fn accessibility_page_has_switches_and_skips_missing_items() {
        let mut st = state();
        st.access.magnifier = Some(true);
        st.access.sticky_keys = Some(false);
        let rows = detail_rows(DetailKind::Accessibility, &st, None);
        let got: Vec<(&str, RowControl)> = rows.iter().map(|r| (r.title.as_str(), r.control.clone())).collect();
        assert_eq!(got, [("Magnifier", RowControl::Switch(true)), ("Sticky keys", RowControl::Switch(false))]);
    }

    #[test]
    fn the_more_arrow_opens_a_page_for_wifi_bluetooth_accessibility_cast_and_project() {
        for id in [TileId::Wifi, TileId::Bluetooth, TileId::Accessibility, TileId::Cast, TileId::Project] {
            assert!(detail_kind_of(id).is_some(), "{id:?}");
        }
        assert_eq!(detail_kind_of(TileId::EnergySaver), None);
    }

    #[test]
    fn energy_saver_is_a_switch_that_flips_in_place_not_a_settings_link() {
        let mut st = ControlsState { energy_saver: Some(false), ..state() };
        assert_eq!(tiles(&st)[4].kind, TileKind::Switch);
        assert_eq!(flip(&mut st, TileId::EnergySaver), Some(ControlAction::EnergySaver(true)));
        assert_eq!(st.energy_saver, Some(true));
    }

    #[test]
    fn battery_icon_tracks_level_and_charging() {
        assert_eq!(battery_glyph(100, false), GLYPH_BATTERY_FULL);
        assert_eq!(battery_glyph(83, true), char::from_u32(GLYPH_CHARGING_0 + 8).unwrap());
        assert_eq!(battery_glyph(4, false), char::from_u32(GLYPH_BATTERY_0).unwrap());
    }

    #[test]
    fn a_charging_battery_is_green_on_every_theme() {
        let cfg = crate::config::Config::default();
        for (name, theme) in &cfg.themes {
            assert_eq!(battery_color(false, theme), theme.text, "{name}");
            let want = if name == "light" { CHARGING_ON_LIGHT } else { CHARGING };
            assert_eq!(battery_color(true, theme), want, "{name}");
        }
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_controls() {
        let mut c = ControlsPanel::made_up();
        crate::ui::painter::shot::tab(PanelId::Controls, |p, area, hits| c.draw(p, area, hits));
        let st = &mut c.state;
        (st.volume, st.brightness, st.screens) = (Some((0.3, true)), Some(0.12), 2);
        (st.battery, st.bt_connected) = (Some((58, true)), Some(("Headphones".into(), Some(15))));
        (st.screen, st.hotspot) = (Some(crate::controls::display::Screen::BuiltIn), None);
        crate::ui::painter::shot::tab_as("tab-controls-two", PanelId::Controls, |p, area, hits| c.draw(p, area, hits));
        crate::i18n::set(crate::i18n::Lang::De);
        crate::ui::painter::shot::tab_as("tab-controls-de", PanelId::Controls, |p, area, hits| c.draw(p, area, hits));
        crate::i18n::set(crate::i18n::Lang::En);
    }

    /// A desktop PC on a cable: no radios, battery, microphone or brightness.
    #[test]
    fn a_pc_without_any_of_it_shows_grey_tiles_that_do_nothing() {
        let mut c = ControlsPanel::new();
        c.state = ControlsState { volume: Some((0.4, false)), ..ControlsState::default() };
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("controls-bare", 528, 268, |p| c.draw(p, RectF { x: 0.0, y: 0.0, w: 528.0, h: 268.0 }, &mut hits));
        let has = |a: CtlAction| hits.iter().any(|h| matches!(&h.action, Action::Ctl(b) if *b == a));
        for id in [TileId::Wifi, TileId::Bluetooth, TileId::Airplane, TileId::EnergySaver] {
            assert!(!has(CtlAction::Toggle(id)) && !has(CtlAction::More(id)), "{id:?}");
        }
        assert!(has(CtlAction::Toggle(TileId::LiveCaptions)));
        // What there is fills the first places.
        let order = present_first(tiles(&c.state));
        let ids: Vec<TileId> = order.iter().take(5).map(|t| t.id).collect();
        assert_eq!(ids, [TileId::Accessibility, TileId::LiveCaptions, TileId::Cast, TileId::Project, TileId::Wifi]);
    }

    #[test]
    fn the_sliders_are_alike_and_the_picture_mutes_the_sound() {
        let (v, b) = top_pills(RectF { x: 0.0, y: 0.0, w: 482.0, h: PILL_H });
        assert_eq!((v.h, v.w, b.x - v.x - v.w), (b.h, b.w, GAP));
        let mut c = ControlsPanel::new();
        c.state = state();
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("controls-hits", 500, 218, |p| c.draw(p, RectF { x: 0.0, y: 0.0, w: 500.0, h: 218.0 }, &mut hits));
        let at = |x, y| crate::ui::hit::hit_test(&hits, x, y).map(|h| h.action.clone());
        assert_eq!(at(20.0, 20.0), Some(Action::Ctl(CtlAction::SpeakerMute)));
        assert_eq!(at(120.0, 20.0), Some(Action::Ctl(CtlAction::Slider(Slider::Volume))));
        assert_eq!(at(480.0, 20.0), Some(Action::Ctl(CtlAction::Slider(Slider::Brightness))));
        // Wi-Fi: the button switches, the name opens its networks.
        assert_eq!(at(41.0, 76.0), Some(Action::Ctl(CtlAction::Toggle(TileId::Wifi))));
        assert_eq!(at(41.0, 108.0), Some(Action::Ctl(CtlAction::More(TileId::Wifi))));
    }

    #[test]
    fn the_wheel_turns_the_slider_under_the_pointer_and_nothing_else() {
        let mut c = ControlsPanel::made_up();
        let area = RectF { x: 0.0, y: 0.0, w: 500.0, h: 218.0 };
        crate::ui::painter::shot::take("controls-wheel", 500, 218, |p| c.draw(p, area, &mut Vec::new()));
        let (v, b) = top_pills(RectF { h: PILL_H, ..area });
        // Anywhere on them: the picture, the name, the number.
        for x in [v.x + 5.0, v.x + v.w / 2.0, v.x + v.w - 5.0] {
            assert_eq!(c.turn(x, 20.0, 120), Some(true));
        }
        assert_eq!((c.state.volume, c.state.brightness), (Some((0.68, false)), Some(0.8)));
        assert_eq!(c.turn(b.x + 5.0, 20.0, -240), Some(true));
        assert_eq!((c.state.volume, c.state.brightness), (Some((0.68, false)), Some(0.76)));
        // The switches, and a list over the whole tab, scroll as before.
        assert_eq!(c.turn(41.0, 100.0, 120), None);
        c.act_on(&CtlAction::ShowApps);
        crate::ui::painter::shot::take("controls-wheel", 500, 218, |p| c.draw(p, area, &mut Vec::new()));
        assert_eq!(c.turn(100.0, 20.0, 120), None);
        // A screen that can't be changed.
        let mut c = ControlsPanel::made_up();
        c.state.brightness = None;
        crate::ui::painter::shot::take("controls-wheel", 500, 218, |p| c.draw(p, area, &mut Vec::new()));
        assert_eq!(c.turn(b.x + 5.0, 20.0, 120), None);
        // In a narrow panel they stand one above the other.
        let mut c = ControlsPanel::made_up();
        let tall = RectF { w: 320.0, h: ControlsPanel::TALL, ..area };
        crate::ui::painter::shot::take("controls-wheel", 320, 400, |p| c.draw_tall(p, tall, &mut Vec::new()));
        assert_eq!(c.turn(100.0, PILL_H + GAP + 5.0, 120), Some(true));
        assert_eq!(c.state.brightness, Some(0.82));
    }

    #[test]
    fn notches_are_even_steps_and_a_touchpad_is_smooth_between_0_and_100() {
        let mut c = ControlsPanel::made_up();
        c.state.brightness = Some(0.47);
        let mut turn = |by: i32, t: u64| {
            c.turn_slider(Slider::Brightness, by, t);
            (c.state.brightness.unwrap() * 100.0).round() as i32
        };
        assert_eq!([turn(120, 1000), turn(120, 1100), turn(-120, 1200), turn(-240, 1300)], [48, 50, 48, 44]);
        // Forty small steps are as far as the notch they add up to.
        let path: Vec<i32> = (0..40).map(|i| turn(30, 1400 + i * 10)).collect();
        assert_eq!(path.last(), Some(&64));
        assert!(path.windows(2).all(|w| (0..=1).contains(&(w[1] - w[0]))), "{path:?}");
        assert_eq!([turn(12000, 2000), turn(120, 2100), turn(-120, 2200)], [100, 100, 98]);
        assert_eq!([turn(-12000, 2300), turn(-30, 2400), turn(120, 2500)], [0, 0, 2]);
    }

    #[test]
    fn a_turning_slider_does_not_jump_back_and_later_news_count() {
        let mut c = ControlsPanel::made_up();
        c.turn_slider(Slider::Brightness, 240, tick_ms());
        c.take(&AppEvent::Brightness(80));
        assert_eq!(c.state.brightness, Some(0.84), "an answer to an earlier step");
        // Changed elsewhere a while later: it goes on from there.
        c.turning = c.turning.map(|t| (t.0, t.1, t.2.saturating_sub(TURN_MS)));
        c.take(&AppEvent::Brightness(30));
        assert_eq!(c.state.brightness, Some(0.3));
        c.turn_slider(Slider::Brightness, 120, tick_ms());
        assert_eq!(c.state.brightness, Some(0.32));
        // Turned up, a muted speaker sounds; at the top nothing new goes out.
        c.state.volume = Some((1.0, true));
        assert!(!c.turn_slider(Slider::Volume, 0, 0));
        c.turn_slider(Slider::Volume, 120, tick_ms());
        assert_eq!(c.state.volume.map(|v| v.0), Some(1.0));
    }

    #[test]
    fn long_names_get_smaller_but_stay_readable() {
        crate::ui::painter::shot::take("controls-tile-name", 200, 40, |p| {
            let st = TextStyle { size: 11.0, ..TextStyle::default() };
            assert_eq!(tile_name(p, "Cast", 70.0, st).size, 11.0);
            assert!((9.5..11.0).contains(&tile_name(p, "Barrierefreiheit und mehr", 70.0, st).size));
            assert_eq!(two_lines(p, "Cast", 70.0, &st), ("Cast", None));
            assert_eq!(two_lines(p, "Nearby sharing", 50.0, &st), ("Nearby", Some("sharing")));
        });
    }

    #[test]
    fn the_screen_chip_shows_only_with_two_screens_and_switches_them() {
        use crate::controls::display::Screen;
        let mut c = ControlsPanel::new();
        let mut hits = Vec::new();
        let area = RectF { x: 0.0, y: 0.0, w: 528.0, h: 268.0 };
        let switch = |hits: &Vec<HitRegion>| hits.iter().any(|h| matches!(&h.action, Action::Ctl(CtlAction::SwitchScreen)));
        c.state = ControlsState { brightness: Some(0.5), screen: Some(Screen::BuiltIn), screens: 1, ..state() };
        crate::ui::painter::shot::take("controls-one-screen", 528, 268, |p| c.draw(p, area, &mut hits));
        assert!(!switch(&hits));
        hits.clear();
        c.state = ControlsState { brightness: Some(0.5), screen: Some(Screen::External(0)), screens: 2, ..state() };
        crate::ui::painter::shot::take("controls-two-screens", 528, 268, |p| c.draw(p, area, &mut hits));
        assert!(switch(&hits));
        assert_eq!(screen_name(Screen::External(1)), "Screen 2");
    }

    #[test]
    fn an_app_slider_being_dragged_keeps_its_place() {
        let app = |level| crate::controls::audio::AppVolume { key: "k".into(), name: "App".into(), level, muted: false, active: false };
        let incoming = ControlsState { apps: vec![app(0.1)], ..state() };
        assert_eq!(merged(incoming, Some((Slider::App(0), 0.7))).apps[0].level, 0.7);
    }

    #[test]
    fn five_outputs_fit_at_once_and_more_scroll_into_reach() {
        let out = |i| crate::controls::audio::Output { id: format!("id-{i}"), name: format!("Device {i}"), default: i == 6 };
        let mut c = ControlsPanel::new();
        c.state = ControlsState { outputs: (0..7).map(out).collect(), ..state() };
        c.outputs_open = true;
        let area = RectF { x: 0.0, y: 0.0, w: 528.0, h: 268.0 };
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("controls-outputs-top", 528, 268, |p| c.draw(p, area, &mut hits));
        let picked = |hits: &[HitRegion], idx| hits.iter().any(|h| matches!(&h.action, Action::Ctl(CtlAction::PickOutput(i)) if *i == idx));
        for i in 0..5 {
            assert!(picked(&hits, i), "output {i} should be clickable without scrolling");
        }
        c.on_hover(50.0, 80.0);
        assert!(c.smooth_wheel());
        assert!(c.on_wheel(-240));
        hits.clear();
        crate::ui::painter::shot::take("controls-outputs-scrolled", 528, 268, |p| c.draw(p, area, &mut hits));
        assert!(picked(&hits, 6), "output 6 should be clickable after scrolling");
    }

    #[test]
    fn per_app_mute_glyph_and_slider_do_not_overlap_and_toggle_safely() {
        // Check geometry at the minimum open island width (520 DIP).
        let body = RectF { x: 14.0, y: 36.0, w: crate::layout::OPEN_WIDTH_MIN - 28.0, h: 150.0 };
        let (mute, bar) = app_row_rects(body, body.y);
        assert!(mute.x >= body.x && mute.x + mute.w <= bar.x, "mute button sits left of slider without overlap");
        assert!(bar.x + bar.w <= body.x + body.w + 1e-4 && bar.w > 100.0, "slider stays inside body");
        assert!(mute.y >= body.y && mute.y + mute.h <= body.y + APP_ROW_H);

        let app = |k: &str, name: &str, muted| crate::controls::audio::AppVolume {
            key: k.into(),
            name: name.into(),
            level: 0.6,
            muted,
            active: false,
        };
        let mut c = ControlsPanel::new();
        c.state = ControlsState { apps: vec![app("a.exe", "Alpha", false), app("b.exe", "Beta", true)], ..state() };
        c.apps_open = true;
        let area = RectF { x: 0.0, y: 0.0, w: crate::layout::OPEN_WIDTH_MIN, h: 268.0 };
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("controls-apps-mute", 640, 268, |p| c.draw(p, area, &mut hits));
        assert!(hits.iter().any(|h| !h.drag && matches!(h.action, Action::Ctl(CtlAction::AppMute(0)))));
        assert!(hits.iter().any(|h| !h.drag && matches!(h.action, Action::Ctl(CtlAction::AppMute(1)))));

        // Toggle muting optimistically and safely ignore out-of-bounds indices.
        assert!(c.toggle_app_mute(0));
        assert!(c.state.apps[0].muted);
        assert!(c.toggle_app_mute(1));
        assert!(!c.state.apps[1].muted);
        assert!(!c.toggle_app_mute(99));
    }
}

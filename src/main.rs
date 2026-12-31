// clipforge's native UI on iced (wgpu), in the Lumen theme. All data comes from the shared backend in core/.
#![windows_subsystem = "windows"]

#[macro_use]
extern crate clipforge_core;

mod anim;
mod aspect;
mod archive_view;
mod bodycam_view;
mod csgo_view;
mod demo_view;
mod dossier;
mod draw;
mod edit_view;
mod equal;
mod gallery_view;
mod history_view;
mod home;
mod lobby;
mod settings_view;
mod setup_view;
mod update_view;
mod reveal;
mod glide;
mod shift;
mod music_view;
mod overlay;
mod pixel_view;
mod player;
mod profile_view;
mod render_view;
mod s3d;
mod s3d_gpu;
mod s3d_gpu_mdl;
mod s3d_model;
mod s3d_voice;
mod skins_view;
mod studio;
mod style_peek;
mod sys;
mod toast;

use anim::Tween;
use draw::Glyph;
use iced::gradient::Linear;
use iced::widget::canvas::Cache;
use iced::widget::{Space, canvas, column, container, mouse_area, row, scrollable, space, stack, svg, text};
use iced::{Background, Border, Color, Element, Font, Gradient, Length, Padding, Radians, Shadow, Size, Subscription, Task, Theme, Vector, mouse, window};
use clipforge_core::gsi::{self, Event, HomeData};
use clipforge_core::settings::{self, Settings};
use clipforge_core::steam::{self, Playtime};
use iced::futures::channel::{mpsc, oneshot};
use iced::futures::{SinkExt, Stream, StreamExt};
use std::collections::HashMap;
use std::f32::consts::PI;
use std::time::{Duration, Instant};

// Lumen theme palette (theme-lumen.css)
pub const BG: u32 = 0x0a0a0e;
pub const PANEL: u32 = 0x131318;
pub const LINE: u32 = 0x22222b;
pub const LINE_HI: u32 = 0x30303c;
pub const TEXT: u32 = 0xededf2;
pub const DIM: u32 = 0x9c9cab;
pub const ACC: u32 = 0xa596ff;
pub const TEAL: u32 = 0x6ee7c8;
pub const RED: u32 = 0xff5f6d;
pub const WARN: u32 = 0xffb454;
pub const INK_DARK: u32 = 0x0b0a14;
/// id of the main scrollable: the Demo wizard scrolls it to the top when the step changes
pub const SCROLL_ID: &str = "main-scroll";


pub fn col(hex: u32) -> Color {
    Color::from_rgb8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}
fn ca(hex: u32, a: f32) -> Color {
    Color { a, ..col(hex) }
}
fn fade(c: Color, a: f32) -> Color {
    Color { a: c.a * a, ..c }
}
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    Color { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t, a: a.a + (b.a - a.a) * t }
}
fn white(a: f32) -> Color {
    Color::from_rgba(1.0, 1.0, 1.0, a)
}
/// linear-gradient(135deg, #b8adff, #8f7dff 55%, #7462f5)
pub(crate) fn grad(a: f32) -> Background {
    Background::Gradient(Gradient::Linear(
        Linear::new(Radians(135.0 * PI / 180.0)).add_stop(0.0, ca(0xb8adff, a)).add_stop(0.55, ca(0x8f7dff, a)).add_stop(1.0, ca(0x7462f5, a)),
    ))
}

// Lumen fonts are embedded in the exe (fonts/, OFL): Inter, JetBrains Mono, and Unbounded for big numbers.
// The UI loads static weights: iced clips the edge of some glyphs (Cyrillic к, и) in variable fonts.
const UI: Font = Font::with_name("Inter");
const UI_M: Font = Font { weight: iced::font::Weight::Semibold, ..UI };
pub(crate) const UI_B: Font = Font { weight: iced::font::Weight::Bold, ..UI };
static FONTS: [&[u8]; 6] = [
    include_bytes!("../fonts/Inter-Regular.ttf"),
    include_bytes!("../fonts/Inter-SemiBold.ttf"),
    include_bytes!("../fonts/Inter-Bold.ttf"),
    include_bytes!("../fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../fonts/JetBrainsMono-Bold.ttf"),
    include_bytes!("../fonts/Unbounded-ExtraBold.ttf"),
];
pub const MONO: Font = Font::with_name("JetBrains Mono");
const MONO_B: Font = Font { weight: iced::font::Weight::Bold, ..MONO };
pub(crate) const HEAD: Font = Font { family: iced::font::Family::Name("Unbounded"), weight: iced::font::Weight::ExtraBold, ..Font::DEFAULT };

const SIDE: f32 = 248.0;
const TAB_H: f32 = 42.0;
const TAB_GAP: f32 = 3.0;

/// Stable tab IDs; hidden legacy pages keep their IDs for internal compatibility.
pub(crate) mod tab {
    pub const HOME: usize = 0;
    pub const DEMO: usize = 1;
    pub const BODYCAM: usize = 2;
    pub const CSGO: usize = 3;
    pub const ARCHIVE: usize = 4;
    pub const HIGHLIGHTS: usize = 5;
    pub const PROFILE: usize = 6;
    pub const SETTINGS: usize = 7;

    /// The four pages exposed in the custom edition.
    pub const VISIBLE: [usize; 4] = [HOME, DEMO, ARCHIVE, SETTINGS];

    pub fn is_visible(id: usize) -> bool {
        VISIBLE.contains(&id)
    }

    pub fn startup_tab(requested: Option<usize>) -> usize {
        requested.filter(|&id| is_visible(id)).unwrap_or(HOME)
    }
}
const TABS: [&str; 8] = ["Home", "Demo", "Bodycam", "CS:GO", "Archive", "Highlights", "Profile", "Settings"];
const ICONS: [&str; 8] = [
    "M3 11l9-7 9 7v9a1 1 0 0 1-1 1h-5v-6h-6v6H4a1 1 0 0 1-1-1z",
    "M4 5h16a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1zM10 9l5 3-5 3z",
    "M6 4h12a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM12 15.5a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7zM16.5 7.2v.1",
    "M4 4h7v7H4zM13 13h7v7h-7zM15 4h2a3 3 0 0 1 3 3v3M20 10l-2-2M20 10l2-2M9 20H7a3 3 0 0 1-3-3v-3M4 14l-2 2M4 14l2 2",
    "M3 5h18v4H3zM5 9v10h14V9M10 13h4",
    "M12 3l2.6 5.6 6.1.7-4.5 4.2 1.2 6L12 16.6 6.6 19.5l1.2-6L3.3 9.3l6.1-.7z",
    "M12 12a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM4 21c1-4 4-6 8-6s7 2 8 6",
    "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum H {
    Tab(usize),
    Tile(usize),
    Row(usize),
    Btn(usize, u8),
    Win(u8),
    Lobby(u8),
    Player(u64), // lobby player card by SteamID64
    Set(u16),    // Settings controls
    Switch(u8),  // toggle switch position (animated)
    Arc(usize, u8), // archive row and its buttons
    Dm(u32),        // Demo tab
    St(u32),        // Demo wizard: steps, clip settings
    Sk(u32),        // Skins step
    Rn(u32),        // Render step
    Dz(u32),        // match dossier
    Gl(u32),        // Highlights
    Pf(u32),        // Profile
    Bc(u32),        // Bodycam
    Cg(u32),        // CS:GO
    S3(u32),        // 3D preview
    Card(u64),      // card hover, by title
    Su(u32),        // setup wizard
    Up(u32),        // app update
}


#[derive(Debug, Clone)]
pub enum Msg {
    Frame(Instant),
    Loaded(Box<Boot>),
    Refreshed(Box<HomeData>),
    Gsi(Event),
    GsiErr(String),
    CopyCondebug,
    Lobby(lobby::LMsg),
    Settings(settings_view::SMsg),
    Archive(archive_view::AMsg),
    Demo(demo_view::DMsg),
    Clip(studio::CMsg),
    Music(music_view::MMsg),
    Px(pixel_view::PxMsg),
    Ed(edit_view::EdMsg),
    Peek(style_peek::PeekMsg),
    Skin(skins_view::SkMsg),
    Render(render_view::RMsg),
    Hist(history_view::HMsg),
    Dz(dossier::ZMsg),
    Gl(gallery_view::GMsg),
    Pf(profile_view::PMsg),
    Bc(bodycam_view::BMsg),
    Cg(csgo_view::CgMsg),
    S3d(s3d::S3Msg),
    Setup(setup_view::SuMsg),
    Upd(update_view::UMsg),
    Space,
    Escape,
    ToastPoll,
    Sample(Instant),
    Focus(bool),
    Tab(usize),
    Hover(H, bool),
    Drag,
    Min,
    Max,
    Close,
    Nop,
}

// Link to the game: the GSI config in the CS2 folder and the receiver
#[derive(Debug, Clone)]
pub enum Link {
    Starting,
    Ok,
    Restart, // the config was just written but CS2 is already open
    NoCs2,
    Err(String),
}

// Loaded in the background at startup: history, Steam playtime, the GSI config
#[derive(Debug, Clone)]
pub struct Boot {
    home: HomeData,
    pt: Playtime,
    link: Link,
}

/// Game data config into the CS2 folder (path from Settings; without the file, search the Steam libraries)
fn link_cs2(cs2: &str) -> Link {
    let cs2 = if settings::exists(cs2) { Some(cs2.trim().to_string()) } else { steam::find_cs2() };
    match cs2 {
        None => Link::NoCs2,
        Some(cs2) => match gsi::install(&cs2) {
            Ok(fresh) if fresh && clipforge_core::util::process_running("cs2.exe") => Link::Restart,
            Ok(_) => Link::Ok,
            Err(e) => Link::Err(e),
        },
    }
}

fn boot(cs2: String) -> Boot {
    let pt = steam::playtime();
    let link = link_cs2(&cs2);
    Boot { home: gsi::home(), pt, link }
}

/// Blocking work (disk, registry, network) goes to its own thread so the window doesn't freeze
fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> impl Future<Output = T> {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    async move { rx.await.expect("background task panicked") }
}

/// Game events from the core: the GSI server starts once, for as long as the subscription lives
fn gsi_events() -> impl Stream<Item = Msg> {
    iced::stream::channel(64, async |mut out: mpsc::Sender<Msg>| {
        let (tx, mut rx) = mpsc::unbounded();
        if let Err(e) = gsi::start(move |e| {
            let _ = tx.unbounded_send(e);
        }) {
            let _ = out.send(Msg::GsiErr(e)).await;
            return;
        }
        while let Some(e) = rx.next().await {
            if out.send(Msg::Gsi(e)).await.is_err() {
                break;
            }
        }
    })
}

// Live match animations: a flash on a kill and highlight badges popping in
struct LiveFx {
    match_started: Option<u64>,
    kills: u32,
    kill_at: Instant,
    seen: HashMap<u32, Instant>, // highlight round → when it appeared
}

struct App {
    now: Instant,
    shown: Instant,
    focused: bool,
    tab: usize,
    ink_y: Tween,
    hover: HashMap<H, Tween>,
    /// transitions driven by the view itself (selection, expanding blocks): (kind, id) → tween
    eased: std::cell::RefCell<HashMap<(u8, H), Tween>>,
    /// last user action: a few frames after it let the view start its transitions
    poke: Instant,
    home: HomeData,
    view: home::View,
    pt: Option<Playtime>,
    link: Link,
    fx: LiveFx,
    settings: Settings,
    sys_info: Option<clipforge_core::system::SystemInfo>,
    sys_busy: bool,
    diag_busy: bool,
    /// result of the last diagnostics save: file path or the error
    diag_note: Option<Result<String, String>>,
    /// the backend this window started with (Settings → Graphics applies on restart)
    gpu_started: String,
    sn: settings_view::SubNav,
    rc: settings_view::RenderCount,
    setup: setup_view::SetupUi,
    upd: update_view::UpUi,
    lobby: lobby::Lobby,
    arc: archive_view::ArcUi,
    demo: demo_view::DemoUi,
    clip: clipforge_core::clip::ClipSettings,
    px: pixel_view::PxUi,
    ed: edit_view::EdUi,
    mus: music_view::MusicUi,
    sk: skins_view::SkUi,
    rend: render_view::RenderUi,
    hist: history_view::HistUi,
    dz: dossier::DzUi,
    gl: gallery_view::GlUi,
    pf: profile_view::PfUi,
    bc: bodycam_view::BcUi,
    cg: csgo_view::CgUi,
    s3d: Option<s3d::S3d>,
    /// hardware encoder: None while still checking
    gpu: Option<Option<String>>,
    /// what's typed into the numeric fields of the clip settings
    nums: HashMap<u8, String>,
    settings_resolution_draft: Option<settings_view::ResolutionDraft>,
    clip_resolution_draft: Option<settings_view::ResolutionDraft>,
    reshade_import_busy: bool,
    reshade_import_error: Option<String>,
    meter: sys::Meter,
    sample: sys::Sample,
    backdrop: Cache,
}

fn tab_y(i: usize) -> f32 {
    tab::VISIBLE.iter().position(|&id| id == i).unwrap_or(0) as f32 * (TAB_H + TAB_GAP)
}

/// Remove soundtrack choices from this edition while preserving game sound and voice.
pub(crate) fn disable_music_for_recording(clip: &mut clipforge_core::clip::ClipSettings) {
    clip.music = None;
    clip.fx.pixel_track = 0;
    clip.fx.edit_words = false;
}

#[cfg(test)]
mod custom_sidebar_tests {
    use super::*;

    #[test]
    fn only_supported_tabs_are_visible_in_order() {
        assert_eq!(tab::VISIBLE, [tab::HOME, tab::DEMO, tab::ARCHIVE, tab::SETTINGS]);
        for (row, id) in tab::VISIBLE.into_iter().enumerate() {
            assert_eq!(tab::startup_tab(Some(id)), id);
            assert_eq!(tab_y(id), row as f32 * (TAB_H + TAB_GAP));
        }
    }

    #[test]
    fn hidden_or_invalid_startup_ids_go_home_and_are_not_navigable() {
        for id in [tab::BODYCAM, tab::CSGO, tab::HIGHLIGHTS, tab::PROFILE, usize::MAX] {
            assert!(!tab::is_visible(id));
            assert_eq!(tab::startup_tab(Some(id)), tab::HOME);
        }
        assert_eq!(tab::startup_tab(None), tab::HOME);
    }

    #[test]
    fn music_is_disabled_without_removing_game_sounds_or_voices() {
        let mut clip = clipforge_core::clip::ClipSettings::default();
        clip.music = Some(serde_json::from_value(serde_json::json!({
            "title": "test track", "artist": "test", "secs": 10.0
        })).unwrap());
        clip.fx.pixel_track = 2;
        clip.fx.edit_words = true;
        clip.fx.pixel_sounds = true;
        clip.fx.replay_voice = true;
        clip.fx.voice_tail = true;
        clip.voice = "team".into();
        disable_music_for_recording(&mut clip);
        assert!(clip.music.is_none());
        assert_eq!(clip.fx.pixel_track, 0);
        assert!(!clip.fx.edit_words);
        assert!(clip.fx.pixel_sounds);
        assert!(clip.fx.replay_voice);
        assert!(clip.fx.voice_tail);
        assert_eq!(clip.voice, "team");
    }
}

// Local UI acceptance path. It never starts game integration or recovery tasks.
fn smoke_ui() -> bool { std::env::args().any(|a| a == "--smoke-ui") }

fn smoke_snapshot() -> Task<Msg> {
    let Ok(out) = std::env::var("CLIPFORGE_SNAP") else { return Task::none(); };
    let wait = std::env::var("CLIPFORGE_SNAP_WAIT").ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(6.0).clamp(0.5, 120.0);
    Task::perform(blocking(move || std::thread::sleep(Duration::from_secs_f32(wait))), |_| ())
        .then(|_| window::latest())
        .then(|id| id.map_or(Task::none(), window::screenshot))
        .then(move |shot| {
            if let Some(img) = image::RgbaImage::from_raw(shot.size.width, shot.size.height, shot.rgba.to_vec()) {
                let _ = img.save(&out);
            }
            iced::exit()
        })
}

impl App {
    fn new() -> (Self, Task<Msg>) {
        let now = Instant::now();
        let ago = now - Duration::from_secs(9);
        let home = HomeData::default();
        // CLIPFORGE_TAB opens a tab right away (for testing)
        let tab = tab::startup_tab(std::env::var("CLIPFORGE_TAB").ok().and_then(|t| t.parse().ok()));
        let app = App {
            now,
            shown: now,
            focused: true,
            tab,
            ink_y: Tween::new(tab_y(tab), 0.32, anim::INK),
            hover: HashMap::new(),
            eased: Default::default(),
            poke: now,
            view: home::View::new(&home.history),
            home,
            pt: None,
            link: Link::Starting,
            fx: LiveFx { match_started: None, kills: 0, kill_at: ago, seen: HashMap::new() },
            settings: settings::load(),
            sys_info: None,
            sys_busy: false,
            diag_busy: false,
            diag_note: None,
            gpu_started: String::new(),
            sn: settings_view::SubNav::default(),
            rc: settings_view::RenderCount::default(),
            setup: setup_view::SetupUi::default(),
            upd: update_view::UpUi::default(),
            lobby: lobby::Lobby::new(),
        // after settings: on first run the archive is imported from the previous version
            arc: archive_view::ArcUi::load(),
            demo: demo_view::DemoUi::default(),
            clip: clipforge_core::clip::ClipSettings::default(),
            px: pixel_view::PxUi::default(),
            ed: edit_view::EdUi::default(),
            mus: music_view::MusicUi::default(),
            sk: skins_view::SkUi::default(),
            rend: render_view::RenderUi::default(),
            hist: history_view::HistUi::load(),
            dz: dossier::DzUi::default(),
            gl: gallery_view::GlUi::default(),
            pf: profile_view::PfUi::default(),
            bc: bodycam_view::BcUi::default(),
            cg: csgo_view::CgUi::default(),
            s3d: None,
            gpu: None,
            nums: HashMap::new(),
            settings_resolution_draft: None,
            clip_resolution_draft: None,
            reshade_import_busy: false,
            reshade_import_error: None,
            meter: sys::Meter::new(),
            sample: sys::Sample::default(),
            backdrop: Cache::new(),
        };
        let mut app = app;
        app.gpu_started = app.settings.gpu.clone();
        // CLIPFORGE_LANG wins over the saved language (screenshots in both languages)
        if let Ok(l) = std::env::var("CLIPFORGE_LANG") {
            clipforge_core::i18n::set(clipforge_core::i18n::resolve(&l));
        }
        // after settings: the default video format comes from them
        app.clip = clipforge_core::clip::load(&app.settings.video_default);
        disable_music_for_recording(&mut app.clip);
        if smoke_ui() {
            app.tab = tab::DEMO;
            app.demo.step = 2;
            return (app, smoke_snapshot());
        }
        clipforge_core::rec::init_resources();
        // CLIPFORGE_STEP is the Demo wizard step (for testing; without picked moments it's the first anyway)
        app.dz.dev();
        app.demo.step = std::env::var("CLIPFORGE_STEP").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        let gpu = app.detect_gpu();
        let cs2 = app.settings.paths.cs2.clone();
        let boot = Task::perform(blocking(move || boot(cs2)), |b| Msg::Loaded(Box::new(b)));
        // new CS2 build since the last start: skin catalog and lobby offsets refresh right away
        let build_cs2 = app.settings.paths.cs2.clone();
        let game_build = Task::perform(blocking(move || clipforge_core::gamever::sync(&build_cs2)), |b| Msg::Settings(settings_view::SMsg::GameBuild(b)));
        // CLIPFORGE_OPEN opens a demo right away (for testing)
        let open = std::env::var("CLIPFORGE_OPEN").map_or(Task::none(), |p| Task::done(Msg::Demo(demo_view::DMsg::Open(p))));
        let gallery = if app.tab == tab::HIGHLIGHTS { app.gallery_load() } else { Task::none() };
        let bc = match app.tab {
            tab::BODYCAM => app.bc_enter(),
            tab::CSGO => app.cg_enter(),
            _ => Task::none(),
        };
        // CLIPFORGE_LANG_FLIP=1 switches the language back and forth after startup (for testing)
        let flip = if std::env::var("CLIPFORGE_LANG_FLIP").is_ok() {
            let mut steps = Vec::new();
            for l in ["en", "ru", "auto", "en", "ru"] {
                steps.push(Msg::Tab(tab::SETTINGS));
                steps.push(Msg::Settings(settings_view::SMsg::Lang(l)));
                steps.extend(tab::VISIBLE.into_iter().map(Msg::Tab));
            }
            Task::batch(steps.into_iter().enumerate().map(|(i, m)| {
                Task::perform(blocking(move || std::thread::sleep(std::time::Duration::from_millis(900 * (i as u64 + 2)))), move |_| m.clone())
            }))
        } else {
            Task::none()
        };
        // first run (or CLIPFORGE_SETUP=step for testing): the setup wizard over everything
        let forced = std::env::var("CLIPFORGE_SETUP").ok().and_then(|s| s.parse::<usize>().ok());
        let setup = if forced.is_some() || !app.settings.setup_done { app.setup_open(forced.unwrap_or(0)) } else { Task::none() };
        // a quiet update check once the window is up
        let upd = Task::perform(
            blocking(|| {
                std::thread::sleep(Duration::from_secs(4));
                update_view::check_current()
            }),
            |r| Msg::Upd(update_view::UMsg::Checked(false, r)),
        );
        // renders by all users for the Settings counter (it's also refreshed on every visit there)
        let renders = Task::perform(blocking(clipforge_core::badges::global_renders), |n| Msg::Settings(settings_view::SMsg::Renders(n)));
        // CLIPFORGE_SNAP=<png>: save a window screenshot after CLIPFORGE_SNAP_WAIT seconds (default 6) and quit
        let snap = match std::env::var("CLIPFORGE_SNAP") {
            Ok(out) => {
                let wait = std::env::var("CLIPFORGE_SNAP_WAIT").ok().and_then(|v| v.parse().ok()).unwrap_or(6.0);
                Task::perform(blocking(move || std::thread::sleep(Duration::from_secs_f32(wait))), |_| ())
                    .then(|_| window::latest())
                    .then(|id| id.map_or(Task::none(), window::screenshot))
                    .then(move |shot| {
                        if let Some(img) = image::RgbaImage::from_raw(shot.size.width, shot.size.height, shot.rgba.to_vec()) {
                            let _ = img.save(&out);
                        }
                        iced::exit()
                    })
            }
            Err(_) => Task::none(),
        };
        (app, Task::batch([boot, open, gpu, gallery, bc, flip, setup, upd, renders, snap, game_build, Task::done(Msg::Demo(demo_view::DMsg::BasketRefresh))]))
    }

    fn hv(&self, h: H) -> f32 {
        self.hover.get(&h).map_or(0.0, |t| t.value(self.now))
    }

    /// Whether anything is moving that needs frames. If not, the window doesn't redraw at all.
    fn animating(&self) -> bool {
        let n = self.now;
        anim::secs(self.shown, n) < 1.2
            || self.ink_y.busy(n)
            || self.hover.values().any(|t| t.busy(n))
            || anim::secs(self.fx.kill_at, n) < 0.8
            || self.fx.seen.values().any(|t| anim::secs(*t, n) < 0.5)
            || self.subnav_busy()
            || self.setup_busy()
            || anim::secs(self.poke, n) < 0.12
            || self.eased.borrow().values().any(|t| t.busy(n))
    }

    /// Smooth 0..1 that follows a flag. The view calls it, so a change starts a transition on its own.
    fn ease(&self, key: (u8, H), on: bool, dur: f32) -> f32 {
        let to = if on { 1.0 } else { 0.0 };
        let mut m = self.eased.borrow_mut();
        let t = m.entry(key).or_insert_with(|| Tween::new(to, dur, anim::OUT));
        t.go(to, self.now);
        t.value(self.now)
    }

    /// How selected a button in a group is: colors flow over instead of switching at once
    pub(crate) fn sel(&self, id: H, on: bool) -> f32 {
        self.ease((0, id), on, 0.22)
    }

    /// Options under a switch: open smoothly by height with a thin line on the left
    pub(crate) fn under<'a>(&self, key: H, open: bool, body: impl Into<Element<'a, Msg>>) -> Element<'a, Msg> {
        let p = self.ease((1, key), open, 0.3);
        if p <= 0.0 {
            return Space::new().into();
        }
        let rule = container(Space::new()).width(2).height(Length::Fill).style(|_| container::Style {
            background: Some(Background::Color(col(LINE_HI))),
            border: Border { radius: 1.0.into(), ..Default::default() },
            ..Default::default()
        });
        let body = container(row![rule, container(body).width(Length::Fill)].spacing(14)).padding(Padding { top: 10.0, left: 4.0, ..Padding::ZERO });
        reveal::reveal(body, p).into()
    }

    fn update(&mut self, msg: Msg) -> Task<Msg> {
        // A verified portable handoff is already in progress. Do not start new
        // rendering, capture, setup or demo-selection work while the wrapper is
        // waiting for this native process to finish. The updater's own messages,
        // window events and ordinary frames are still handled.
        if self.update_applying() && matches!(&msg,
            Msg::Render(_) | Msg::Bc(_) | Msg::Cg(_) | Msg::Setup(_) |
            Msg::Demo(_) | Msg::S3d(_) | Msg::Archive(_) | Msg::Clip(_) | Msg::Skin(_) |
            Msg::Settings(_)) {
            return Task::none();
        }
        if !matches!(msg, Msg::Frame(_) | Msg::Sample(_) | Msg::ToastPoll | Msg::Gsi(_) | Msg::Lobby(_) | Msg::Refreshed(_) | Msg::Setup(setup_view::SuMsg::Poll) | Msg::Upd(update_view::UMsg::Poll) | Msg::Render(render_view::RMsg::Poll))
            && !matches!(msg, Msg::Px(pixel_view::PxMsg::Tick(_) | pixel_view::PxMsg::Shot(..) | pixel_view::PxMsg::Move(_)) | Msg::Ed(edit_view::EdMsg::Tick(_) | edit_view::EdMsg::Shot(..) | edit_view::EdMsg::Move(_)) | Msg::Peek(_) | Msg::Music(music_view::MMsg::Tick))
         {
            self.now = Instant::now();
            self.poke = self.now;
        }
        match msg {
            Msg::Frame(t) => {
                self.now = t;
                if self.tab == tab::SETTINGS {
                    return Task::batch([self.s3d_frame(t), self.subnav_frame()]);
                }
                return self.s3d_frame(t);
            }
            Msg::Sample(_) => {
                self.now = Instant::now();
                self.sample = self.meter.sample();
                self.px_hush();
            }
            Msg::Focus(f) => {
                self.now = Instant::now();
                self.focused = f;
                // the UE editor may have been opened or closed while the window was in the background
                if f && self.tab == tab::BODYCAM {
                    return self.bc_enter();
                }
                if f && self.tab == tab::CSGO {
                    return self.cg_enter();
                }
            }
            Msg::Loaded(b) => {
                // the window came up with the chosen backend
                let _ = std::fs::remove_file(gpu_probe());
                let Boot { home, pt, link } = *b;
                self.now = Instant::now();
                self.pt = Some(pt);
                    // don't overwrite a receiver error (port taken)
                if !matches!(self.link, Link::Err(_)) {
                    self.link = link;
                }
                    // whatever existed before the window opened shows up without animation
                let ago = self.now - Duration::from_secs(9);
                self.fx = LiveFx {
                    match_started: home.live.match_started,
                    kills: home.live.kills,
                    kill_at: ago,
                    seen: home.live.highlights.iter().map(|r| (r.round, ago)).collect(),
                };
                self.view = home::View::new(&home.history);
                self.home = home;
                self.hist_rows();
                // CLIPFORGE_SCROLL=0..1 scrolls the page right away (for testing)
                let scroll = std::env::var("CLIPFORGE_SCROLL").ok().and_then(|v| v.parse::<f32>().ok()).map_or(Task::none(), |y| {
                    iced::widget::operation::snap_to(SCROLL_ID, iced::widget::scrollable::RelativeOffset { x: 0.0, y })
                });
                let pf = if self.tab == tab::PROFILE { self.profile_enter() } else { Task::none() };
                return Task::batch([self.lobby_sync(), self.hist_refresh(), scroll, pf]);
            }
            Msg::Refreshed(h) => {
                self.view = home::View::new(&h.history);
                self.home = *h;
                self.hist_rows();
                return self.fc_after_match();
            }
            Msg::GsiErr(e) => self.link = Link::Err(e),
            Msg::Gsi(ev) => {
                self.now = Instant::now();
                match ev {
                    Event::Update(lv) => {
                        let fx = &mut self.fx;
                        if lv.match_started != fx.match_started {
                            fx.match_started = lv.match_started;
                            fx.kills = 0;
                            fx.seen.clear();
                        }
                        if lv.kills > fx.kills {
                            fx.kill_at = self.now;
                        }
                        fx.kills = lv.kills;
                        for r in &lv.highlights {
                            fx.seen.entry(r.round).or_insert(self.now);
                        }
                        self.home.live = lv;
                        return self.lobby_sync();
                    }
                // a match or session was saved to history, reload it
                    Event::MatchEnd(_) | Event::SessionEnd(_) => {
                        return Task::perform(blocking(gsi::home), |h| Msg::Refreshed(Box::new(h)));
                    }
                // match highlights and session summary become a corner notification
                    Event::Note(n) => toast::note(&n.tag, &n.title, &n.sub, "home"),
                }
            }
            Msg::Lobby(m) => return self.lobby_update(m),
            Msg::Settings(m) => {
                let t = self.settings_update(m.clone());
                return Task::batch([t, self.setup_after_settings(&m)]);
            }
            Msg::Setup(m) => return self.setup_update(m),
            Msg::Upd(m) => return self.upd_update(m),
            Msg::Archive(m) => return self.archive_update(m),
            Msg::Demo(m) => {
                let persist=m.persists_basket();
                let recheck=matches!(&m,demo_view::DMsg::Open(_) | demo_view::DMsg::Parsed(..) | demo_view::DMsg::BasketEdit(_));
                let t = self.demo_update(m);
                let basket=if persist{self.basket_sync(true,recheck)}else{Task::none()};
                // CLIPFORGE_3D=<round> opens the 3D preview of the round's best moment right away (for testing)
                static AUTO3D: std::sync::Once = std::sync::Once::new();
                let mut open = Task::none();
                // (CLIPFORGE_3D=<round>f starts in free camera)
                let env3d = std::env::var("CLIPFORGE_3D").unwrap_or_default();
                // CLIPFORGE_3D=m<round> opens the whole match
                if let Some(r) = env3d.strip_prefix('m').and_then(|x| x.trim_end_matches('f').parse::<u32>().ok()) {
                    if let Some(p) = self.demo.parsed.as_ref() {
                        let tg = s3d::Target {
                            demo: p.path.clone(),
                            steamid: p.clips.first().map(|c| c.steamid.clone()).unwrap_or_default(),
                            map: self.demo_map(),
                            cs2: self.cs2_path().unwrap_or_default(),
                            round: r,
                            hlae: self.settings.paths.hlae.clone(),
                            full: true,
                            ..Default::default()
                        };
                        AUTO3D.call_once(|| open = Task::done(Msg::S3d(s3d::S3Msg::Open(Box::new(tg)))));
                    }
                } else if let Some(r) = env3d.trim_end_matches('f').parse::<u32>().ok() {
                    let target = self.demo.parsed.as_ref().and_then(|p| p.clips.iter().filter(|c| c.round == r || r == 0).max_by_key(|c| c.score)).and_then(|c| self.s3d_target(c));
                    if let Some(tg) = target {
                        AUTO3D.call_once(|| open = Task::done(Msg::S3d(s3d::S3Msg::Open(Box::new(tg)))));
                        if env3d.ends_with('f') {
                            open = open.chain(Task::done(Msg::S3d(s3d::S3Msg::Mode(1))));
                        }
                    }
                }
                return Task::batch([t, self.sk_sync(), open, basket]);
            }
            Msg::Clip(m) => {
                let sync=matches!(&m, studio::CMsg::Trim(_) | studio::CMsg::Gaps(_) | studio::CMsg::Num(..));
                let task=self.clip_update(m);
                return if sync{Task::batch([task,self.basket_sync(true,false)])}else{task};
            },
            Msg::Px(m) => return self.px_update(m),
            Msg::Ed(m) => return self.ed_update(m),
            Msg::Peek(m) => return self.peek_update(m),
            // Legacy soundtrack messages are deliberately inactive in this edition.
            Msg::Music(_) => return Task::none(),
            Msg::Skin(m) => return self.skin_update(m),
            Msg::Render(m) => {
                let t = self.render_update(m);
                self.setup_follow();
                return t;
            }
            Msg::Hist(m) => return self.hist_update(m),
            Msg::Dz(m) => return self.dz_update(m),
            Msg::Gl(m) => return self.gallery_update(m),
            Msg::Pf(m) => return self.profile_update(m),
            Msg::Bc(m) => return self.bc_update(m),
            Msg::Cg(m) => {
                let t = self.cg_update(m);
                return Task::batch([t, self.sk_sync()]);
            }
            Msg::S3d(m) => return self.s3d_update(m),
            Msg::Space => {
                if self.s3d_open() {
                    return self.s3d_update(s3d::S3Msg::Play);
                }
                if self.tab == tab::HIGHLIGHTS && self.gl_open() {
                    return self.gallery_update(gallery_view::GMsg::Play);
                }
            }
                // "Open" in a notification: bring the app window forward, on Home
            Msg::ToastPoll => {
                if toast::take_actions().iter().any(|a| a == "home") {
                    let focus = window::latest().and_then(|id| Task::batch([window::minimize(id, false), window::gain_focus(id)]));
                    return Task::batch([self.update(Msg::Tab(tab::HOME)), focus]);
                }
            }
            Msg::Escape => {
                if self.setup_escape() {
                    return Task::none();
                }
                if self.s3d_open() {
                    return self.s3d_update(s3d::S3Msg::Close);
                }
                if self.tab == tab::PROFILE && self.pf_modal_open() {
                    return self.profile_update(profile_view::PMsg::FriendsClose);
                }
                if self.tab == tab::HIGHLIGHTS && self.gl_open() {
                    return self.gallery_update(gallery_view::GMsg::Escape);
                }
                if self.sk.picker.is_some() {
                    self.sk.picker = None;
                } else {
                    return self.update(Msg::Archive(archive_view::AMsg::Cancel));
                }
            }
            Msg::CopyCondebug => return iced::clipboard::write("-condebug".to_string()),
            Msg::Tab(i) => {
                if !tab::is_visible(i) {
                    return Task::none();
                }
                self.now = Instant::now();
                if i != self.tab {
                    self.gl.stop();
                    self.mus.leave();
                    self.tab = i;
                    self.shown = self.now;
                    self.ink_y.go(tab_y(i), self.now);
                    let enter = match i {
                        tab::HOME => self.hist_refresh(),
                // the clips folder is reread on every visit, new ones may have shown up
                        tab::HIGHLIGHTS => self.gallery_load(),
                        tab::PROFILE => self.profile_enter(),
                        tab::BODYCAM => self.bc_enter(),
                        tab::CSGO => Task::batch([self.cg_enter(), self.sk_sync()]),
                        tab::DEMO => self.basket_sync(false,true),
                        tab::SETTINGS => self.subnav_reset(),
                        _ => Task::none(),
                    };
                // all tabs share one scroll: a new tab opens at the top, not where the last one was
                    let top = iced::widget::operation::snap_to(SCROLL_ID, iced::widget::scrollable::RelativeOffset { x: 0.0, y: 0.0 });
                    return Task::batch([top, enter]);
                }
            }
            Msg::Hover(h, on) => {
                self.now = Instant::now();
                let dur = match h {
                    H::Tile(_) => 0.3,
                    H::Tab(_) => 0.2,
                    H::Card(_) => 0.25,
                    _ => 0.15,
                };
                self.hover.entry(h).or_insert_with(|| Tween::new(0.0, dur, anim::EASE)).go(if on { 1.0 } else { 0.0 }, self.now);
            }
            Msg::Drag => return window::latest().and_then(window::drag),
            Msg::Min => return window::latest().and_then(|id| window::minimize(id, true)),
            Msg::Max => return window::latest().and_then(window::toggle_maximize),
            Msg::Close => return iced::exit(),
            Msg::Nop => {}
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Msg> {
        if smoke_ui() {
            return window::frames().map(Msg::Frame);
        }
        let mut subs = vec![
            iced::time::every(Duration::from_secs(1)).map(Msg::Sample),
            iced::event::listen_with(|e, status, _| match e {
                // space pauses the 3D preview (but not while typing in a field)
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Space), .. })
                    if status == iced::event::Status::Ignored =>
                {
                    Some(Msg::Space)
                }
                iced::Event::Window(window::Event::Focused) => Some(Msg::Focus(true)),
                iced::Event::Window(window::Event::Unfocused) => Some(Msg::Focus(false)),
                // demos can be dropped into the window from any tab, they go to the archive
                iced::Event::Window(window::Event::FileHovered(_)) => Some(Msg::Archive(archive_view::AMsg::DragOver(true))),
                iced::Event::Window(window::Event::FilesHoveredLeft) => Some(Msg::Archive(archive_view::AMsg::DragOver(false))),
                iced::Event::Window(window::Event::FileDropped(p)) if music_view::is_audio(&p) => Some(Msg::Archive(archive_view::AMsg::DragOver(false))),
                iced::Event::Window(window::Event::FileDropped(p)) => Some(Msg::Archive(archive_view::AMsg::Dropped(p.to_string_lossy().into_owned()))),
                // Tab shows the table in the whole-match 3D while held
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Tab), .. }) => {
                    Some(Msg::S3d(s3d::S3Msg::Tab(true)))
                }
                iced::Event::Keyboard(iced::keyboard::Event::KeyReleased { key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Tab), .. }) => {
                    Some(Msg::S3d(s3d::S3Msg::Tab(false)))
                }
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape), .. }) => {
                    Some(Msg::Escape)
                }
                // arrows flip through clips in the Highlights viewer or seek in the playing one, F is full screen
                // (without an open viewer they do nothing)
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { physical_key: iced::keyboard::key::Physical::Code(iced::keyboard::key::Code::KeyF), repeat: false, modifiers, .. })
                    if status == iced::event::Status::Ignored && modifiers.is_empty() =>
                {
                    Some(Msg::Gl(gallery_view::GMsg::Full))
                }
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key: iced::keyboard::Key::Named(iced::keyboard::key::Named::ArrowLeft), .. }) => {
                    Some(Msg::Gl(gallery_view::GMsg::Arrow(-1)))
                }
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key: iced::keyboard::Key::Named(iced::keyboard::key::Named::ArrowRight), .. }) => {
                    Some(Msg::Gl(gallery_view::GMsg::Arrow(1)))
                }
                _ => None,
            }),
        ];
            // game data always arrives, even when the window is minimized
        subs.push(Subscription::run(gsi_events));
            // match players: poll CS2 memory until everyone's found (3 minutes at most)
        if let Some(s) = self.render_sub() {
            subs.push(s);
        }
        if let Some(s) = self.setup_sub() {
            subs.push(s);
        }
        subs.push(self.upd_sub());
        if let Some(s) = self.hist_sub() {
            subs.push(s);
        }
        if let Some(s) = self.px_sub() {
            subs.push(s);
        }
        if let Some(s) = self.ed_sub() {
            subs.push(s);
        }
        if let Some(s) = self.bc_sub() {
            subs.push(s);
        }
        if let Some(s) = self.peek_sub() {
            subs.push(s);
        }
        if let Some(s) = self.cg_sub() {
            subs.push(s);
        }
        if toast::alive() {
            subs.push(iced::time::every(Duration::from_millis(300)).map(|_| Msg::ToastPoll));
        }
        if self.lobby_on() && !self.lobby.done {
            subs.push(iced::time::every(lobby::POLL).map(|_| Msg::Lobby(lobby::LMsg::Poll)));
        }
        // frames are only needed while something moves; there are no endless animations, so an idle window draws nothing
        if self.animating() || self.s3d_busy() {
            subs.push(window::frames().map(Msg::Frame));
        }
        Subscription::batch(subs)
    }

    // ---------- view ----------

    fn view(&self) -> Element<'_, Msg> {
        if smoke_ui() {
            return column![
                row![text("FragLight R13 · UI smoke").size(17), space::horizontal(), iced::widget::button("Close").on_press(Msg::Close)].spacing(12),
                scrollable(self.effects_step()).height(Length::Fill)
            ].padding(16).spacing(10).into();
        }
        let content: Element<Msg> = match self.tab {
            tab::HOME => self.home(),
            tab::DEMO => self.demo_page(),
            tab::BODYCAM => self.bodycam_page(),
            tab::CSGO => self.csgo_page(),
            tab::ARCHIVE => self.archive_page(),
            tab::HIGHLIGHTS => self.gallery_page(),
            tab::PROFILE => self.profile_page(),
            tab::SETTINGS => self.settings_page(),
            _ => self.placeholder(),
        };
        let mut scroll = scrollable(content).id(SCROLL_ID);
        if self.tab == tab::SETTINGS {
            scroll = scroll.on_scroll(|_| Msg::Settings(settings_view::SMsg::Scrolled));
        }
        let settings_move = (self.tab == tab::SETTINGS).then_some(Msg::Settings(settings_view::SMsg::Scrolled));
        let mut main = stack![
            glide::glide(scroll
                .direction(scrollable::Direction::Vertical(scrollable::Scrollbar::new().width(10).scroller_width(6).margin(2)))
                .height(Length::Fill)
                .style(scroll_style), SCROLL_ID)
            .on_move(settings_move),
        // a draggable strip along the top of the window, window buttons on the right
            mouse_area(container(Space::new()).width(Length::Fill).height(30)).on_press(Msg::Drag).on_double_click(Msg::Max),
            container(self.win_controls()).width(Length::Fill).align_x(iced::Alignment::End).padding(Padding { top: 8.0, right: 10.0, ..Padding::ZERO }),
        ];
        // Demo wizard: "Back / Next" always sits at the bottom edge, over the scroll
        if self.tab == tab::DEMO {
            main = main.push(
                container(self.wz_nav())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_y(iced::Alignment::End)
                    .center_x(Length::Fill)
                    .padding(Padding { bottom: 16.0, left: 40.0, right: 52.0, top: 0.0 }),
            );
        }
        // modals: 0 skins, 1 player card, 2 clip viewer, 3 friends, 4 3D preview
        for (k, open) in [self.sk.picker.is_some(), self.dz.card.is_some(), self.gl_open(), self.pf_modal_open(), self.s3d.is_some(), self.setup.open].into_iter().enumerate() {
            self.ease((2, H::Win(100 + k as u8)), open, 0.3);
        }
        let line = container(Space::new()).width(1).height(Length::Fill).style(|_| bg(col(LINE)));
        let mut all = stack![
            canvas(draw::Backdrop(&self.backdrop)).width(Length::Fill).height(Length::Fill),
            row![self.sidebar(), line, main],
        ];
        if self.tab == tab::DEMO || self.tab == tab::CSGO {
            if let Some(p) = self.skin_picker() {
                all = all.push(p);
            }
        }
        if self.tab == tab::DEMO {
            if let Some(p) = self.card_modal() {
                all = all.push(p);
            }
        }
        if self.tab == tab::PROFILE {
            if let Some(m) = self.pf_modal() {
                all = all.push(m);
            }
        }
        if self.tab == tab::HIGHLIGHTS {
            if let Some(m) = self.gallery_modal() {
                all = all.push(m);
            }
        }
        if self.arc.drop_over {
            all = all.push(self.drop_hint());
        }
        if let Some(m) = self.s3d_modal() {
            all = all.push(m);
        }
        if let Some(m) = self.setup_modal() {
            all = all.push(m);
        }
        all.into()
    }

    fn sidebar(&self) -> Element<'_, Msg> {
        let mark = container(canvas(draw::Mark).width(30).height(30)).style(|_| container::Style {
            border: Border { radius: 9.0.into(), ..Default::default() },
            shadow: sh(Shadow { color: ca(0x7c6cff, 0.45), offset: Vector::new(0.0, 6.0), blur_radius: 18.0 }),
            background: Some(Background::Color(ca(0x7c6cff, 0.6))),
            ..Default::default()
        });
        let brand = row![
            mark,
            text("FragLight").font(UI_B).size(19).color(col(TEXT)),
            space::horizontal(),
            container(text("cs2").font(MONO).size(10.5).color(col(DIM))).padding([2, 8]).style(|_| container::Style {
                background: Some(Background::Color(white(0.06))),
                border: Border { radius: 999.0.into(), ..Default::default() },
                ..Default::default()
            }),
        ]
        .spacing(12)
        .align_y(iced::Alignment::Center)
        .padding(Padding { top: 4.0, bottom: 22.0, left: 24.0, right: 24.0 });

        let tabs = column(tab::VISIBLE.into_iter().map(|i| self.tab_button(i))).spacing(TAB_GAP).padding([0, 14]);
        let ink = draw::SideInk { y: self.ink_y.value(self.now), h: TAB_H, pad: 14.0 };
        let tabs = stack![canvas(ink).width(Length::Fill).height(Length::Fill), tabs].height(tab::VISIBLE.len() as f32 * (TAB_H + TAB_GAP));

        let mut side = column![brand, tabs];
        if self.tab == tab::SETTINGS {
            side = side.push(self.settings_subnav());
        }
        let mut side = side.push(space::vertical());
        if let Some(card) = self.update_card() {
            side = side.push(container(card).padding(iced::Padding { left: 14.0, right: 14.0, bottom: 10.0, top: 0.0 }));
        }
        let side = side.extend([container(self.live_chip()).padding([0, 14]).into()]).padding(Padding { top: 20.0, bottom: 16.0, ..Padding::ZERO });
        container(side).width(SIDE).height(Length::Fill).style(|_| container::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                Linear::new(Radians(PI)).add_stop(0.0, Color::from_rgba8(20, 20, 27, 0.92)).add_stop(1.0, Color::from_rgba8(12, 12, 16, 0.92)),
            ))),
            ..Default::default()
        })
        .into()
    }

    fn tab_button(&self, i: usize) -> Element<'_, Msg> {
        let active = self.tab == i;
        let h = if active { 0.0 } else { self.hv(H::Tab(i)) };
        let fg = if active { col(TEXT) } else { mix(col(DIM), col(TEXT), h) };
        let ic = if active { col(ACC) } else { fg };
        let icon = svg(svg::Handle::from_memory(
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="{}" fill="none" stroke="#fff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>"##,
                ICONS[i]
            )
            .into_bytes(),
        ))
        .width(19)
        .height(19)
        .style(move |_, _| svg::Style { color: Some(ic) });
        let label = text(clipforge_core::i18n::tr(TABS[i])).font(if active { UI_M } else { UI }).size(14).color(fg);
        let body = container(row![icon, label].spacing(12).align_y(iced::Alignment::Center))
            .padding([0, 12])
            .width(Length::Fill)
            .height(TAB_H)
            .align_y(iced::Alignment::Center)
            .style(move |_| container::Style {
                background: Some(Background::Color(white(0.045 * h))),
                border: Border { radius: 10.0.into(), ..Default::default() },
                ..Default::default()
            });
        mouse_area(body)
            .on_press(Msg::Tab(i))
            .on_enter(Msg::Hover(H::Tab(i), true))
            .on_exit(Msg::Hover(H::Tab(i), false))
            .interaction(mouse::Interaction::Pointer)
            .into()
    }

    fn live_chip(&self) -> Element<'_, Msg> {
        let s = self.sample;
        let lv = &self.home.live;
        let on = lv.connected;
        let dc = if on { col(TEAL) } else { col(DIM) };
        let dot = container(Space::new()).width(8).height(8).style(move |_| container::Style {
            background: Some(Background::Color(dc)),
            border: Border { radius: 4.0.into(), ..Default::default() },
            shadow: sh(Shadow { color: if on { dc } else { Color::TRANSPARENT }, offset: Vector::ZERO, blur_radius: 8.0 }),
            ..Default::default()
        });
        let label = if self.in_game() {
            let (a, b) = self.my_score();
            if gsi::is_roundless(&lv.mode) { t!("CS2 in a match · {k}/{d}", k = lv.kills, d = lv.deaths) } else { t!("CS2 in a match · {a}:{b}", a, b) }
        } else if on {
            t!("CS2 · in the menu").to_string()
        } else {
            t!("CS2 is not running").to_string()
        };
        let status = row![dot, text(label).font(MONO).size(11.5).color(col(TEXT))]
            .spacing(10)
            .align_y(iced::Alignment::Center);
        let res = text(t!("{mb} MB of memory · {cpu}% CPU", mb = format!("{:.0}", s.ws_mb), cpu = format!("{:.1}", s.cpu))).font(MONO).size(11).color(col(DIM));
        container(column![status, res].spacing(5))
            .padding([10, 12])
            .width(Length::Fill)
            .style(|_| container::Style {
                background: Some(Background::Color(white(0.03))),
                border: Border { color: col(LINE), width: 1.0, radius: 12.0.into() },
                ..Default::default()
            })
            .into()
    }

    fn win_controls(&self) -> Element<'_, Msg> {
        let b = |k: u8, g: Glyph, msg: Msg| -> Element<'_, Msg> {
            let h = self.hv(H::Win(k));
            let close = k == 2;
            let fg = if close { mix(col(DIM), Color::WHITE, h) } else { mix(col(DIM), col(TEXT), h) };
            mouse_area(container(canvas(draw::WinGlyph(g, fg)).width(38).height(28)).style(move |_| container::Style {
                background: Some(Background::Color(if close { ca(0xff4d5e, h) } else { white(0.08 * h) })),
                border: Border { radius: 8.0.into(), ..Default::default() },
                shadow: sh(Shadow { color: if close { ca(0xff4d5e, 0.5 * h) } else { Color::TRANSPARENT }, offset: Vector::ZERO, blur_radius: 14.0 }),
                ..Default::default()
            }))
            .on_press(msg)
            .on_enter(Msg::Hover(H::Win(k), true))
            .on_exit(Msg::Hover(H::Win(k), false))
            .into()
        };
        container(row![b(0, Glyph::Min, Msg::Min), b(1, Glyph::Max, Msg::Max), b(2, Glyph::Close, Msg::Close)].spacing(2))
            .padding(3)
            .into()
    }

    /// Block entrance: rises 10 px with a fade-in, like @keyframes hm-in
    fn enter(&self, delay: f32) -> f32 {
        anim::progress(self.shown, self.now, delay, 0.5, anim::OUT)
    }

    fn rise<'a>(&self, e: impl Into<Element<'a, Msg>>, p: f32) -> Element<'a, Msg> {
        shift::shift(e, Vector::new(0.0, (1.0 - p) * 10.0)).veil(Color { a: (1.0 - p) * 0.85, ..col(BG) }, 14.0).into()
    }

    /// Item number i of a list: items come in one after another
    pub(crate) fn rise_nth<'a>(&self, e: impl Into<Element<'a, Msg>>, i: usize) -> Element<'a, Msg> {
        self.rise(e, self.enter(0.08 + i.min(12) as f32 * 0.035))
    }

    /// Open amount of modal k (see view), for its backdrop and window
    pub(crate) fn modal_p(&self, k: u8) -> f32 {
        self.eased.borrow().get(&(2, H::Win(100 + k))).map_or(1.0, |t| t.value(self.now))
    }

    /// Modal window: slides in by the offset and fades in over its panel color
    pub(crate) fn pop<'a>(&self, k: u8, e: impl Into<Element<'a, Msg>>, from: Vector) -> Element<'a, Msg> {
        let p = self.modal_p(k);
        shift::shift(e, from * (1.0 - p)).veil(Color { a: 1.0 - p, ..col(PANEL) }, 16.0).into()
    }

    fn home(&self) -> Element<'_, Msg> {
        let mut page = column![self.rise(self.hero(), self.enter(0.0))];
        // MM / Premier match players, right under the header
        if let Some(lb) = self.lobby_view() {
            page = page.push(self.rise(lb, self.enter(0.03)));
        }
        let page = page.extend([
            self.tiles(),
            self.rise(crate::equal::equal(vec![self.days_card(), self.session_card()], 18.0).weights(&[135.0, 100.0]), self.enter(0.1)),
            self.rise(self.history(), self.enter(0.14)),
            self.rise(self.trend(), self.enter(0.18)),
        ])
        .spacing(18)
        .max_width(1260);
        container(page).padding(Padding { top: 48.0, bottom: 40.0, left: 40.0, right: 40.0 }).center_x(Length::Fill).into()
    }

    fn in_game(&self) -> bool {
        let l = &self.home.live;
        l.connected && !l.map.is_empty() && home::place(l).kind != "demo"
    }

    /// Score from the player's side: own team first
    fn my_score(&self) -> (u32, u32) {
        let l = &self.home.live;
        if l.team == "CT" { (l.score_ct, l.score_t) } else { (l.score_t, l.score_ct) }
    }

    fn hero(&self) -> Element<'_, Msg> {
        let a = self.enter(0.0);
        let l = &self.home.live;
        let live = self.in_game();
        let place = home::place(l);
        let tint = if live { col(home::map_tint(&l.map)) } else { col(TEAL) };
        let name = self.pt.as_ref().map(|p| p.name.as_str()).unwrap_or("");
        let hello = if name.is_empty() { t!("Hi").to_string() } else { t!("Hi, {name}", name) };

        let mut left = column![
            text(if live { t!("IN GAME NOW") } else { t!("FRAGLIGHT · HOME") }).font(MONO).size(11.2).color(fade(if live { col(TEAL) } else { col(ACC) }, a)),
            text(hello).font(HEAD).size(40).color(fade(Color::WHITE, a)),
        ]
        .spacing(8);
        // where you are: badge (VALVE, SERVER, MENU…), title and details
        if l.connected {
            let badge = container(text(place.badge).font(MONO_B).size(10).color(fade(col(INK_DARK), a))).padding([2, 7]).style(move |_| container::Style {
                background: Some(Background::Color(fade(tint, a))),
                border: Border { radius: 5.0.into(), ..Default::default() },
                ..Default::default()
            });
            let mut where_ = row![badge, text(place.title.clone()).font(UI_M).size(15).color(fade(Color::WHITE, a))].spacing(10).align_y(iced::Alignment::Center);
            if !place.sub.is_empty() {
                where_ = where_.push(text(format!("· {}", place.sub)).size(14).color(fade(col(DIM), a)));
            }
            left = left.push(where_);
        }
        left = left.push(if live {
            let mut line = row![].align_y(iced::Alignment::Center);
            if !gsi::is_roundless(&l.mode) {
                let (s0, s1) = self.my_score();
                line = line
                    .push(text(t!("round {n} · ", n = l.round)).size(18))
                    .push(text(format!("{s0}:{s1}")).font(MONO_B).size(17).color(Color::WHITE))
                    .push(text(" · ").size(18));
            }
            line.push(text(format!("{}/{}", l.kills, l.deaths)).font(MONO).size(17))
                .push(text(t!(" · {p}% headshots", p = home::pct(l.hs, l.kills))).size(18))
                .into()
        } else {
            let t = if l.session_started.is_some() { t!("Session in progress") } else { t!("Launch CS2: matches, highlights and hours are recorded automatically") };
            Element::from(text(t).size(16).color(fade(col(DIM), a)))
        });
        let (chip_text, tone) = match &self.link {
            Link::Starting => (t!("connecting to CS2…").to_string(), 0),
            Link::Ok => (t!("connected to the game").to_string(), 1),
            Link::Restart => (t!("restart CS2 to start recording matches").to_string(), 2),
            Link::NoCs2 => (t!("CS2 not found in the Steam libraries").to_string(), 2),
            // the "port taken" error is the only one that mentions the app name
            Link::Err(e) if e.contains("FragLight") => (t!("another FragLight copy is receiving game data, close it").to_string(), 2),
            Link::Err(_) => (t!("could not connect to CS2").to_string(), 2),
        };
        let mut chips = row![Self::chip(chip_text, tone, a)].spacing(8);
        if place.hint {
            let hint = Self::chip(t!("server unknown: add -condebug to the CS2 launch options · copy").to_string(), 2, a);
            chips = chips.push(mouse_area(hint).on_press(Msg::CopyCondebug).interaction(mouse::Interaction::Pointer));
        }
        let left = left.push(chips.padding(Padding { top: 6.0, ..Padding::ZERO }));

        let right: Element<Msg> = if live {
            // the big number flashes white when a kill comes in
            let flash = 1.0 - anim::progress(self.fx.kill_at, self.now, 0.0, 0.8, anim::EASE);
            let flat = gsi::is_roundless(&l.mode);
            let big = text(if flat { l.kills } else { l.round_kills }.to_string()).font(HEAD).size(66).color(fade(mix(tint, Color::WHITE, flash * 0.85), a));
            let badges = row(l.highlights.iter().rev().take(4).rev().map(|r| {
                let at = self.fx.seen.get(&r.round).copied().unwrap_or(self.shown);
                let p = anim::progress(at, self.now, 0.0, 0.35, anim::POP);
                let tag = r.tags.first().map(|t| clipforge_core::demo::tag_label(t)).unwrap_or_default();
                container(text(format!("R{} · {tag}", r.round)).font(MONO_B).size(11.5 * (0.6 + 0.4 * p)).color(fade(col(INK_DARK), p.min(1.0))))
                    .padding([3, 8])
                    .style(move |_| container::Style {
                        background: Some(grad(p.clamp(0.0, 1.0))),
                        border: Border { radius: 6.0.into(), ..Default::default() },
                        shadow: sh(Shadow { color: ca(0x7c6cff, 0.4 * p.clamp(0.0, 1.0)), offset: Vector::new(0.0, 3.0), blur_radius: 10.0 }),
                        ..Default::default()
                    })
                    .into()
            }))
            .spacing(6);
            let badges: Element<Msg> = if l.highlights.is_empty() { text(t!("match highlights will show up here")).size(14).color(col(DIM)).into() } else { badges.into() };
            column![big, text(if flat { t!("KILLS THIS MATCH") } else { t!("KILLS THIS ROUND") }).font(MONO).size(11.5).color(col(DIM)), Space::new().height(4), badges]
                .spacing(2)
                .align_x(iced::Alignment::End)
                .into()
        } else {
            let h = self.pt.as_ref().map_or("—".to_string(), |p| home::hours(p.two_weeks));
            column![text(h).font(HEAD).size(66).color(fade(tint, a)), text(t!("HOURS IN 2 WEEKS")).font(MONO).size(11.5).color(col(DIM))]
                .spacing(2)
                .align_x(iced::Alignment::End)
                .into()
        };

        let glow = 1.0;
        let body = row![left, space::horizontal(), right].padding([24, 32]).align_y(iced::Alignment::Center).height(Length::Fill);
        let inner = stack![canvas(draw::HeroBg { glow, alpha: a }).width(Length::Fill).height(Length::Fill), body].height(236);
        container(inner)
            .style(move |_| container::Style {
                border: Border { radius: 14.0.into(), ..Default::default() },
                shadow: sh(Shadow { color: Color::from_rgba(0.0, 0.0, 0.0, 0.3 * a), offset: Vector::new(0.0, 18.0), blur_radius: 40.0 }),
                background: Some(Background::Color(fade(col(PANEL), a))),
                ..Default::default()
            })
            .into()
    }

    /// Status chip; tone: 0 neutral, 1 all good, 2 needs attention
    fn chip<'a>(label: String, tone: u8, a: f32) -> Element<'a, Msg> {
        let c = match tone {
            1 => col(TEAL),
            2 => col(WARN),
            _ => col(DIM),
        };
        let on = tone != 0;
        let dot = container(Space::new()).width(7).height(7).style(move |_| container::Style {
            background: Some(Background::Color(c)),
            border: Border { radius: 4.0.into(), ..Default::default() },
            shadow: sh(Shadow { color: if on { c } else { Color::TRANSPARENT }, offset: Vector::ZERO, blur_radius: 8.0 }),
            ..Default::default()
        });
        let tc = if tone == 2 { mix(col(DIM), c, 0.6) } else { col(DIM) };
        let body = row![dot, text(label).font(MONO).size(11.5).color(fade(tc, a))].spacing(8).align_y(iced::Alignment::Center);
        container(body)
            .padding([5, 12])
            .style(|_| container::Style {
                border: Border { color: col(LINE), width: 1.0, radius: 999.0.into() },
                background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.25))),
                ..Default::default()
            })
            .into()
    }

    fn tiles(&self) -> Element<'_, Msg> {
        let pt = self.pt.as_ref();
        let w = &self.view.week;
        let has = w.n > 0;
        let dash = || "—".to_string();
        let data: [(&str, String, String, bool); 5] = [
            (t!("HOURS IN 2 WEEKS"), pt.map_or_else(dash, |p| home::hours(p.two_weeks)), t!("from Steam").into(), false),
            (
                t!("TOTAL HOURS IN CS2"),
                pt.map_or_else(dash, |p| home::thousands((p.total as f64 / 60.0).round() as u64)),
                pt.filter(|p| p.last_played > 0).map_or(String::new(), |p| t!("last played {when}", when = home::when(p.last_played * 1000))),
                false,
            ),
            (t!("MATCHES THIS WEEK"), w.n.to_string(), if has { clipforge_core::i18n::plural(w.w as u64, "{n} win", "{n} wins") } else { t!("nothing recorded yet").into() }, false),
            (t!("K/D THIS WEEK"), if has { home::kd(w.k, w.d) } else { dash() }, if has { format!("{} / {}", w.k, w.d) } else { String::new() }, true),
            (t!("HEADSHOTS THIS WEEK"), if has { format!("{}%", home::pct(w.hs, w.k)) } else { dash() }, if has { clipforge_core::i18n::plural(w.hs as u64, "{n} headshot", "{n} headshots") } else { String::new() }, false),
        ];
        row(data.into_iter().enumerate().map(|(i, (label, value, sub, accent))| {
            let a = self.enter(i as f32 * 0.04);
            let h = self.hv(H::Tile(i));
            let body = column![
                text(label).font(MONO).size(10.5).color(fade(col(DIM), a)),
                text(value).font(HEAD).size(28).color(fade(if accent { col(TEAL) } else { Color::WHITE }, a)),
                text(sub).size(13).wrapping(text::Wrapping::None).color(fade(col(DIM), a)),
                Space::new().height(6),
                canvas(draw::Underline(h)).width(Length::Fill).height(2),
            ]
            .spacing(5);
            let tile = container(body).padding(Padding { top: 16.0, bottom: 14.0, left: 18.0, right: 18.0 }).width(Length::Fill).style(move |_| card_style(a, h));
            let tile = mouse_area(tile).on_enter(Msg::Hover(H::Tile(i), true)).on_exit(Msg::Hover(H::Tile(i), false));
            self.rise(tile, a)
        }))
        .spacing(12)
        .into()
    }

    fn card<'a>(&self, title: &'a str, meta: String, body: impl Into<Element<'a, Msg>>, w: Length) -> Element<'a, Msg> {
        self.card_with(title, meta, None, body, w)
    }

    /// Card with a button on the right of its header (after the meta chip)
    fn card_with<'a>(&self, title: &'a str, meta: String, extra: Option<Element<'a, Msg>>, body: impl Into<Element<'a, Msg>>, w: Length) -> Element<'a, Msg> {
        self.card_full(title, meta, extra, body, w, 0.0, None)
    }

    /// Card with a widget id (so it can be found on the page) whose border glows with the accent (0..1)
    fn card_glow<'a>(&self, title: &'a str, meta: String, body: impl Into<Element<'a, Msg>>, w: Length, glow: f32, id: &'static str) -> Element<'a, Msg> {
        self.card_full(title, meta, None, body, w, glow, Some(id))
    }

    #[allow(clippy::too_many_arguments)]
    fn card_full<'a>(&self, title: &'a str, meta: String, extra: Option<Element<'a, Msg>>, body: impl Into<Element<'a, Msg>>, w: Length, glow: f32, id: Option<&'static str>) -> Element<'a, Msg> {
        let mut head = row![
            text(title).font(UI_M).size(17).color(Color::WHITE),
            space::horizontal(),
            container(text(meta).font(MONO).size(11).color(col(DIM))).padding([3, 10]).style(|_| container::Style {
                background: Some(Background::Color(white(0.05))),
                border: Border { radius: 999.0.into(), ..Default::default() },
                ..Default::default()
            }),
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center);
        if let Some(e) = extra {
            head = head.push(e);
        }
        let hid = H::Card({
            use std::hash::{Hash, Hasher};
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            title.hash(&mut hs);
            hs.finish()
        });
        let hover = self.hv(hid);
        let mut card = container(column![head, body.into()].spacing(16));
        if let Some(id) = id {
            card = card.id(id);
        }
        let card = card.padding(Padding { top: 20.0, bottom: 22.0, left: 22.0, right: 22.0 })
            .width(w)
            .style(move |_| {
                let mut st = card_style(1.0, hover);
                if glow > 0.0 {
                    st.border.color = mix(st.border.color, ca(ACC, 0.55), glow);
                    st.shadow = sh(Shadow { color: mix(Color::from_rgba(0.0, 0.0, 0.0, 0.25), ca(ACC, 0.25), glow), offset: Vector::new(0.0, 14.0 * (1.0 - glow)), blur_radius: 34.0 - 6.0 * glow });
                }
                st
            });
        mouse_area(card).on_enter(Msg::Hover(hid, true)).on_exit(Msg::Hover(hid, false)).into()
    }

    fn stat<'a>(v: String, label: String, c: Color) -> Element<'a, Msg> {
        container(column![text(v).font(HEAD).size(19).color(c), text(label.to_uppercase()).font(MONO).size(10).color(col(DIM))].spacing(5).align_x(iced::Alignment::Center))
            .padding([10, 8])
            .width(Length::Fill)
            .center_y(80)
            .center_x(Length::Fill)
            .style(|_| container::Style {
                border: Border { color: col(LINE), width: 1.0, radius: 10.0.into() },
                background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.2))),
                ..Default::default()
            })
            .into()
    }

    fn days_card(&self) -> Element<'_, Msg> {
        let d = &self.view.days;
        let mut grow = [0.0; 14];
        for (i, g) in grow.iter_mut().enumerate() {
            *g = anim::progress(self.shown, self.now, 0.15 + i as f32 * 0.03, 0.6, anim::OUT);
        }
        let mut body = column![].spacing(18);
        if d.tracked > 0 {
            let avg = if d.active > 0 { home::fmt_h(d.tracked / d.active as u64) } else { "—".into() };
            let (long_v, long_l) = match d.longest {
                Some((sec, wd)) => (home::fmt_h(sec), t!("longest · {wd}", wd)),
                None => ("—".into(), t!("longest day").into()),
            };
            body = body.push(
                row![
                    Self::stat(avg, t!("average per day").into(), col(TEAL)),
                    Self::stat(long_v, long_l, Color::WHITE),
                    Self::stat(format!("{}/14", d.active), t!("days played").into(), Color::WHITE),
                ]
                .spacing(10),
            );
        }
        body = body.push(canvas(draw::Days { hours: &d.hours, labels: &d.labels, grow }).width(Length::Fill).height(180));
        if d.tracked == 0 {
            let pt = self.pt.as_ref().map_or("—".to_string(), |p| home::hours(p.two_weeks));
            body = body.push(text(t!("Daily hours are recorded while the app is open (it can be minimized). Steam, last 2 weeks: {pt} h.", pt)).size(13).color(col(DIM)));
        }
        let meta = if d.tracked > 0 { t!("{h} · 14 days", h = home::fmt_h(d.tracked)) } else { t!("counting from today").into() };
        self.card(t!("Playtime by day"), meta, body, Length::FillPortion(135))
    }

    fn session_card(&self) -> Element<'_, Msg> {
        let Some(s) = self.view.session.as_ref().filter(|s| !s.matches.is_empty()) else {
            // placeholder summary: the same boxes with dashes and fact rows, so the card isn't empty next to "Playtime by day"
            let dash = || fade(Color::WHITE, 0.35);
            let boxes = row![
                Self::stat("—".into(), t!("matches").into(), dash()),
                Self::stat("—".into(), "K/D".into(), dash()),
                Self::stat("—".into(), t!("headshots").into(), dash()),
                Self::stat("—".into(), t!("in game").into(), dash()),
            ]
            .spacing(10);
            let mut list = column![];
            for (i, k) in [t!("best round"), t!("most kills"), t!("session matches")].into_iter().enumerate() {
                if i > 0 {
                    list = list.push(container(Space::new()).width(Length::Fill).height(1).style(|_| bg(col(LINE))));
                }
                list = list.push(container(row![text(k).size(14).color(fade(col(DIM), 0.7)), space::horizontal(), text("—").font(UI_M).size(14).color(dash())]).padding([10, 0]));
            }
            let empty = column![
                boxes,
                list,
                text(t!("Go play some CS2: when you close the game, the session summary shows up here.")).size(13).color(col(DIM)),
            ]
            .spacing(12);
            let meta = self.view.session.as_ref().map_or(String::new(), |s| home::when(s.rec.started));
            return self.card(t!("Session summary"), meta, empty, Length::FillPortion(100));
        };
        let boxes = row![
            Self::stat(s.matches.len().to_string(), t!("matches").into(), Color::WHITE),
            Self::stat(home::kd(s.k, s.d), "K/D".into(), col(TEAL)),
            Self::stat(format!("{}%", home::pct(s.hs, s.k)), t!("headshots").into(), Color::WHITE),
            Self::stat(home::fmt_h(s.rec.ended.saturating_sub(s.rec.started) / 1000), t!("in game").into(), Color::WHITE),
        ]
        .spacing(10);
        let fact = |k: String, v: String, c: Color| -> Element<'_, Msg> {
            container(row![text(k).size(14).color(col(DIM)), space::horizontal(), text(v).font(UI_M).size(14).color(c)]).padding([10, 0]).into()
        };
        let line = || -> Element<'_, Msg> { container(Space::new()).width(Length::Fill).height(1).style(|_| bg(col(LINE))).into() };
        let mut facts: Vec<Element<Msg>> = Vec::new();
        if let Some((map, r)) = &s.best {
            let all_hs = if r.hs == r.kills && r.kills > 1 { format!(" · {}", t!("all headshots")) } else { String::new() };
            facts.push(fact(t!("best round").into(), format!("{} · R{} · {}K{all_hs}", home::map_name(map), r.round, r.kills), Color::WHITE));
        }
        if let Some((w, n)) = &s.top_gun {
            facts.push(fact(t!("most kills").into(), format!("{} · {n}", home::weapon(w)), Color::WHITE));
        }
        let shown = if self.hist.sess_open { s.matches.len() } else { s.matches.len().min(history_view::SHORT) };
        for m in s.matches.iter().take(shown) {
            let (rt, kind) = home::result_of(m);
            let c = match kind {
                1 => col(TEAL),
                -1 => col(RED),
                2 => col(WARN),
                _ => Color::WHITE,
            };
            let rt = if rt.is_empty() { String::new() } else { format!("{rt} · ") };
            facts.push(fact(home::map_name(&m.map), format!("{rt}{}/{}", m.kills, m.deaths), c));
        }
        let n = facts.len();
        let mut list = column![];
        for (i, f) in facts.into_iter().enumerate() {
            list = list.push(f);
            if i + 1 < n {
                list = list.push(line());
            }
        }
        let mut body = column![boxes, list].spacing(12);
        if let Some(m) = self.sess_more(s.matches.len()) {
            body = body.push(m);
        }
        self.card(t!("Session summary"), home::when(s.rec.started), body, Length::FillPortion(100))
    }

    fn placeholder(&self) -> Element<'_, Msg> {
        let a = self.enter(0.0);
        let body = column![
            text(clipforge_core::i18n::tr(TABS[self.tab]).to_uppercase()).font(MONO).size(11.2).color(fade(col(ACC), a)),
            text(t!("This screen isn't ready yet")).font(HEAD).size(26).color(fade(Color::WHITE, a)),
            text(t!("It shows up in one of the next updates.")).size(16).color(fade(col(DIM), a)),
        ]
        .spacing(10);
        let card = container(body).padding([28, 30]).width(Length::Fill).style(move |_| card_style(a, 0.0));
        container(self.rise(column![card].max_width(1260), a)).padding(Padding { top: 48.0, bottom: 40.0, left: 40.0, right: 40.0 }).center_x(Length::Fill).into()
    }
}

    /// tiny-skia (CPU rendering) redraws heavily blurred shadows with artifacts, so it gets none
pub(crate) fn cpu_render() -> bool {
    static CPU: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CPU.get_or_init(|| std::env::var("ICED_BACKEND").is_ok_and(|v| v == "tiny-skia"))
}
pub(crate) fn sh(s: Shadow) -> Shadow {
    if cpu_render() { Shadow::default() } else { s }
}

pub(crate) fn bg(c: Color) -> container::Style {
    container::Style { background: Some(Background::Color(c)), ..Default::default() }
}

    /// Lumen card: radius 14, a faint top highlight, a soft shadow; the border brightens on hover
pub(crate) fn card_style(a: f32, hover: f32) -> container::Style {
    let top = mix(col(PANEL), Color::WHITE, 0.03);
    container::Style {
        background: Some(Background::Gradient(Gradient::Linear(
            Linear::new(Radians(PI)).add_stop(0.0, fade(top, a)).add_stop(0.35, fade(col(PANEL), a)).add_stop(1.0, fade(col(PANEL), a)),
        ))),
        border: Border { color: fade(mix(col(LINE), col(0x34343f), hover), a), width: 1.0, radius: 14.0.into() },
        shadow: sh(Shadow { color: Color::from_rgba(0.0, 0.0, 0.0, 0.25 * a), offset: Vector::new(0.0, 14.0), blur_radius: 34.0 }),
        ..Default::default()
    }
}

pub(crate) fn scroll_style(t: &Theme, s: scrollable::Status) -> scrollable::Style {
    let mut st = scrollable::default(t, s);
    let hot = matches!(s, scrollable::Status::Hovered { is_vertical_scrollbar_hovered: true, .. } | scrollable::Status::Dragged { .. });
    st.vertical_rail.background = None;
    st.vertical_rail.border = Border::default();
    st.vertical_rail.scroller.border = Border { radius: 999.0.into(), ..Default::default() };
    st.vertical_rail.scroller.background = Background::Color(if hot { col(0x3c3a55) } else { col(0x2a2a36) });
    st
}

/// The window has no console, so a panic would close it without a trace: append it to crash.log in the data dir.
fn crash_log() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        let bt = std::backtrace::Backtrace::force_capture();
        let dir = clipforge_core::util::data_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("crash.log")) {
            let _ = writeln!(f, "--- unix {secs}, v{}, args {:?}, thread {thread}\n{info}\n{bt}", env!("CARGO_PKG_VERSION"), std::env::args().skip(1).collect::<Vec<_>>());
        }
        prev(info);
    }));
}

/// File that exists while the window is starting with a chosen (not auto) backend
pub(crate) fn gpu_probe() -> std::path::PathBuf {
    clipforge_core::util::data_dir().join("gpu_probe")
}

/// The backend to start with. If the last start with a chosen one never came up, go back to auto.
fn gpu_backend() -> String {
    let mut s = settings::load();
    if s.gpu != "auto" && gpu_probe().exists() {
        s.gpu = "auto".into();
        let _ = settings::save(&s);
    }
    if s.gpu != "auto" {
        let _ = std::fs::create_dir_all(clipforge_core::util::data_dir());
        let _ = std::fs::write(gpu_probe(), &s.gpu);
    } else {
        let _ = std::fs::remove_file(gpu_probe());
    }
    s.gpu
}

// Read-only parser smoke check. This exercises the same demo::parse and
// match-analysis resolver used by the UI, without starting App/Steam/CS2.
// The stock parser may repair a broken demo, so only pass it a private copy.
fn check_demo(args: &[String]) -> i32 {
    use std::{fs, io::Write};
    use std::path::Path;
    if args.len() != 2 { return 2; }
    let input = Path::new(&args[0]);
    let output = Path::new(&args[1]);
    if !input.is_file() || !input.extension().is_some_and(|e| e.eq_ignore_ascii_case("dem")) {
        return 2;
    }
    let Ok(mut report) = fs::OpenOptions::new().write(true).create_new(true).open(output) else { return 2; };
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let dir = std::env::temp_dir().join(format!("fraglight-demo-check-{}-{nonce}", std::process::id()));
    let copy = dir.join("check.dem");
    let result = if let Err(e) = fs::create_dir(&dir) {
        Err(e.to_string())
    } else {
        unsafe { std::env::set_var("CLIPFORGE_DATA", dir.join("data")); }
        let checked = (|| -> Result<serde_json::Value, String> {
            fs::copy(input, &copy).map_err(|e| e.to_string())?;
            let path = copy.to_str().ok_or("Non-Unicode test path")?;
            let invoke = clipforge_core::node::invocation("parse.cjs")?;
            let info_invoke = clipforge_core::node::invocation("info.cjs")?;
            let parsed = clipforge_core::demo::load_archive_demo(path)?.parsed;
            let info_raw = clipforge_core::rec::render::demo_info(path.to_string())?;
            let info: serde_json::Value = serde_json::from_str(&info_raw).map_err(|e| e.to_string())?;
            let rounds = parsed.single_kills.iter().map(|k| k.id.round).collect::<std::collections::BTreeSet<_>>();
            let unique = parsed.single_kills.iter().map(|k| (&k.clip.steamid, &k.id)).collect::<std::collections::HashSet<_>>();
            let categories: serde_json::Map<String, serde_json::Value> = ["flick", "jumping", "one shot one kill"].into_iter().map(|tag| {
                let key = clipforge_core::demo::norm_tag(tag);
                let has = |c: &clipforge_core::demo::Clip| c.tags.iter().any(|t| clipforge_core::demo::norm_tag(t) == key);
                (tag.to_string(), serde_json::json!({
                    "individualKills": parsed.single_kills.iter().filter(|k| has(&k.clip)).count(),
                    "groupedMoments": parsed.clips.iter().filter(|c| has(c)).count(),
                }))
            }).collect();
            Ok(serde_json::json!({
                "ok": true, "version": "0.31.0-R9",
                "node": invoke.node, "script": invoke.script,
                "infoNode": info_invoke.node, "infoScript": info_invoke.script,
                "demoBytes": parsed.size, "players": parsed.players.len(),
                "roster": parsed.roster.len(), "groupedClips": parsed.clips.len(),
                "individualKills": parsed.single_kills.len(), "uniqueIndividualKills": unique.len(),
                "roundsWithKills": rounds.len(), "maxRoundUi": parsed.max_round,
                "highlightCategories": categories,
                "defusePlan": clipforge_core::job::defuse_plan_check(&parsed)?,
                "fragScore": crate::demo_view::frag_score_check(&parsed)?,
                "basket": crate::demo_view::basket_check(&parsed)?,
                "matchRounds": info["rounds"].as_u64().or_else(|| info["rounds"].as_array().map(|r| r.len() as u64)),
                "matchPlayers": info["players"].as_array().map(|p| p.len()),
                "matchKills": info["facts"]["kills"], "repairedCopy": parsed.fixed.is_some()
            }))
        })();
        // These are exclusively the two files created by the temporary check.
        let _ = fs::remove_file(copy.with_extension("dem.fixing"));
        let _ = fs::remove_file(&copy);
        let _ = fs::remove_dir(&dir);
        checked
    };
    let (value, code) = match result {
        Ok(v) => (v, 0),
        Err(e) => (serde_json::json!({ "ok": false, "error": e }), 1),
    };
    if serde_json::to_writer_pretty(&mut report, &value).is_err() || report.flush().is_err() { return 2; }
    code
}

// Measure two real demos through the same parse entrypoint as Edit, using
// private copies and a fresh process. Cache hits must never relaunch Node.
fn check_demo_cache(args: &[String]) -> i32 {
    use std::{fs, io::Write};
    use std::path::Path;
    use clipforge_core::demo;
    if args.len() != 3 { return 2; }
    let inputs = [Path::new(&args[0]), Path::new(&args[1])];
    if inputs.iter().any(|p| !p.is_file() || !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dem"))) {
        return 2;
    }
    let Ok(mut report) = fs::OpenOptions::new().write(true).create_new(true).open(&args[2]) else { return 2; };
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let dir = std::env::temp_dir().join(format!("fraglight-cache-check-{}-{nonce}", std::process::id()));
    let copies = [dir.join("a.dem"), dir.join("b.dem")];
    let data = dir.join("data");
    let result = if let Err(e) = fs::create_dir(&dir) {
        Err(e.to_string())
    } else {
        // This headless process has not started other threads or the UI.
        // Match dossier testing must never populate the user's real cache.
        unsafe { std::env::set_var("CLIPFORGE_DATA", &data); }
        let checked = (|| -> Result<serde_json::Value, String> {
            for (from, to) in inputs.iter().zip(copies.iter()) {
                fs::copy(from, to).map_err(|e| e.to_string())?;
            }
            let paths = [
                copies[0].to_str().ok_or("Non-Unicode test path")?,
                copies[1].to_str().ok_or("Non-Unicode test path")?,
            ];
            let summary = |p: &demo::Parsed| serde_json::json!({
                "bytes": p.size, "players": p.players.len(), "groups": p.clips.len(),
                "individualKills": p.single_kills.len(),
                "roundsWithKills": p.single_kills.iter().map(|k| k.id.round).collect::<std::collections::BTreeSet<_>>().len(),
            });
            let ids = |p: &demo::Parsed| p.single_kills.iter()
                .map(|k| (k.clip.steamid.clone(), k.id.clone())).collect::<std::collections::BTreeSet<_>>();
            let initial = demo::parse_cache_stats();
            let mut cold_ms = Vec::new();
            let mut cold_parse_ms = Vec::new();
            let mut cold_info_ms = Vec::new();
            let mut cold = Vec::new();
            let mut dossiers = Vec::new();
            for path in paths {
                let t = std::time::Instant::now();
                cold.push(demo::parse(path, 1.5, 2.0)?);
                cold_parse_ms.push(t.elapsed().as_secs_f64() * 1000.0);
                let start_info = std::time::Instant::now();
                dossiers.push(demo::info(path)?);
                cold_info_ms.push(start_info.elapsed().as_secs_f64() * 1000.0);
                cold_ms.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            let after_cold = demo::parse_cache_stats();
            let mut warm_ms = Vec::new();
            let mut warm_parse_ms = Vec::new();
            let mut warm_info_ms = Vec::new();
            let mut stable = true;
            let mut stable_dossiers = true;
            for i in [0, 1, 0, 1, 0, 1] {
                let t = std::time::Instant::now();
                let p = demo::parse(paths[i], 1.5, 2.0)?;
                warm_parse_ms.push(t.elapsed().as_secs_f64() * 1000.0);
                let start_info = std::time::Instant::now();
                let info = demo::info(paths[i])?;
                warm_info_ms.push(start_info.elapsed().as_secs_f64() * 1000.0);
                warm_ms.push(t.elapsed().as_secs_f64() * 1000.0);
                stable &= summary(&p) == summary(&cold[i]) && ids(&p) == ids(&cold[i]);
                stable_dossiers &= info == dossiers[i];
            }
            // Exercise the new opt-in combine setting on actual parsed
            // consecutive kills; an omitted intervening kill must stay excluded.
            let adjacent = |a: &demo::KillMoment, b: &demo::KillMoment| {
                a.clip.steamid == b.clip.steamid && a.id.round == b.id.round && a.id.tick < b.id.tick
                    && a.clip.single_bounds.zip(b.clip.single_bounds).is_some_and(|(x,y)| x.end == Some(y.start))
            };
            let mut combine_checks = Vec::new();
            for p in &cold {
                let mut settings = clipforge_core::clip::ClipSettings::default();
                let pair = p.single_kills.windows(2).find(|w| adjacent(&w[0], &w[1]));
                let triple = p.single_kills.windows(3).find(|w| adjacent(&w[0], &w[1]) && adjacent(&w[1], &w[2]));
                let pair_ok = pair.map(|w| {
                    let source = vec![w[0].clip.clone(), w[1].clip.clone()];
                    let separate = clipforge_core::job::normalize_selected_clips_for_render(&w[0].clip.steamid, source.clone(), &settings);
                    settings.combine_individual_frags = true;
                    let together = clipforge_core::job::normalize_selected_clips_for_render(&w[0].clip.steamid, source, &settings);
                    separate.len() == 2 && together.len() == 1
                        && together[0].single_ids().into_iter().collect::<std::collections::BTreeSet<_>>()
                            == [w[0].id.clone(), w[1].id.clone()].into_iter().collect()
                });
                settings.combine_individual_frags = true;
                let skipped_ok = triple.map(|w| {
                    let source = vec![w[0].clip.clone(), w[2].clip.clone()];
                    let result = clipforge_core::job::normalize_selected_clips_for_render(&w[0].clip.steamid, source, &settings);
                    result.len() == 2 && result.iter().all(|c| !(c.start..c.end).contains(&w[1].id.tick))
                });
                combine_checks.push(serde_json::json!({"adjacentCombined": pair_ok, "omittedKillExcluded": skipped_ok}));
            }
            let combine_ok = combine_checks.iter().any(|c| c["adjacentCombined"].as_bool() == Some(true))
                && combine_checks.iter().any(|c| c["omittedKillExcluded"].as_bool() == Some(true))
                && combine_checks.iter().all(|c| c["adjacentCombined"].as_bool() != Some(false) && c["omittedKillExcluded"].as_bool() != Some(false));
            let final_stats = demo::parse_cache_stats();
            let cold_runs = after_cold.parser_runs.saturating_sub(initial.parser_runs);
            let warm_runs = final_stats.parser_runs.saturating_sub(after_cold.parser_runs);
            let hits = final_stats.cache_hits.saturating_sub(after_cold.cache_hits);
            let cold_info_runs = after_cold.info_parser_runs.saturating_sub(initial.info_parser_runs);
            let warm_info_runs = final_stats.info_parser_runs.saturating_sub(after_cold.info_parser_runs);
            let ok = stable && stable_dossiers && combine_ok && cold_runs == 2 && warm_runs == 0 && hits == 6
                && cold_info_runs == 2 && warm_info_runs == 0;
            Ok(serde_json::json!({
                "ok": ok, "version": "0.31.0-R9",
                "node": clipforge_core::node::invocation("parse.cjs")?.node,
                "coldMs": cold_ms, "warmMs": warm_ms,
                "coldParseMs": cold_parse_ms, "warmParseMs": warm_parse_ms,
                "coldInfoMs": cold_info_ms, "warmInfoMs": warm_info_ms,
                "coldParserRuns": cold_runs, "warmParserRuns": warm_runs,
                "coldInfoParserRuns": cold_info_runs, "warmInfoParserRuns": warm_info_runs,
                "stableDossiers": stable_dossiers,
                "combineChecks": combine_checks,
                "warmCacheHits": hits, "cachedEntries": final_stats.cached_entries,
                "estimatedBytes": final_stats.estimated_bytes,
                "stableParsedIds": stable, "demos": cold.iter().map(summary).collect::<Vec<_>>(),
            }))
        })();
        for path in copies {
            let _ = fs::remove_file(path.with_extension("dem.fixing"));
            let _ = fs::remove_file(path);
        }
        // Remove only the two demo copies and local dossier files created in
        // this unique diagnostic directory. No recursive deletion is needed.
        let info_dir = data.join("info");
        if let Ok(entries) = fs::read_dir(&info_dir) {
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|t| t.is_file()) {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        let _ = fs::remove_dir(info_dir);
        let _ = fs::remove_dir(data);
        let _ = fs::remove_dir(&dir);
        checked
    };
    let (value, code) = match result {
        Ok(v) => { let code = if v["ok"].as_bool() == Some(true) { 0 } else { 1 }; (v, code) },
        Err(e) => (serde_json::json!({ "ok": false, "error": e }), 1),
    };
    if serde_json::to_writer_pretty(&mut report, &value).is_err() || report.flush().is_err() { return 2; }
    code
}

// Exercise the exact R6 archive planner and read-only bulk loader on two
// actual demos, plus duplicate, missing, corrupt and unsupported entries.
// Only private copies are supplied to Node, and the user's archive/reel is
// never opened in this diagnostic.
fn check_archive_bulk(args: &[String]) -> i32 {
    use clipforge_core::{archive, demo, job, reel};
    use std::{fs, io::Write};
    use std::path::Path;
    if args.len() != 3 { return 2; }
    let inputs = [Path::new(&args[0]), Path::new(&args[1])];
    if inputs.iter().any(|p| !p.is_file() || !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dem"))) {
        return 2;
    }
    let Ok(mut report) = fs::OpenOptions::new().write(true).create_new(true).open(&args[2]) else { return 2; };
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let dir = std::env::temp_dir().join(format!("fraglight-archive-check-{}-{nonce}", std::process::id()));
    let copies = [dir.join("a.dem"), dir.join("b.dem")];
    let alias_dir = dir.join("alias");
    let missing = dir.join("missing.dem");
    let corrupt = dir.join("corrupt.dem");
    let unsupported = dir.join("unsupported.txt");
    let data = dir.join("data");
    let result = if let Err(e) = fs::create_dir(&dir) {
        Err(e.to_string())
    } else {
        // Headless startup has no other threads or real application state yet.
        unsafe { std::env::set_var("CLIPFORGE_DATA", &data); }
        let checked = (|| -> Result<serde_json::Value, String> {
            for (from, to) in inputs.iter().zip(copies.iter()) {
                fs::copy(from, to).map_err(|e| e.to_string())?;
            }
            fs::create_dir(&alias_dir).map_err(|e| e.to_string())?;
            fs::write(&corrupt, b"not a demo").map_err(|e| e.to_string())?;
            fs::write(&unsupported, b"unsupported fixture").map_err(|e| e.to_string())?;
            let alias = alias_dir.join("..").join("a.dem");
            let path_str = |p: &Path| p.to_string_lossy().into_owned();
            let entry = |path: &Path, title: &str| archive::Demo {
                path: path_str(path), file: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                title: title.into(), size: fs::metadata(path).map_or(0, |m| m.len()),
                clips: None, info: None, added_at: 0, opened_at: 0,
            };
            let raw = vec![entry(&copies[0], "A"), entry(&alias, "Alias A"), entry(&missing, "Missing"),
                entry(&corrupt, "Corrupt"), entry(&unsupported, "Unsupported"),
                entry(&copies[1], "B"), entry(&missing, "Duplicate missing")];
            let plan = archive::bulk_candidates(&raw);
            let plan_order: Vec<_> = plan.iter().map(|d| d.title.clone()).collect();
            let plan_ok = plan_order == ["A", "Missing", "Corrupt", "Unsupported", "B"];
            let stamps = copies.iter().map(|p| demo::source_stamp(&path_str(p))).collect::<Vec<_>>();
            let initial = demo::parse_cache_stats();
            let mut successes = Vec::new();
            let mut failures = Vec::new();
            let mut loaded = Vec::new();
            let mut best = Vec::new();
            let mut valid_cold_runs = 0u64;
            let mut invalid_cold_runs = 0u64;
            let reel_before = reel::load().len();
            let mut cold_ms = Vec::new();
            for candidate in &plan {
                let t = std::time::Instant::now();
                let before = demo::parse_cache_stats();
                match demo::load_archive_demo(&candidate.path) {
                    Ok(item) => {
                        valid_cold_runs += demo::parse_cache_stats().parser_runs.saturating_sub(before.parser_runs);
                        // No user account/settings are read to select a diagnostic
                        // POV. Use the existing default first ranked demo player.
                        let player = item.parsed.players.first().ok_or("Loaded demo contains no players")?.id.clone();
                        let count = demo::best_rounds(&item.parsed, &player).len();
                        let entries = reel::best_entries(&item.parsed, &player, &candidate.title, "");
                        let exact_rank = count == entries.len()
                            && entries.iter().all(|e| e.clip.steamid == player
                                && e.source_stamp.as_ref() == Some(&item.stamp)
                                && (e.clip.kind == "ace" || e.clip.kind == "clutch" || e.clip.score >= 45));
                        if !exact_rank { return Err("Best entries do not match selected POV/rank".into()); }
                        successes.push(serde_json::json!({
                            "title": candidate.title, "players": item.parsed.players.len(),
                            "groupedMoments": item.parsed.clips.len(), "individualKills": item.parsed.single_kills.len(),
                            "bestMoments": entries.len(), "rankMatches": exact_rank,
                            "fragScore": crate::demo_view::frag_score_check(&item.parsed)?,
                            "basket": crate::demo_view::basket_check(&item.parsed)?,
                        }));
                        cold_ms.push(t.elapsed().as_secs_f64() * 1000.0);
                        loaded.push((candidate.path.clone(), candidate.title.clone(), player, item.stamp, entries.clone()));
                        best.extend(entries);
                    }
                    Err(_) => {
                        invalid_cold_runs += demo::parse_cache_stats().parser_runs.saturating_sub(before.parser_runs);
                        failures.push(candidate.title.clone());
                    }
                }
            }
            let after_cold = demo::parse_cache_stats();
            // The import API itself must not write new reel picks. Only the
            // subsequent explicit global selection constructs render sources.
            let import_unselected = reel_before == 0 && reel::load().is_empty();
            let sources = job::Source::from_reel(&best);
            let source_order: Vec<_> = sources.iter().map(|s| {
                Path::new(&s.demo).file_name().unwrap_or_default().to_string_lossy().into_owned()
            }).collect();
            let sources_valid = sources.len() == 2 && source_order == ["a.dem", "b.dem"]
                && sources.iter().all(|s| !s.clips.is_empty() && s.source_stamps.len() == 1
                    && demo::source_stamp(&s.demo).as_ref() == s.source_stamps.first());
            let keys = |entries: &[reel::Entry]| entries.iter().map(|e| (
                e.clip.steamid.clone(), e.clip.round, e.clip.raw_ticks.clone(),
                e.clip.victims.clone(), e.slot, e.source_stamp.clone()
            )).collect::<Vec<_>>();
            let mut stable = true;
            let mut warm_ms = Vec::new();
            for (path, title, player, stamp, original) in &loaded {
                let t = std::time::Instant::now();
                let item = demo::load_archive_demo(path)?;
                let entries = reel::best_entries(&item.parsed, player, title, "");
                stable &= item.stamp == *stamp && keys(&entries) == keys(original);
                warm_ms.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            let final_stats = demo::parse_cache_stats();
            let warm_runs = final_stats.parser_runs.saturating_sub(after_cold.parser_runs);
            let warm_hits = final_stats.cache_hits.saturating_sub(after_cold.cache_hits);
            let no_eager_info = final_stats.info_parser_runs == initial.info_parser_runs;
            let original_copy_stamps = copies.iter().zip(stamps.iter()).all(|(p, stamp)|
                stamp.is_some() && demo::source_stamp(&path_str(p)) == *stamp);
            let bad_unchanged = fs::read(&corrupt).is_ok_and(|b| b == b"not a demo")
                && fs::read(&unsupported).is_ok_and(|b| b == b"unsupported fixture") && !missing.exists();
            let ok = plan_ok && successes.len() == 2 && failures == ["Missing", "Corrupt", "Unsupported"]
                && valid_cold_runs == 2 && invalid_cold_runs <= 1 && warm_runs == 0 && warm_hits == 2
                && import_unselected && sources_valid && stable && no_eager_info
                && original_copy_stamps && bad_unchanged;
            Ok(serde_json::json!({
                "ok": ok, "version": "0.31.0-R9",
                "node": clipforge_core::node::invocation("parse.cjs")?.node,
                "inputEntries": raw.len(), "deduplicatedEntries": plan.len(), "planOrder": plan_order,
                "loaded": successes, "failed": failures, "importUnselected": import_unselected,
                "globalBestSources": sources.len(), "globalBestSourceOrder": source_order,
                "globalBestClips": sources.iter().map(|s| s.clips.len()).sum::<usize>(),
                "validColdParserRuns": valid_cold_runs, "failedParserAttempts": invalid_cold_runs,
                "warmParserRuns": warm_runs, "warmCacheHits": warm_hits,
                "infoParserRuns": final_stats.info_parser_runs.saturating_sub(initial.info_parser_runs),
                "stableBestChoices": stable, "temporaryInputsUnchanged": original_copy_stamps && bad_unchanged,
                "coldMs": cold_ms, "warmMs": warm_ms,
            }))
        })();
        // Remove only explicitly created test files and empty directories.
        for path in copies { let _ = fs::remove_file(path.with_extension("dem.fixing")); let _ = fs::remove_file(path); }
        let _ = fs::remove_file(corrupt.with_extension("dem.fixing"));
        let _ = fs::remove_file(corrupt);
        let _ = fs::remove_file(unsupported);
        let _ = fs::remove_dir(alias_dir);
        let _ = fs::remove_dir(data);
        let _ = fs::remove_dir(dir);
        checked
    };
    let (value, code) = match result {
        Ok(v) => { let code = if v["ok"].as_bool() == Some(true) { 0 } else { 1 }; (v, code) },
        Err(e) => (serde_json::json!({ "ok": false, "error": e }), 1),
    };
    if serde_json::to_writer_pretty(&mut report, &value).is_err() || report.flush().is_err() { return 2; }
    code
}

fn main() -> iced::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--check-demo") {
        std::process::exit(check_demo(&args[1..]));
    }
    if args.first().is_some_and(|a| a == "--check-demo-cache") {
        std::process::exit(check_demo_cache(&args[1..]));
    }
    if args.first().is_some_and(|a| a == "--check-archive-bulk") {
        std::process::exit(check_archive_bulk(&args[1..]));
    }
    if smoke_ui() {
        let safe = std::env::var_os("CLIPFORGE_DATA").map(std::path::PathBuf::from)
            .and_then(|p| p.canonicalize().ok()).zip(std::env::temp_dir().canonicalize().ok())
            .is_some_and(|(p, t)| p.starts_with(&t) && p != t && p.is_dir()
                && p.file_name().and_then(|s| s.to_str()).is_some_and(|s| s.starts_with("fraglight-r13-ui-smoke-")));
        if !safe { std::process::exit(2); }
    }
    crash_log();
    let child = std::env::args().any(|a| a == "--overlay" || a == "--toast");
    // started by "Restart now": let the old window close and free the game data port first
    if std::env::args().any(|a| a == "--restarted") {
        std::thread::sleep(std::time::Duration::from_millis(1000));
    }
    // how the window is drawn (Settings → Graphics); the hint and notification processes inherit it.
    // Auto is Vulkan: of the wgpu backends it uses the least memory and 0% CPU when idle; if it can't start,
    // iced falls back to tiny-skia on the CPU
    if std::env::var_os("WGPU_BACKEND").is_none() && std::env::var_os("ICED_BACKEND").is_none() {
        let gpu = if child { "auto".to_string() } else { gpu_backend() };
        // set before any other thread starts
        unsafe {
            match gpu.as_str() {
                "dx12" => std::env::set_var("WGPU_BACKEND", "dx12"),
                "gl" => std::env::set_var("WGPU_BACKEND", "gl"),
                "cpu" => std::env::set_var("ICED_BACKEND", "tiny-skia"),
                _ => std::env::set_var("WGPU_BACKEND", "vulkan"),
            }
        }
    }
    // the hint and notification processes get the main window's language from it
    if let Ok(l) = std::env::var("CLIPFORGE_LANG") {
        clipforge_core::i18n::set(clipforge_core::i18n::resolve(&l));
    }
    // the hint over the game while recording: same exe, separate process
    if std::env::args().any(|a| a == "--overlay") {
        return overlay::run();
    }
    // the corner notification is a separate process too
    if std::env::args().any(|a| a == "--toast") {
        return toast::run();
    }
    if !smoke_ui() { std::thread::spawn(clipforge_core::csgo::recover); }
    let mut app = iced::application(App::new, App::update, App::view)
        .title("FragLight Custom ReShade 0.32.3-R13")
        .subscription(App::subscription)
        .theme(|_: &App| {
            Theme::custom(
                "clipforge lumen".to_string(),
                iced::theme::Palette { background: col(BG), text: col(TEXT), primary: col(ACC), success: col(TEAL), warning: col(ACC), danger: col(RED) },
            )
        })
        .default_font(UI)
        // icon for the taskbar and Alt+Tab (the exe itself gets it from build.rs)
        .window(window::Settings { icon: window::icon::from_file_data(include_bytes!("../assets/icon.png"), None).ok(), ..Default::default() })
        .decorations(false)
        .window_size(Size::new(1440.0, 900.0))
        .centered()
        .antialiasing(true);
    for f in FONTS {
        app = app.font(f);
    }
    app.run()
}

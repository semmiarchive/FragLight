// Demo tab: open a demo, pick the player and the moments to render. The match dossier lives in
// dossier.rs. The reel collects moments from several demos into one render (picks made in a demo
// you switched away from stay in the reel).
use crate::{App, H, Msg, blocking, ca, col, fade, home, mix, white};
use crate::{ACC, DIM, LINE, LINE_HI, MONO, MONO_B, RED, TEAL, TEXT, UI_M};
use clipforge_core::{archive, demofile, job, reel};
use clipforge_core::clip::ClipSettings;
use clipforge_core::demo::{self, Clip, DemoStamp, INFO_V, KillId, KillMoment, Parsed};
use iced::widget::{Space, checkbox, column, container, mouse_area, pick_list, row, space, text};
use iced::{Background, Border, Color, Element, Length, Padding, Shadow, Task, Vector, mouse};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::time::Instant;

#[path = "demo_score_ui.rs"]
mod score_ui;
use score_ui::{ScoreMin, ScoreKey, Scope};
#[path = "demo_basket.rs"]
mod basket;
use basket::BasketUi;
pub(crate) use basket::basket_check;
use clipforge_core::{thumbnail, job::ClipOrderKey};

const SCALE_H: f32 = 110.0;
const KINDS: [(&str, &str); 4] = [("ace", "Aces"), ("clutch", "Clutches"), ("multi", "2-4 kills"), ("skill", "Style kills")];
// Canonical parser tags only: grouped and individual clips use the same evidence.
const MOMENT_CATEGORIES: [(&str, &str); 3] = [
    ("flick", "Flick"),
    ("jumping", "Airborne kill"),
    ("one shot one kill", "One shot - one kill"),
];
const EPIC: u32 = 0xff8a3d;
const SKILL: u32 = 0xb49cff;

// hover ids: H::Dm(..)
const HV_FILE: u32 = 1;
const HV_BEST: u32 = 2;
const HV_ALL: u32 = 3;
const HV_NONE: u32 = 4;
const HV_SORT: u32 = 10; // +0/+1
const HV_KIND: u32 = 20; // +0..3
const HV_PLAYER: u32 = 100; // +i
const HV_BAR: u32 = 1000; // + round
const HV_MO: u32 = 2000; // + round
const HV_RECENT: u32 = 3000; // + index in the list
const HV_SWAP: u32 = 5;
const HV_BROWSE: u32 = 6;
const HV_CLOSE: u32 = 7;
const HV_MORE: u32 = 8;
const HV_3D: u32 = 4000; // + round
const HV_ARCHIVE: u32 = 9;
const HV_REEL_ADD: u32 = 11;
const HV_REEL_CLEAR: u32 = 12;
const HV_REEL_FILE: u32 = 13;
const HV_REEL: u32 = 4000; // + 2·i: "Change", ✕
const HV_REEL_PICK: u32 = 4500; // +i
const HV_MODE_BEST: u32 = 31;
const HV_MODE_FRAGS: u32 = 32;
const HV_FRAGS_ALL: u32 = 33;
const HV_FRAGS_CLEAR: u32 = 34;
const HV_CLEAR_ALL_PICKS: u32 = 35;
const HV_CLEAR_CATEGORIES: u32 = 36;
const HV_BULK_ARCHIVE: u32 = 51_000;
const HV_BULK_CANCEL: u32 = 51_001;
const HV_BULK_BEST: u32 = 51_002;
const HV_REEL_NAV: u32 = 60_000; // +i
const HV_FRAG_3D: u32 = 100_000; // + index in the parsed list
// how many recent demos show before the list is expanded
const RECENT: usize = 8;

#[derive(Debug, Clone)]
pub enum DMsg {
    Pick,
    Picked(Option<String>),
    Open(String),
    Unpacked(u64, Result<String, String>),
    Parsed(u64, Result<Box<(Parsed, Option<Value>, Option<DemoStamp>)>, String>),
    Info(u64, String, Result<Box<Value>, String>),
    Player(String),
    Toggle(u32),
    IndividualMode(bool),
    IndividualRound(Option<u32>),
    SetIndividual(KillId, bool),
    AllIndividual,
    ClearIndividual,
    ClearAllPicks,
    CombineIndividual(bool),
    Kind(usize),
    Category(usize, bool),
    ClearCategories,
    Sort(bool),
    Best,
    All,
    Clear,
    /// show/hide the picker for another demo while one is open
    Chooser(bool),
    /// close the demo and go back to picking one
    Close,
    Query(String),
    More,
    /// "+ moments from another demo": show/hide the list
    Adding(bool),
    /// add moments from another demo to the reel (None: pick a file)
    ReelAdd(Option<String>),
    /// remove a demo's moments from the reel
    ReelRemove(String),
    /// remove all other demos from the reel
    ReelClear,
    BulkArchive,
    BulkPlanned(u64, Vec<archive::Demo>),
    BulkNext(u64),
    BulkLoaded(u64, archive::Demo, Result<Box<demo::ArchiveLoaded>, String>),
    BulkCancel,
    BestAllLoaded,
    AddRankedLoaded,
    ScoreMinimum(ScoreMin),
    ScoreStrict(bool),
    ScoreScope(Scope),
    ScoreDetails(ScoreKey),
    ScoreGlobal(bool),
    ScorePage(usize),
    BestAllChecked(u64, Vec<(String, DemoStamp, bool)>),
    BasketRefresh,
    BasketLookupDone(Vec<(String,thumbnail::Status)>),
    BasketGenerate,
    BasketGenerated(Vec<(thumbnail::Request,Result<String,String>)>),
    BasketCancelGeneration,
    BasketEdit(ClipOrderKey),
    BasketRemove(ClipOrderKey),
    BasketMove(ClipOrderKey,i32),
    BasketPage(usize),
    BasketFocusClear,
}

impl DMsg {
    pub(crate) fn persists_basket(&self)->bool {
        matches!(self, Self::Open(_) | Self::Picked(Some(_)) | Self::Unpacked(..) | Self::Parsed(..) |
            Self::Info(..) | Self::Player(_) | Self::Toggle(_) | Self::SetIndividual(..) | Self::AllIndividual |
            Self::ClearIndividual | Self::ClearAllPicks | Self::CombineIndividual(_) | Self::Best | Self::All | Self::Clear |
            Self::Close | Self::ReelAdd(_) | Self::ReelRemove(_) | Self::ReelClear |
            Self::BulkLoaded(..) | Self::BulkCancel | Self::BestAllChecked(..) |
            Self::BasketEdit(_) | Self::BasketRemove(_) | Self::BasketMove(..))
    }
}
pub struct DemoUi {
    req: u64,
    pub parsed: Option<Parsed>,
    stamp: Option<DemoStamp>,
    // Retain already parsed, inactive editors in memory, alongside the raw disk reel.
    cache: Vec<CachedEditor>,
    remembered_choices: HashMap<String, (DemoStamp, EditorChoice)>,
    known_stamps: HashMap<String, DemoStamp>,
    aliases: HashMap<String, String>,
    order: Vec<String>,
    open_return: Option<String>,
    pending_restore: Option<(EditorChoice, bool)>, // choice and whether the file changed
    info_req: Option<u64>,
    load_errors: HashMap<String, String>,
    loaded_best: HashMap<String, LoadedBest>,
    bulk: BulkUi,
    basket: BasketUi,
    score_min: ScoreMin,
    score_strict: bool,
    score_scope: Scope,
    score_global: bool,
    score_page: usize,
    score_expanded: Option<ScoreKey>,
    /// the demo being opened right now: the previous one is no longer shown
    pub opening: Option<String>,
    /// it came packed and is being unpacked first
    pub unpacking: bool,
    pub error: Option<String>,
    fix_note: Option<String>,
    pub info: Option<Value>,
    info_busy: bool,
    pub player: Option<String>,
    picked: BTreeSet<u32>,
    /// Whether the groups were edited explicitly (including a restored reel).
    group_picks_explicit: bool,
    individual: IndividualSelection,
    filter: [bool; 4],
    categories: [bool; 3],
    by_score: bool,
    chooser: bool,
    query: String,
    all_recent: bool,
    /// wizard step (studio.rs)
    pub step: usize,
    /// reel: moments from other demos (the open demo's picks move here when the demo changes)
    pub reel: Vec<reel::Entry>,
    /// the open demo's picks were touched, so they stay in the reel when the demo changes
    touched: bool,
    adding: bool,
}

impl Default for DemoUi {
    fn default() -> Self {
        let reel = reel::load();
        let mut d=Self::with_reel(reel, clipforge_core::settings::legacy("cf-moment-sort").is_none_or(|s| s != "round"));
        d.basket=BasketUi::load();
        d
    }
}

impl DemoUi {
    /// Pure constructor for editor/cache tests; the live default loads the reel.
    fn with_reel(reel: Vec<reel::Entry>, by_score: bool) -> Self {
        let mut order = Vec::new();
        for entry in &reel {
            if !order.iter().any(|p: &String| normalized_demo_path(p) == normalized_demo_path(&entry.demo)) {
                order.push(entry.demo.clone());
            }
        }
        DemoUi {
            req: 0,
            parsed: None,
            stamp: None,
            cache: Vec::new(),
            remembered_choices: HashMap::new(),
            known_stamps: HashMap::new(),
            aliases: HashMap::new(),
            order,
            open_return: None,
            pending_restore: None,
            info_req: None,
            load_errors: HashMap::new(),
            loaded_best: HashMap::new(),
            bulk: BulkUi::default(),
            basket: BasketUi::default(),
            score_min: ScoreMin::default(),
            score_strict: false,
            score_scope: Scope::default(),
            score_global: false,
            score_page: 0,
            score_expanded: None,
            opening: None,
            unpacking: false,
            error: None,
            fix_note: None,
            info: None,
            info_busy: false,
            player: None,
            picked: BTreeSet::new(),
            group_picks_explicit: false,
            individual: IndividualSelection::default(),
            filter: [true; 4],
            categories: [false; 3],
            by_score,
            chooser: false,
            query: String::new(),
            all_recent: false,
            step: 0,
            reel,
            touched: false,
            adding: false,
        }
    }
}

/// Individual selections use the event identity, not just its round. A collateral can
/// contain two different victims at the same tick.
#[derive(Debug, Clone, Default)]
struct IndividualSelection {
    active: bool,
    round: Option<u32>,
    picked: BTreeSet<KillId>,
}

impl IndividualSelection {
    fn reset_picks(&mut self) {
        self.round = None;
        self.picked.clear();
    }

    fn set(&mut self, id: KillId, on: bool) {
        if on {
            self.picked.insert(id);
        } else {
            self.picked.remove(&id);
        }
    }

    fn shows(&self, id: &KillId) -> bool {
        self.round.is_none_or(|r| r == id.round)
    }

    fn restore(&mut self, p: &Parsed, player: &str, saved: &BTreeSet<KillId>) {
        self.active = true;
        self.reset_picks();
        self.picked = p.single_kills.iter()
            .filter(|k| k.clip.steamid == player && saved.contains(&k.id))
            .map(|k| k.id.clone()).collect();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RoundFilter(Option<u32>);

impl std::fmt::Display for RoundFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(round) => write!(f, "{}", t!("Round {round}", round)),
            None => f.write_str(t!("All rounds")),
        }
    }
}

/// Demo time, not the round countdown.
fn demo_tick_time(tick: i64) -> String {
    let tenths = ((tick.max(0) as f64 / demo::TICKRATE) * 10.0).floor() as u64;
    format!("{:02}:{:02}.{}", tenths / 600, (tenths / 10) % 60, tenths % 10)
}

/// Both views select into the same queue. Keep this raw union for persistence so
/// deselecting a group later can reveal explicitly selected overlapping frags.
fn raw_selected_clips<'a>(
    p: &'a Parsed, player: &str, rounds: &BTreeSet<u32>, individual: &IndividualSelection,
) -> Vec<&'a Clip> {
    let mut clips: Vec<&Clip> = p.clips.iter()
        .filter(|c| c.steamid == player && rounds.contains(&c.round)).collect();
    let manual_ticks: BTreeSet<_> = p.single_kills.iter()
        .filter(|k| k.clip.steamid == player && individual.picked.contains(&k.id))
        .map(|k| (k.id.round, k.id.tick)).collect();
    clips.extend(p.single_kills.iter()
        .filter(|k| k.clip.steamid == player && manual_ticks.contains(&(k.id.round, k.id.tick)))
        .map(|k| &k.clip));
    clips.sort_by_key(|c| (c.round, c.kill_ticks.first().copied().unwrap_or(c.start)));
    clips
}

/// These are two views of one set of chosen kill identities. Keep the distinction
/// between a grouped recording and individually requested clips for render/reel.
fn selected_ids(p: &Parsed, player: &str, groups: &BTreeSet<u32>, individual: &IndividualSelection) -> BTreeSet<KillId> {
    let mut ids: BTreeSet<_> = p.single_kills.iter()
        .filter(|k| k.clip.steamid == player && individual.picked.contains(&k.id))
        .map(|k| k.id.clone()).collect();
    for group in p.clips.iter().filter(|c| c.steamid == player && groups.contains(&c.round)) {
        ids.extend(demo::covered_single_ids(p, group));
    }
    let ticks: BTreeSet<_> = ids.iter().map(|id| (id.round, id.tick)).collect();
    ids.extend(p.single_kills.iter().filter(|k| k.clip.steamid == player && ticks.contains(&(k.id.round, k.id.tick)))
        .map(|k| k.id.clone()));
    ids
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GroupPick { None, Partial, Full }

fn group_pick(p: &Parsed, group: &Clip, groups: &BTreeSet<u32>, ids: &BTreeSet<KillId>) -> GroupPick {
    if groups.contains(&group.round) {
        return GroupPick::Full;
    }
    let covered = demo::covered_single_ids(p, group);
    let count = covered.iter().filter(|id| ids.contains(*id)).count();
    if count == 0 { GroupPick::None }
    else if count == covered.len() { GroupPick::Full }
    else { GroupPick::Partial }
}

/// Selecting a partial/empty group requests the whole grouped clip. Clearing a
/// full group clears its covered selections in both views, not unrelated frags.
fn toggle_group(p: &Parsed, player: &str, round: u32, groups: &mut BTreeSet<u32>, individual: &mut IndividualSelection) {
    let Some(group) = p.clips.iter().find(|c| c.steamid == player && c.round == round) else { return };
    let ids = selected_ids(p, player, groups, individual);
    match group_pick(p, group, groups, &ids) {
        GroupPick::Full => {
            groups.remove(&round);
            let ticks: BTreeSet<_> = demo::covered_single_ids(p, group).into_iter().map(|id| (id.round, id.tick)).collect();
            individual.picked.retain(|id| !ticks.contains(&(id.round, id.tick)));
        }
        GroupPick::None | GroupPick::Partial => { groups.insert(round); }
    }
}

/// A whole group cannot exclude one of its kills. Unchecking a covered frag
/// therefore converts the remaining kills to exact individual picks.
fn set_individual_synced(p: &Parsed, player: &str, id: KillId, on: bool, groups: &mut BTreeSet<u32>, individual: &mut IndividualSelection, settings: &ClipSettings) {
    if !p.single_kills.iter().any(|k| k.clip.steamid == player && k.id == id) { return; }
    // Same-tick collateral kills cannot be recorded separately; one checkbox action
    // selects/deselects the whole physical event and keeps both views honest.
    let peers: BTreeSet<_> = p.single_kills.iter()
        .filter(|k| k.clip.steamid == player && k.id.round == id.round && k.id.tick == id.tick)
        .map(|k| k.id.clone()).collect();
    if on {
        individual.picked.extend(peers);
        return;
    }
    let explicitly_selected = peers.iter().any(|peer| individual.picked.contains(peer));
    individual.picked.retain(|other| !peers.contains(other));
    let covered: Vec<_> = p.clips.iter()
        .filter(|c| c.steamid == player && groups.contains(&c.round))
        .map(|c| (c, demo::covered_single_ids(p, c)))
        .filter(|(group, ids)| ids.iter().any(|id| peers.contains(id)) ||
            (explicitly_selected && peers.iter().any(|peer| job::group_covers_kill(group, peer, settings))))
        .map(|(group, ids)| (group.round, ids)).collect();
    for (round, ids) in covered {
        groups.remove(&round);
        individual.picked.extend(ids.into_iter().filter(|other| !peers.contains(other)));
    }
}

fn switch_individual_view(individual: &mut IndividualSelection, active: bool) {
    individual.active = active;
}

/// Effective copy for queue counts and skin ranges of other demos. The saved
/// reel and the render input still use raw entries (the backend normalizes those
/// without losing the full hurt data from each entry).
fn effective_reel_entries(raw: Vec<reel::Entry>, settings: &ClipSettings) -> Vec<reel::Entry> {
    let mut sources: Vec<Vec<reel::Entry>> = Vec::new();
    for entry in raw {
        if let Some(source) = sources.iter_mut().find(|source| {
            source[0].demo == entry.demo && source[0].clip.steamid == entry.clip.steamid
        }) {
            source.push(entry);
        } else {
            sources.push(vec![entry]);
        }
    }
    let mut out = Vec::new();
    for source in sources {
        let Some(first) = source.first() else { continue };
        let clips = job::normalize_selected_clips_for_render(&first.clip.steamid, source.iter().map(|e| e.clip.clone()).collect(), settings);
        for clip in clips {
            let mut effective = (*first).clone();
            effective.frame_identity_uncertain=source.iter().any(|e| e.frame_identity_uncertain || e.source_stamp!=first.source_stamp);
            // The previous compact queue only needed the first source metadata.
            // Basket weapon labels must describe the actual normalized clip.
            effective.weapons=source.iter().filter(|e|{
                let raw=&e.clip;
                if raw.round!=clip.round{return false;}
                if clip.kind!="single" && raw.kind!="single"{return true;}
                raw.raw_ticks.iter().chain(raw.kill_ticks.iter()).any(|t|clip.raw_ticks.contains(t)||clip.kill_ticks.contains(t))
            }).flat_map(|e|e.weapons.iter().cloned()).collect();
            effective.weapons.sort();effective.weapons.dedup();
            effective.clip = clip;
            out.push(effective);
        }
    }
    out
}

/// View preferences and exact choices travel with the demo, not with the
/// currently visible page. Group signatures protect against reusing an old
/// round selection if the source file changed to a different match.
#[derive(Clone, Debug)]
struct EditorChoice {
    player: Option<String>,
    picked: BTreeSet<u32>,
    group_signatures: HashMap<u32, (Vec<i64>, Vec<String>)>,
    group_picks_explicit: bool,
    individual: IndividualSelection,
    filter: [bool; 4],
    categories: [bool; 3],
    by_score: bool,
    touched: bool,
}

impl EditorChoice {
    fn revalidate(&mut self, parsed: &Parsed) {
        let Some(player) = self.player.clone().filter(|id| parsed.players.iter().any(|p| p.id == *id)) else {
            self.player = None;
            self.clear_picks();
            self.individual.round = None;
            return;
        };
        let signatures = &self.group_signatures;
        self.picked.retain(|round| parsed.clips.iter().any(|c| {
            &c.round == round && c.steamid == player &&
                signatures.get(round).is_some_and(|(ticks, victims)| {
                    *ticks == c.kill_ticks && *victims == c.victims
                })
        }));
        self.individual.picked.retain(|id| parsed.single_kills.iter().any(|k| k.clip.steamid == player && k.id == *id));
        if self.individual.round.is_some_and(|round| !parsed.single_kills.iter().any(|k| k.clip.steamid == player && k.id.round == round)) {
            self.individual.round = None;
        }
    }

    fn clear_picks(&mut self) {
        self.picked.clear();
        self.group_signatures.clear();
        self.individual.picked.clear();
        self.group_picks_explicit = true;
        self.touched = false;
    }
}

/// Only the chosen POV's renderable best entries survive model-cache eviction.
/// These contain bounded clip metadata; they never retain a full Parsed model.
#[derive(Clone, Debug)]
struct LoadedBest {
    path: String,
    stamp: DemoStamp,
    player: Option<String>,
    entries: Vec<reel::Entry>,
    covered: HashMap<u32, BTreeSet<KillId>>,
    ranked: Vec<score_ui::RankedCandidate>,
}

fn bulk_default_player(players: &[demo::Player], wanted: &[String]) -> Option<String> {
    let valid=|p: &demo::Player|p.slot.is_some_and(|slot|(1..=10).contains(&slot));
    wanted.iter().find(|id|players.iter().any(|p|&p.id==*id && valid(p))).cloned()
        .or_else(||players.iter().find(|p|valid(p)).map(|p|p.id.clone()))
        .or_else(||first_player(players,wanted))
}

impl LoadedBest {
    fn new(parsed: &Parsed, player: Option<String>, title: &str, map: &str) -> Option<Self> {
        let stamp = parsed.source_stamp.clone()?;
        let entries = player.as_ref().map_or_else(Vec::new, |id| reel::best_entries(parsed, id, title, map));
        let covered = parsed.clips.iter().filter(|c| player.as_ref()==Some(&c.steamid)).map(|clip| (clip.round,
            demo::covered_single_ids(parsed, clip).into_iter().collect())).collect();
        let ranked = player.as_ref().map_or_else(Vec::new, |id| score_ui::candidates(parsed,id,title,map));
        Some(Self { path: parsed.path.clone(), stamp, player, entries, covered, ranked })
    }
}

/// Best is additive, but a group deliberately left as individual frags is
/// not expanded. Return the actual grouped entries to enqueue and partials
/// left intact. The same choice is used by active and evicted editors.
fn add_loaded_best(choice: &mut EditorChoice, best: &LoadedBest, strict: bool) -> (Vec<reel::Entry>, usize) {
    if choice.player != best.player { return (Vec::new(), 0); }
    let manual_ticks: BTreeSet<_> = choice.individual.picked.iter().map(|id| (id.round, id.tick)).collect();
    let mut entries = Vec::new();
    let mut kept = 0;
    for entry in &best.entries {
        if !score_ui::strict_ok(&entry.clip, strict) { continue; }
        let round = entry.clip.round;
        if !choice.picked.contains(&round)
            && best.covered.get(&round).is_some_and(|ids| ids.iter().any(|id| manual_ticks.contains(&(id.round,id.tick)))) {
            kept += 1;
            continue;
        }
        choice.picked.insert(round);
        choice.group_signatures.insert(round, (entry.clip.kill_ticks.clone(), entry.clip.victims.clone()));
        entries.push(entry.clone());
    }
    if !entries.is_empty() {
        choice.group_picks_explicit = true;
        choice.touched = true;
    }
    (entries, kept)
}

#[derive(Default)]
struct BulkReport {
    total: usize,
    done: usize,
    added: usize,
    reused: usize,
    duplicates: usize,
    errors: Vec<(String,String)>,
    cancelled: bool,
}

struct BulkRun {
    id: u64,
    planning: bool,
    queue: VecDeque<archive::Demo>,
    current: Option<String>,
    wanted: Vec<String>,
    report: BulkReport,
}

#[derive(Default)]
struct BulkUi {
    serial: u64,
    run: Option<BulkRun>,
    report: Option<BulkReport>,
    best_checking: Option<u64>,
    best_ranked: bool,
    best_note: Option<String>,
    best_errors: Vec<String>,
}

impl BulkUi {
    fn busy(&self) -> bool { self.run.is_some() || self.best_checking.is_some() }
    fn token(&mut self) -> u64 { self.serial = self.serial.wrapping_add(1); self.serial }
    fn accepts(&self, id: u64) -> bool { self.run.as_ref().is_some_and(|run| run.id == id) }

    fn finish(&mut self, cancelled: bool) {
        if let Some(mut run) = self.run.take() {
            run.report.cancelled = cancelled;
            self.report = Some(run.report);
        }
    }
}

struct CachedEditor {
    key: String,
    stamp: DemoStamp,
    parsed: Parsed,
    info: Option<Value>,
    info_req: Option<u64>,
    fix_note: Option<String>,
    choice: EditorChoice,
}

impl CachedEditor {
    fn matches(&self, stamp: Option<&DemoStamp>) -> bool {
        stamp == Some(&self.stamp)
    }
}

/// The fallback for missing paths is Windows lexical identity; valid paths
/// additionally use the parser's canonical fingerprint, so aliases share one reel row.
fn saved_group_matches(parsed: &Parsed, entry: &reel::Entry) -> bool {
    if entry.clip.kind == "single" { return false; }
    let changed = entry.source_stamp.as_ref().is_some_and(|stamp| Some(stamp) != parsed.source_stamp.as_ref());
    parsed.clips.iter().any(|clip| {
        clip.steamid == entry.clip.steamid && clip.round == entry.clip.round &&
            (!changed || (clip.kill_ticks == entry.clip.kill_ticks &&
                clip.raw_ticks == entry.clip.raw_ticks && clip.victims == entry.clip.victims))
    })
}

fn normalized_demo_path(path: &str) -> String {
    let path = path.replace('\\', "/").to_ascii_lowercase();
    if let Some(rest) = path.strip_prefix("//?/unc/") {
        format!("//{rest}")
    } else {
        path.strip_prefix("//?/").unwrap_or(&path).to_string()
    }
}

/// A match round from the chosen player's view: their moment in that round, if any
struct RoundView<'a> {
    round: u32,
    clip: Option<&'a Clip>,
}

impl RoundView<'_> {
    fn kind(&self) -> Option<&str> {
        self.clip.map(|c| c.kind.as_str())
    }
    fn score(&self) -> u32 {
        self.clip.map_or(0, |c| c.score)
    }
}

fn kind_idx(k: &str) -> usize {
    KINDS.iter().position(|x| x.0 == k).unwrap_or(2)
}

/// A tag is accepted only when present in the parsed clip. Never derive one-shot from HS,
/// or flick/airborne from score, weapon, previous selection, or any unavailable field.
fn detected_categories(clip: &Clip) -> [bool; 3] {
    let mut matched = [false; 3];
    for tag in &clip.tags {
        let key = demo::norm_tag(tag);
        if let Some(i) = MOMENT_CATEGORIES.iter().position(|(id, _)| *id == key.as_str()) {
            matched[i] = true;
        }
    }
    matched
}

/// No checked categories means all; checked categories combine by OR. Independent view
/// filters (kind and round) still restrict the displayed items.
fn category_matches(categories: &[bool; 3], clip: &Clip) -> bool {
    !categories.iter().any(|&on| on) ||
        categories.iter().zip(detected_categories(clip)).any(|(&on, found)| on && found)
}

fn count_categories<'a>(clips: impl IntoIterator<Item = &'a Clip>) -> [usize; 3] {
    let mut counts = [0; 3];
    for clip in clips {
        for (i, found) in detected_categories(clip).into_iter().enumerate() {
            if found { counts[i] += 1; }
        }
    }
    counts
}

/// Keep the existing lead tag and prioritise distinguished categories in the remaining
/// five badge slots. Deduplicate canonical/localized tags (e.g. jumping and its translation).
fn grouped_tag_labels(clip: &Clip, lead: &str) -> Vec<String> {
    let mut tags = Vec::new();
    let mut push = |label: String| {
        if label != lead && !tags.contains(&label) {
            tags.push(label);
        }
    };
    for (i, yes) in detected_categories(clip).into_iter().enumerate() {
        if yes { push(demo::tag_label(MOMENT_CATEGORIES[i].0)); }
    }
    for tag in &clip.tags {
        if !demo::norm_tag(tag).starts_with("clutch") {
            push(demo::tag_label(tag));
        }
    }
    tags.truncate(5);
    tags
}

fn kind_color(k: &str) -> Color {
    match k {
        "ace" => col(ACC),
        "clutch" => col(TEAL),
        "skill" => col(SKILL),
        _ => col(TEXT),
    }
}

fn fmt_size(b: u64) -> String {
    if b > 1_000_000 { format!("{:.1} MB", b as f64 / 1e6) } else { format!("{:.0} KB", b as f64 / 1e3) }
}

fn same_file(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.chars().zip(b.chars()).all(|(a, b)| a.eq_ignore_ascii_case(&b) || matches!((a, b), ('/', '\\') | ('\\', '/')))
}

/// The first of the wanted players who is in the demo, otherwise the best one
fn first_player(players: &[demo::Player], wanted: &[String]) -> Option<String> {
    let found = wanted.iter().find(|id| players.iter().any(|p| p.id == **id));
    found.cloned().or_else(|| players.first().map(|p| p.id.clone()))
}

fn file_name(p: &str) -> &str {
    p.rsplit(['\\', '/']).next().unwrap_or(p)
}

impl DemoUi {
    /// How many moments go to the render: picked in the open demo plus the other demos of the reel
    pub fn picked_len(&self, settings: &ClipSettings) -> usize {
        self.mine(settings).len() + self.others(settings).len()
    }

    fn current_path(&self) -> Option<&str> {
        self.parsed.as_ref().map(|p| p.path.as_str())
    }

    fn key(&self, path: &str) -> String {
        let lexical = normalized_demo_path(path);
        self.aliases.get(&lexical).cloned().unwrap_or(lexical)
    }

    fn remember_path(&mut self, path: &str, stamp: Option<&DemoStamp>) -> String {
        let lexical = normalized_demo_path(path);
        let key = stamp.map(|s| normalized_demo_path(&s.canonical.to_string_lossy()))
            .unwrap_or_else(|| self.key(path));
        self.aliases.insert(lexical, key.clone());
        if !self.order.iter().any(|p| self.key(p) == key) {
            self.order.push(path.to_string());
        }
        key
    }

    fn ordered_paths(&self) -> Vec<String> {
        let mut seen = BTreeSet::new();
        self.order.iter()
            .chain(self.cache.iter().map(|c| &c.parsed.path))
            .chain(self.current_path().map(str::to_string).iter())
            .chain(self.reel.iter().map(|e| &e.demo))
            .chain(self.opening.iter())
            .filter(|path| seen.insert(self.key(path)))
            .cloned().collect()
    }

    fn order_rank(&self, path: &str) -> usize {
        let key = self.key(path);
        self.order.iter().position(|p| self.key(p) == key).unwrap_or(usize::MAX)
    }

    pub(crate) fn sort_render_sources(&self, sources: &mut [job::Source]) {
        sources.sort_by_key(|s| self.order_rank(&s.demo));
    }

    fn sort_reel(&mut self) {
        let mut entries = std::mem::take(&mut self.reel);
        entries.sort_by_key(|e| self.order_rank(&e.demo));
        self.reel = entries;
    }

    fn refresh_active_best(&mut self, title: &str, map: &str) {
        let Some(p) = &self.parsed else { return };
        let key = self.key(&p.path);
        if let Some(best) = LoadedBest::new(p, self.player.clone(), title, map) {
            self.loaded_best.insert(key, best);
        }
    }

    fn warm_archive_best(&mut self, path: &str, stamp: &DemoStamp, title: &str, map: &str) -> bool {
        let key = self.remember_path(path, Some(stamp));
        if self.current_path().is_some_and(|p| self.key(p) == key) && self.stamp.as_ref() == Some(stamp) {
            if self.loaded_best.get(&key).is_some_and(|best|&best.stamp==stamp && best.player==self.player) {
                return true;
            }
            self.refresh_active_best(title,map);
            return self.loaded_best.get(&key).is_some_and(|best| &best.stamp == stamp);
        }
        if let Some(cached) = self.cache.iter().find(|c| c.key == key && c.matches(Some(stamp))) {
            if self.loaded_best.get(&key).is_some_and(|best|&best.stamp==stamp && best.player==cached.choice.player) {
                return true;
            }
            if let Some(best) = LoadedBest::new(&cached.parsed, cached.choice.player.clone(), title, map) {
                self.loaded_best.insert(key, best);
                return true;
            }
        }
        self.loaded_best.get(&key).is_some_and(|best| &best.stamp == stamp)
            && self.remembered_choices.get(&key).is_some_and(|(known,choice)| known == stamp &&
                self.loaded_best.get(&key).is_some_and(|best| best.player == choice.player))
    }

    /// Build an editor for a newly imported or changed source, with NO new
    /// automatic picks. Existing remembered/reel selections are revalidated.
    fn bulk_choice(&self, key: &str, p: &Parsed, wanted: &[String]) -> EditorChoice {
        if let Some(mut choice) = self.cache.iter().find(|c| c.key == key).map(|c| c.choice.clone())
            .or_else(|| self.remembered_choices.get(key).map(|(_,c)| c.clone())) {
            choice.revalidate(p);
            if choice.player.is_none() { choice.player = bulk_default_player(&p.players,wanted); }
            return choice;
        }
        let saved: Vec<_> = self.reel.iter().filter(|e| self.key(&e.demo) == key).collect();
        let back = saved.first().map(|e|e.clip.steamid.clone()).filter(|id|p.players.iter().any(|x| &x.id == id));
        let player = back.clone().or_else(||bulk_default_player(&p.players,wanted));
        let picked: BTreeSet<_> = saved.iter().filter(|e| back.as_ref() == Some(&e.clip.steamid) && saved_group_matches(p,e))
            .map(|e|e.clip.round).collect();
        let group_signatures = p.clips.iter().filter(|c|player.as_ref()==Some(&c.steamid) && picked.contains(&c.round))
            .map(|c|(c.round,(c.kill_ticks.clone(),c.victims.clone()))).collect();
        let selected_solos: BTreeSet<_> = saved.iter().filter(|e|back.as_ref()==Some(&e.clip.steamid))
            .flat_map(|e|e.clip.single_ids()).collect();
        let mut individual = IndividualSelection::default();
        if let Some(id) = &back {
            if !selected_solos.is_empty() { individual.restore(p,id,&selected_solos); }
        }
        EditorChoice {
            player,picked,group_signatures,group_picks_explicit:true,individual,filter:[true;4],categories:[false;3],
            by_score:self.by_score, touched:!saved.is_empty(),
        }
    }

    /// Install a parsed archive entry as a background editor without changing
    /// the active demo. With no visible editor the first success may open it.
    fn install_archive_loaded(&mut self, item: &archive::Demo, loaded: demo::ArchiveLoaded, wanted: &[String]) -> Result<bool, String> {
        let demo::ArchiveLoaded { parsed,stamp,info } = loaded;
        let key = self.remember_path(&item.path, Some(&stamp));
        self.remember_path(&parsed.path,Some(&stamp));
        let title = item.name();
        let map = info.as_ref().and_then(|i|i["map"].as_str()).unwrap_or_else(||item.map());

        // Never overwrite an editor that the user is currently changing.
        if self.current_path().is_some_and(|p|self.key(p)==key) {
            if self.stamp.as_ref()==Some(&stamp) {
                self.refresh_active_best(title,map);
                return Ok(true);
            }
            return Err(t!("Selected demo changed: {path}. Open it again before recording.", path = item.path));
        }
        if self.opening.as_deref().is_some_and(|path|self.key(path)==key) {
            // The user's own parse completion installs and chooses the POV.
            return Ok(true);
        }
        if self.warm_archive_best(&parsed.path,&stamp,title,map) { return Ok(true); }

        let choice = self.bulk_choice(&key,&parsed,wanted);
        let had_reel = self.reel.iter().any(|e|self.key(&e.demo)==key);
        let fresh_entries: Vec<_> = if had_reel {
            choice.player.as_ref().map_or_else(Vec::new, |player| {
                raw_selected_clips(&parsed,player,&choice.picked,&choice.individual).into_iter()
                    .filter_map(|clip|reel::entry(&parsed,clip,title,map)).collect()
            })
        } else { Vec::new() };
        if let Some(best)=LoadedBest::new(&parsed,choice.player.clone(),title,map) {
            self.loaded_best.insert(key.clone(),best);
        }
        self.known_stamps.insert(key.clone(),stamp.clone());
        self.load_errors.remove(&key);
        self.cache.retain(|editor|editor.key!=key);
        self.remembered_choices.remove(&key);
        if had_reel {
            self.forget_reel_path(&parsed.path);
            self.reel.extend(fresh_entries);
            self.sort_reel();
        }
        let fix_note=parsed.fixed.as_ref().map(|f|f.text());
        let editor=CachedEditor { key,stamp,parsed,info,info_req:None,fix_note,choice };
        if self.parsed.is_none() && self.opening.is_none() {
            let path=editor.parsed.path.clone();
            self.install_cached(editor);
            if self.forget_reel_path(&path) { self.touched=true; }
        } else {
            self.cache.push(editor);
            self.evict_unpinned();
        }
        Ok(false)
    }

    /// Add verified best moments to active/cached/evicted choices and the
    /// existing raw reel. The final normalizer handles overlaps as before.
    fn apply_bulk_best(&mut self, key: &str, stamp: &DemoStamp) -> Option<(usize,usize)> {
        let best=self.loaded_best.get(key)?.clone();
        if &best.stamp!=stamp { return None; }
        let strict=self.score_strict;
        if self.current_path().is_some_and(|p|self.key(p)==key) && self.stamp.as_ref()==Some(stamp) {
            let mut choice=self.snapshot();
            let previously=choice.picked.len();
            let (_,kept)=add_loaded_best(&mut choice,&best,strict);
            let added=choice.picked.len().saturating_sub(previously);
            self.install_choice(choice);
            return Some((added,kept));
        }

        let (entries,kept)=if let Some(cached)=self.cache.iter_mut().find(|c|c.key==key && c.matches(Some(stamp))) {
            add_loaded_best(&mut cached.choice,&best,strict)
        } else if let Some((known,choice))=self.remembered_choices.get_mut(key) {
            if &*known!=stamp { return None; }
            add_loaded_best(choice,&best,strict)
        } else { return None };
        let mut added=0;
        for entry in entries {
            if !self.reel.iter().any(|e|self.key(&e.demo)==key && e.clip.steamid==entry.clip.steamid &&
                e.clip.round==entry.clip.round && e.clip.kind!="single") {
                self.reel.push(entry);
                added+=1;
            }
        }
        self.sort_reel();
        Some((added,kept))
    }

    /// Score-based automatic selection follows the same source-validation and
    /// cached/evicted editor path as R6 Best All. Both solo and grouped entries
    /// can be appended, retaining earlier manual picks.
    fn apply_bulk_ranked(&mut self, key: &str, stamp: &DemoStamp) -> Option<(usize,usize)> {
        let best=self.loaded_best.get(key)?.clone();
        if &best.stamp!=stamp { return None; }
        let (min,strict,scope)=(self.score_min,self.score_strict,self.score_scope);
        if self.current_path().is_some_and(|p|self.key(p)==key) && self.stamp.as_ref()==Some(stamp) {
            let mut choice=self.snapshot();
            let (entries,kept)=score_ui::add_ranked(&mut choice,&best,min,strict,scope);
            self.install_choice(choice);
            return Some((entries.len(),kept));
        }
        let (entries,kept)=if let Some(cached)=self.cache.iter_mut().find(|c|c.key==key && c.matches(Some(stamp))) {
            score_ui::add_ranked(&mut cached.choice,&best,min,strict,scope)
        } else if let Some((known,choice))=self.remembered_choices.get_mut(key) {
            if &*known!=stamp {return None;}
            score_ui::add_ranked(choice,&best,min,strict,scope)
        } else {return None};
        let mut added=0;
        for entry in entries {
            if !self.reel.iter().any(|e|self.key(&e.demo)==key && e.clip.steamid==entry.clip.steamid &&
                e.clip.round==entry.clip.round &&
                if entry.clip.kind=="single" {e.clip.single_id()==entry.clip.single_id()} else {e.clip.kind!="single"}) {
                self.reel.push(entry);
                added+=1;
            }
        }
        self.sort_reel();
        Some((added,kept))
    }

    fn snapshot(&self) -> EditorChoice {
        let group_signatures = self.my_clips().into_iter()
            .filter(|c| self.picked.contains(&c.round))
            .map(|c| (c.round, (c.kill_ticks.clone(), c.victims.clone()))).collect();
        EditorChoice {
            player: self.player.clone(), picked: self.picked.clone(), group_signatures,
            group_picks_explicit: self.group_picks_explicit, individual: self.individual.clone(),
            filter: self.filter, categories: self.categories, by_score: self.by_score, touched: self.touched,
        }
    }

    fn install_choice(&mut self, choice: EditorChoice) {
        self.player = choice.player;
        self.picked = choice.picked;
        self.group_picks_explicit = choice.group_picks_explicit;
        self.individual = choice.individual;
        self.filter = choice.filter;
        self.categories = choice.categories;
        self.by_score = choice.by_score;
        self.touched = choice.touched;
    }

    /// Move the heavy parsed state instead of cloning on every edit switch.
    fn stash_active(&mut self, was_touched: bool) -> Option<String> {
        let mut choice = self.snapshot();
        choice.touched |= was_touched;
        let parsed = self.parsed.take()?;
        let key = self.key(&parsed.path);
        let stamp = self.stamp.take();
        let info = self.info.take();
        let info_req = self.info_req.take();
        let fix_note = self.fix_note.take();
        self.info_busy = false;
        // A missing/unverifiable source can never be an instant cache hit.
        if let Some(stamp) = stamp {
            self.cache.retain(|cached| cached.key != key);
            self.cache.push(CachedEditor { key: key.clone(), stamp, parsed, info, info_req, fix_note, choice });
            self.evict_unpinned();
            Some(key)
        } else {
            None
        }
    }

    fn evict_unpinned(&mut self) {
        // Keep the typical small working reel immediately available, but don't
        // retain an unbounded copy of Parsed/info when many demos are queued.
        const MAX_INACTIVE: usize = 8;
        let pinned: BTreeSet<_> = self.reel.iter().map(|e| self.key(&e.demo)).collect();
        while self.cache.len() > MAX_INACTIVE {
            let index = self.cache.iter().position(|c| !pinned.contains(&c.key)).unwrap_or(0);
            let dropped = self.cache.remove(index);
            self.remembered_choices.insert(dropped.key, (dropped.stamp, dropped.choice));
        }
    }

    fn take_cached(&mut self, key: &str) -> Option<CachedEditor> {
        let index = self.cache.iter().position(|c| c.key == key)?;
        Some(self.cache.remove(index))
    }

    fn install_cached(&mut self, cached: CachedEditor) {
        self.stamp = Some(cached.stamp);
        self.parsed = Some(cached.parsed);
        self.info = cached.info;
        self.info_req = cached.info_req;
        self.info_busy = self.info_req.is_some();
        self.fix_note = cached.fix_note;
        self.install_choice(cached.choice);
        self.opening = None;
        self.unpacking = false;
        self.pending_restore = None;
        self.open_return = None;
        self.step = 0;
    }

    fn forget_reel_path(&mut self, path: &str) -> bool {
        let key = self.key(path);
        let before = self.reel.len();
        let aliases = &self.aliases;
        self.reel.retain(|e| {
            let lexical = normalized_demo_path(&e.demo);
            aliases.get(&lexical).unwrap_or(&lexical) != &key
        });
        before != self.reel.len()
    }

    fn clear_cached_picks(&mut self, path: Option<&str>) {
        let key = path.map(|p| self.key(p));
        for cached in &mut self.cache {
            if key.as_ref().is_none_or(|k| k == &cached.key) {
                cached.choice.clear_picks();
            }
        }
        for (cached, (_, choice)) in &mut self.remembered_choices {
            if key.as_ref().is_none_or(|k| k == cached) {
                choice.clear_picks();
            }
        }
        self.evict_unpinned();
    }

    fn is_current_request(&self, req: u64) -> bool {
        self.req == req
    }

    fn recover_previous(&mut self, stamp_for: impl Fn(&str) -> Option<DemoStamp>) -> bool {
        let Some(key) = self.open_return.take() else { return false };
        let Some(cached) = self.take_cached(&key) else { return false };
        let path = cached.parsed.path.clone();
        if cached.matches(stamp_for(&path).as_ref()) {
            self.install_cached(cached);
            if self.forget_reel_path(&path) {
                self.touched = true;
                return true; // persist changed reel
            }
        } else {
            // Previous source changed too; retain only its lightweight choices.
            self.remembered_choices.insert(key, (cached.stamp, cached.choice));
        }
        false
    }

    /// Store the result strictly in the editor which requested it. Return
    /// true only if the active editor received a matching, successful result.
    fn apply_info_result(&mut self, req: u64, path: &str, fresh: Option<DemoStamp>, info: Option<Value>) -> bool {
        let key = self.key(path);
        let active = self.info_req == Some(req) && self.current_path().is_some_and(|p| self.key(p) == key);
        if active {
            self.info_req = None;
            self.info_busy = false;
            if fresh.is_some() && self.stamp == fresh {
                if let Some(info) = info {
                    self.info = Some(info);
                    return true;
                }
            }
        } else if let Some(cached) = self.cache.iter_mut().find(|c| c.key == key && c.info_req == Some(req)) {
            cached.info_req = None;
            if cached.matches(fresh.as_ref()) {
                if let Some(info) = info {
                    cached.info = Some(info);
                }
            }
        }
        false
    }

    /// Do not schedule a recording while an editor is changing. Source
    /// fingerprints themselves are checked by the backend before any recording.
    pub(crate) fn render_source_error(&self) -> Option<String> {
        if self.basket.busy() { Some(t!("Wait until kill frame generation finishes.").into()) }
        else if self.bulk.busy() { Some(t!("Wait until archive loading or best selection finishes.").into()) }
        else { self.opening.as_ref().map(|_| t!("Wait until the demo has loaded.").into()) }
    }

    /// Raw reel choices from other demos, for rendering and later restoration.
    pub fn other_reel_entries(&self) -> Vec<reel::Entry> {
        let cur = self.current_path().map(|p| self.key(p));
        let mut entries: Vec<_> = self.reel.iter().filter(|e| Some(self.key(&e.demo)) != cur).cloned().collect();
        // Keep the original addition order even after the active editor changes.
        entries.sort_by_key(|e| self.order_rank(&e.demo));
        // Alias paths must stay one source and not turn identical reel picks
        // into duplicate shots. Preserve the first original path for each source.
        let mut paths: HashMap<String, String> = HashMap::new();
        let mut seen = BTreeSet::new();
        entries.retain_mut(|e| {
            let key = self.key(&e.demo);
            let demo = paths.entry(key.clone()).or_insert_with(|| e.demo.clone());
            e.demo = demo.clone();
            seen.insert((key, e.clip.steamid.clone(), e.clip.round, e.clip.kind.clone(),
                e.clip.kill_ticks.clone(), e.clip.victims.clone()))
        });
        entries
    }

    /// Effective physical clips from other demos: queue display and skin scan.
    pub fn others(&self, settings: &ClipSettings) -> Vec<reel::Entry> {
        effective_reel_entries(self.other_reel_entries(), settings)
    }

    /// For the render: pass the raw combined selection; the backend deduplicates
    /// group coverage and same-tick frags using the same routine as the queue.
    pub fn render_target(&self) -> Option<(Parsed, String, Vec<Clip>)> {
        let clips: Vec<Clip> = self.raw_mine().into_iter().cloned().collect();
        if clips.is_empty() {
            return None;
        }
        Some((self.parsed.as_ref()?.clone(), self.player.clone()?, clips))
    }

    fn raw_mine(&self) -> Vec<&Clip> {
        if self.opening.is_some() {
            return vec![];
        }
        let (Some(p), Some(player)) = (&self.parsed, &self.player) else { return vec![] };
        raw_selected_clips(p, player, &self.picked, &self.individual)
    }

    /// Physical clips in the combined selection (shared backend normalization).
    fn mine(&self, settings: &ClipSettings) -> Vec<Clip> {
        let Some(player) = &self.player else { return vec![] };
        job::normalize_selected_clips_for_render(player, self.raw_mine().into_iter().cloned().collect(), settings)
    }

    /// For skins: demo path, player and ticks of the picked clips
    pub fn skin_target(&self, settings: &ClipSettings) -> Option<(String, String, Vec<(u32, u32)>)> {
        if self.opening.is_some() {
            return None;
        }
        let p = self.parsed.as_ref()?;
        let id = self.player.clone()?;
        let ranges: Vec<(u32, u32)> = self.mine(settings).into_iter().map(|c| (c.start.max(0) as u32, c.end.max(0) as u32)).collect();
        if ranges.is_empty() {
            return None;
        }
        Some((p.path.clone(), id, ranges))
    }

    pub fn info_mut(&mut self) -> Option<&mut Value> {
        self.info.as_mut()
    }

    fn my_clips(&self) -> Vec<&Clip> {
        let (Some(p), Some(id)) = (&self.parsed, &self.player) else { return vec![] };
        p.clips.iter().filter(|c| &c.steamid == id).collect()
    }

    fn selected_ids(&self) -> BTreeSet<KillId> {
        let (Some(p), Some(player)) = (&self.parsed, &self.player) else { return BTreeSet::new() };
        selected_ids(p, player, &self.picked, &self.individual)
    }

    fn group_pick(&self, group: &Clip, ids: &BTreeSet<KillId>) -> GroupPick {
        self.parsed.as_ref().map_or(GroupPick::None, |p| group_pick(p, group, &self.picked, ids))
    }

    fn individual_kills(&self) -> Vec<(usize, &KillMoment)> {
        let (Some(p), Some(id)) = (&self.parsed, &self.player) else { return vec![] };
        let mut kills: Vec<_> = p.single_kills.iter().enumerate()
            .filter(|(_, k)| &k.clip.steamid == id).collect();
        kills.sort_by(|(_, a), (_, b)| a.id.cmp(&b.id));
        kills
    }

    fn rounds(&self) -> Vec<RoundView<'_>> {
        let Some(p) = &self.parsed else { return vec![] };
        let mine = self.my_clips();
        (1..=p.max_round).map(|r| RoundView { round: r, clip: mine.iter().copied().find(|c| c.round == r) }).collect()
    }

    fn shown(&self, r: &RoundView) -> bool {
        self.basket.focus_round.is_none_or(|round|round==r.round) &&
        r.kind().is_some_and(|k| self.filter[kind_idx(k)])
            && r.clip.is_some_and(|c| category_matches(&self.categories, c) && score_ui::shown_score(c,self.score_min))
    }

    fn shown_individual(&self, k: &KillMoment) -> bool {
        self.basket.focus_round.is_none_or(|round|round==k.id.round) && self.individual.shows(&k.id) && category_matches(&self.categories, &k.clip) && score_ui::shown_score(&k.clip,self.score_min)
    }

    /// The badges count confirmed matches in the current mode, after any kind/round filter
    /// but before the category filters (so choosing a category does not hide other counts).
    fn category_counts(&self) -> [usize; 3] {
        if self.individual.active {
            count_categories(self.individual_kills().into_iter()
                .filter(|(_, k)| self.individual.shows(&k.id))
                .map(|(_, k)| &k.clip))
        } else {
            count_categories(self.my_clips().into_iter()
                .filter(|c| self.filter[kind_idx(&c.kind)]))
        }
    }

    /// Strong moments are picked by default: aces, clutches and everything from "Top" (45 points) up
    fn best(&self) -> BTreeSet<u32> {
        let (Some(p), Some(player)) = (&self.parsed,&self.player) else { return BTreeSet::new() };
        let legacy=demo::best_rounds(p, player);
        p.clips.iter().filter(|c| &c.steamid==player && legacy.contains(&c.round) && score_ui::strict_ok(c,self.score_strict)).map(|c|c.round).collect()
    }
}

impl App {
    /// Dossier of the open demo, if it's parsed already
    pub(crate) fn demo_info(&self) -> Option<&Value> {
        if self.demo.opening.is_some() { None } else { self.demo.info.as_ref() }
    }

    /// The player whose moments are being picked
    pub(crate) fn demo_player(&self) -> Option<String> {
        self.demo.player.clone()
    }

    fn refresh_active_best_summary(&mut self) {
        let Some(path)=self.demo.current_path().map(str::to_string) else { return };
        let title=self.demo_title(&path);
        let map=self.demo_map();
        self.demo.refresh_active_best(&title,&map);
    }

    fn cancel_pending_best(&mut self) {
        if self.demo.bulk.best_checking.take().is_some() {
            self.demo.bulk.best_note=Some(t!("Best selection cancelled because choices changed.").into());
        }
    }

    fn cancel_archive_bulk(&mut self) {
        if self.demo.bulk.run.is_some() {
            self.demo.bulk.finish(true);
            self.demo.persist_raw_basket();
        }
    }

    fn start_archive_bulk(&mut self) -> Task<Msg> {
        if self.demo.bulk.busy() || self.demo.opening.is_some() || self.rend.busy_for_selection() || self.arc.list.is_empty() {
            return Task::none();
        }
        self.refresh_active_best_summary();
        let mut wanted=vec![self.my_steamid()];
        wanted.extend(self.demo.player.clone());
        wanted.extend(clipforge_core::steam::steam_ids());
        let list=self.arc.list.clone(); // exactly the current archive, never the game-folder discovery list
        self.demo.step=0;
        let id=self.demo.bulk.token();
        self.demo.bulk.report=None;
        self.demo.bulk.best_note=None;
        self.demo.bulk.best_errors.clear();
        self.demo.bulk.run=Some(BulkRun {
            id, planning:true, queue:VecDeque::new(), current:None, wanted,
            report:BulkReport {total:list.len(), ..Default::default()},
        });
        Task::perform(blocking(move || archive::bulk_candidates(&list)), move |items| Msg::Demo(DMsg::BulkPlanned(id,items)))
    }

    fn archive_bulk_next(&mut self, id:u64) -> Task<Msg> {
        if !self.demo.bulk.accepts(id) { return Task::none(); }
        let item=self.demo.bulk.run.as_mut().and_then(|run|run.queue.pop_front());
        let Some(item)=item else {
            self.demo.bulk.finish(false);
            self.demo.persist_raw_basket();
            return Task::none();
        };
        let stamp=demo::source_stamp(&item.path);
        if stamp.as_ref().is_some_and(|st|self.demo.warm_archive_best(&item.path,st,item.name(),item.map())) {
            let key=self.demo.key(&item.path);
            self.demo.load_errors.remove(&key);
            if let Some(run)=&mut self.demo.bulk.run {
                run.report.done+=1;
                run.report.reused+=1;
                run.current=None;
            }
            // Yield between warm entries too; a huge archive never blocks a UI frame.
            return Task::done(Msg::Demo(DMsg::BulkNext(id)));
        }
        if let Some(run)=&mut self.demo.bulk.run { run.current=Some(item.name().to_string()); }
        let path=item.path.clone();
        Task::perform(blocking(move || demo::load_archive_demo(&path).map(Box::new)),
            move |result| Msg::Demo(DMsg::BulkLoaded(id,item.clone(),result)))
    }

    fn start_best_all_loaded(&mut self, ranked: bool) -> Task<Msg> {
        if self.demo.bulk.busy() || self.demo.opening.is_some() || self.rend.busy_for_selection() { return Task::none(); }
        self.refresh_active_best_summary();
        let targets:Vec<_>=self.demo.ordered_paths().iter().filter_map(|path|{
            let key=self.demo.key(path);
            self.demo.loaded_best.get(&key).map(|best|(key,best.path.clone(),best.stamp.clone()))
        }).collect();
        if targets.is_empty() {
            self.demo.bulk.best_note=Some(t!("Load demos before choosing their best moments.").into());
            return Task::none();
        }
        let id=self.demo.bulk.token();
        self.demo.bulk.best_checking=Some(id);
        self.demo.bulk.best_ranked=ranked;
        self.demo.bulk.best_note=None;
        self.demo.bulk.best_errors.clear();
        // Validate every source off the UI thread, not by reparsing its model.
        Task::perform(blocking(move || targets.into_iter().map(|(key,path,stamp)|{
            let valid=demo::source_stamp(&path).as_ref()==Some(&stamp);
            (key,stamp,valid)
        }).collect()),move |checked|Msg::Demo(DMsg::BestAllChecked(id,checked)))
    }

    /// Switch to a previous, unchanged demo without invoking the parser or
    /// dossier subprocess. Only an uncached or changed source enters loading.
    pub(crate) fn demo_open(&mut self, path: String) -> Task<Msg> {
        if !demofile::is_demo(&path) {
            return Task::none();
        }
        let packed = demofile::is_packed(&path);
        let stamp = if packed { None } else { demo::source_stamp(&path) };
        let key = if packed { self.demo.key(&path) } else { self.demo.remember_path(&path, stamp.as_ref()) };
        let current_key = self.demo.current_path().map(|p| self.demo.key(p));
        if !packed && self.demo.opening.is_none() && current_key.as_ref() == Some(&key)
            && stamp.is_some() && self.demo.stamp == stamp {
            self.demo.chooser = false;
            self.demo.adding = false;
            self.demo.step = 0;
            return Task::none();
        }
        if self.demo.opening.as_ref().is_some_and(|p| self.demo.key(p) == key) {
            return Task::none();
        }
        self.cancel_archive_bulk();
        self.cancel_pending_best();

        // Preserve the last working editor even if the new path fails, and
        // carry its exact raw selections to the reel in original order.
        if self.demo.parsed.is_some() && self.demo.opening.is_none() {
            self.refresh_active_best_summary();
            let touched = self.demo.touched;
            self.carry(&path);
            let previous = self.demo.stash_active(touched);
            self.demo.open_return = previous.filter(|k| k != &key);
        }

        let d = &mut self.demo;
        d.req = d.req.wrapping_add(1);
        d.error = None;
        d.fix_note = None;
        d.adding = false;
        d.opening = Some(path.clone());
        d.unpacking = packed;
        d.chooser = false;
        d.query.clear();
        d.all_recent = false;
        d.pending_restore = None;
        // A newly opened demo starts unfiltered; cached EditorChoice restores its own filters.
        d.categories = [false; 3];
        d.step = 0;
        d.load_errors.remove(&key);
        let req = d.req;
        if packed {
            let cs2 = self.cs2_path();
            return Task::perform(blocking(move || demofile::open_demo(&path, cs2.as_deref())), move |r| Msg::Demo(DMsg::Unpacked(req, r)));
        }

        if let Some(cached) = d.take_cached(&key) {
            if cached.matches(stamp.as_ref()) {
                d.install_cached(cached);
                d.remembered_choices.remove(&key);
                // Re-opening a previously removed demo puts it back into the loaded set.
                let title=file_name(&path).to_string();
                let map=d.info.as_ref().and_then(|i|i["map"].as_str()).unwrap_or("").to_string();
                if !d.loaded_best.contains_key(&key) { d.refresh_active_best(&title,&map); }
                if d.forget_reel_path(&path) {
                    d.touched = true;
                    d.persist_raw_basket();
                }
                // Info already present or its original request still pending.
                // Retry a failed dossier in the background without re-parsing the moments.
                if d.info.is_none() && d.info_req.is_none() {
                    d.info_req = Some(req);
                    d.info_busy = true;
                    let p2 = path.clone();
                    return Task::perform(blocking(move || demo::info(&p2).map(Box::new)), move |r| Msg::Demo(DMsg::Info(req, path.clone(), r)));
                }
                return Task::none();
            }
            // Source changed: never display the stale parsed/info view or render
            // stale reel entries. Revalidate exact picks against the fresh parse.
            d.remembered_choices.insert(key.clone(), (cached.stamp, cached.choice.clone()));
            d.pending_restore = Some((cached.choice, true));
            if d.forget_reel_path(&path) {
                d.persist_raw_basket();
            }
        } else if let Some((old_stamp, choice)) = d.remembered_choices.get(&key).cloned() {
            let changed = stamp.as_ref() != Some(&old_stamp);
            d.pending_restore = Some((choice, changed));
            if changed && d.forget_reel_path(&path) {
                d.persist_raw_basket();
            }
        } else if d.known_stamps.get(&key).is_some_and(|old| stamp.as_ref() != Some(old)) {
            // A previously loaded source was changed after its editor was closed.
            d.forget_reel_path(&path);
            d.persist_raw_basket();
        }

        if let Some(parsed) = demo::cached_parse(&path, 1.5, 2.0) {
            let info = demo::cached_info(&path);
            let actual = parsed.source_stamp.clone();
            return self.demo_update(DMsg::Parsed(req, Ok(Box::new((parsed, info, actual)))));
        }
        Task::perform(
            blocking(move || {
                // 1.5/2 s padding: before/after settings are applied when the job is built.
                // The backend verifies the stable source and may internally retry
                // after a safe parser repair; trust its returned source stamp.
                let parsed = demo::parse(&path, 1.5, 2.0).map_err(|e| demo::error_text(&path, &e))?;
                let after = parsed.source_stamp.clone();
                if after.is_none() || after != demo::source_stamp(&path) {
                    return Err(t!("The demo changed while it was being parsed; open it again").into());
                }
                Ok(Box::new((parsed, demo::cached_info(&path), after)))
            }),
            move |r| Msg::Demo(DMsg::Parsed(req, r)),
        )
    }

    /// Demo switch: exact raw picks, when touched, stay in the reel. The order
    /// is independent of which demo is currently being edited.
    fn carry(&mut self, next: &str) {
        let d = &self.demo;
        let Some(p) = d.parsed.as_ref().filter(|p| d.key(&p.path) != d.key(next) && d.touched && d.opening.is_none()) else { return };
        let title = self.demo_title(&p.path);
        let map = d.info.as_ref().and_then(|i| i["map"].as_str()).map(str::to_string).unwrap_or_else(|| {
            self.arc.list.iter().find(|a| a.path.eq_ignore_ascii_case(&p.path)).map(|a| a.map().to_string()).unwrap_or_default()
        });
        let mine: Vec<reel::Entry> = d.raw_mine().into_iter().filter_map(|c| reel::entry(p, c, &title, &map)).collect();
        let path = p.path.clone();
        let d = &mut self.demo;
        d.forget_reel_path(&path);
        d.reel.extend(mine);
        let mut entries = std::mem::take(&mut d.reel);
        entries.sort_by_key(|e| d.order_rank(&e.demo));
        d.reel = entries;
        d.touched = false;
        d.persist_raw_basket();
    }

    fn demo_failed(&mut self, e: String) -> Task<Msg> {
        let d = &mut self.demo;
        if let Some(path) = d.opening.take() {
            let key = d.key(&path);
            if let Some((choice, _)) = d.pending_restore.take() {
                if let Some(stamp) = d.known_stamps.get(&key).cloned() {
                    d.remembered_choices.insert(key.clone(), (stamp, choice));
                }
            }
            d.load_errors.insert(key, e.clone());
        }
        d.unpacking = false;
        d.pending_restore = None;
        // A failed new file must not erase the working editor. Restore only a
        // still-matching fingerprint, never stale information from a changed file.
        if d.recover_previous(demo::source_stamp) {
            d.persist_raw_basket();
        }
        d.error = Some(e);
        // Existing CS:GO tab error behavior is unchanged.
        if self.tab == crate::tab::CSGO { Task::done(Msg::Cg(crate::csgo_view::CgMsg::Demos(true))) } else { Task::none() }
    }

    pub(crate) fn demo_update(&mut self, m: DMsg) -> Task<Msg> {
        self.now = Instant::now();
        // A newer manual selection takes precedence over a pending global
        // Best validation. Filters are just views and do not cancel it.
        if matches!(&m, DMsg::Player(_) | DMsg::Toggle(_) | DMsg::SetIndividual(..)
            | DMsg::AllIndividual | DMsg::ClearIndividual | DMsg::ClearAllPicks
            | DMsg::Best | DMsg::All | DMsg::Clear | DMsg::Close
            | DMsg::ScoreMinimum(_) | DMsg::ScoreStrict(_) | DMsg::ScoreScope(_)
            | DMsg::ReelRemove(_) | DMsg::ReelClear | DMsg::Pick | DMsg::BasketEdit(_) | DMsg::BasketRemove(_)) {
            self.cancel_pending_best();
        }
        if matches!(&m,DMsg::Open(_) | DMsg::Player(_) | DMsg::Close) {self.demo.basket.focus_round=None;}
        match m {
            DMsg::BasketRefresh => return self.basket_sync(false,true),
            DMsg::BasketLookupDone(results) => self.basket_lookup_done(results),
            DMsg::BasketGenerate => return self.basket_generate(),
            DMsg::BasketGenerated(results) => self.basket_generated(results),
            DMsg::BasketCancelGeneration => self.basket_cancel_generation(),
            DMsg::BasketEdit(k) => return self.basket_edit(k),
            DMsg::BasketRemove(k) => self.basket_remove(k),
            DMsg::BasketMove(k,delta) => self.basket_move(k,delta),
            DMsg::BasketPage(page) => self.demo.basket.page=page,
            DMsg::BasketFocusClear => {self.demo.basket.focus_round=None;self.demo.individual.round=None;}
            DMsg::Pick => {
                self.cancel_archive_bulk();
                return Task::perform(
                    blocking(|| rfd::FileDialog::new().add_filter("CS2 demo", &demofile::EXTS).pick_file().map(|p| p.to_string_lossy().into_owned())),
                    |p| Msg::Demo(DMsg::Picked(p)),
                );
            }
            DMsg::Picked(Some(p)) | DMsg::Open(p) => return self.demo_open(p),
            DMsg::Picked(None) => {}
            DMsg::Unpacked(req, r) => {
                if !self.demo.is_current_request(req) {
                    return Task::none();
                }
                return match r {
                    Ok(p) => { self.demo.opening = None; self.demo_open(p) }
                    Err(e) => self.demo_failed(e),
                };
            }
            DMsg::Parsed(req, r) => {
                if !self.demo.is_current_request(req) {
                    return Task::none();
                }
                match r {
                    Err(e) => return self.demo_failed(e),
                    Ok(b) => {
                        let (p, cached, stamp) = *b;
                        if stamp != demo::source_stamp(&p.path) {
                            return self.demo_failed(t!("The demo changed while it was being parsed; open it again").into());
                        }
                        let requested = self.demo.opening.take();
                        // your own account, then the player chosen before, then your other accounts
                        let before = self.demo.player.clone().or_else(|| self.cg.pick.last().map(|p| p.clip.steamid.clone()));
                        let mut wanted = vec![self.my_steamid()];
                        wanted.extend(before);
                        wanted.extend(clipforge_core::steam::steam_ids());
                        let d = &mut self.demo;
                        if let Some(path) = requested.as_ref() {
                            d.remember_path(path, stamp.as_ref());
                        }
                        d.remember_path(&p.path, stamp.as_ref());
                        if let Some(stamp) = &stamp {
                            let key = d.key(&p.path);
                            d.known_stamps.insert(key, stamp.clone());
                        }
                        d.stamp = stamp;
                        d.open_return = None;
                        d.info_req = None;
                        d.info_busy = false;
                        d.fix_note = p.fixed.as_ref().map(|f| f.text());
                        d.player = first_player(&p.players, &wanted);
                        archive::opened(&mut self.arc.list, &p.path, p.size, p.clips.len() as u32);
                        // feats of your own accounts go to the Profile achievements
                        let (bp, bs, bc) = (p.path.clone(), p.size, p.clips.iter().chain(&p.defuse_badges).cloned().collect::<Vec<_>>());
                        std::thread::spawn(move || clipforge_core::badges::record_demo(&bp, bs, &bc));
                        let path = p.path.clone();
                        // this demo had picks in the reel, they come back here
                        let key = d.key(&path);
                        d.remembered_choices.remove(&key);
                        let saved: Vec<&reel::Entry> = d.reel.iter().filter(|e| d.key(&e.demo) == key).collect();
                        let back = saved.first().map(|e| e.clip.steamid.clone()).filter(|id| p.players.iter().any(|x| &x.id == id));
                        let changed_saved_source = saved.iter().any(|e| e.source_stamp.as_ref()
                            .is_some_and(|stamp| Some(stamp) != p.source_stamp.as_ref()));
                        let rounds: BTreeSet<u32> = saved.iter()
                            .filter(|e| back.as_ref() == Some(&e.clip.steamid) && saved_group_matches(&p, e))
                            .map(|e| e.clip.round).collect();
                        let saved_individual: BTreeSet<KillId> = saved.iter()
                            .filter(|e| back.as_ref() == Some(&e.clip.steamid))
                            .flat_map(|e| e.clip.single_ids()).collect();
                        d.individual.reset_picks();
                        let mut restored_choice = d.pending_restore.take();
                        if let Some((choice, changed)) = &mut restored_choice {
                            choice.revalidate(&p);
                            if choice.player.is_none() {
                                choice.player = d.player.clone();
                            }
                            choice.touched |= back.is_some() || *changed;
                            choice.group_picks_explicit |= *changed;
                        }
                        d.parsed = Some(p);
                        if let Some((choice, changed)) = restored_choice {
                            d.install_choice(choice);
                            if changed {
                                d.fix_note = Some(t!("Demo changed; retained only matching saved frags.").into());
                            }
                        } else if let Some(id) = back {
                            d.player = Some(id.clone());
                            d.picked = rounds;
                            d.group_picks_explicit = true;
                            if !saved_individual.is_empty() {
                                // Restore both sets exactly, even if a grouped clip covers a solo.
                                if let Some(p) = &d.parsed {
                                    d.individual.restore(p, &id, &saved_individual);
                                }
                            } else {
                                d.individual.active = false;
                            }
                            d.touched = true;
                        } else if let Some(id)=d.parsed.as_ref().and_then(|p|d.basket.empty_pov(p)) {
                            d.player=Some(id);
                            d.picked.clear();
                            d.individual.reset_picks();
                            d.group_picks_explicit=true;
                            d.touched=true;
                        } else {
                            // A saved source changed enough that its old POV no
                            // longer exists. Never auto-select a different match.
                            d.picked = if d.individual.active || changed_saved_source { BTreeSet::new() } else { d.best() };
                            d.group_picks_explicit = d.individual.active || changed_saved_source;
                            d.touched = changed_saved_source;
                        }
                        if changed_saved_source {
                            d.fix_note = Some(t!("Demo changed; retained only matching saved frags.").into());
                        }
                        if d.forget_reel_path(&path) {
                            d.persist_raw_basket();
                        }
                        let fresh = cached.as_ref().is_some_and(|v| v["v"].as_u64() == Some(INFO_V));
                        if let Some(i) = &cached {
                            archive::set_info(&mut self.arc.list, &path, demo::summary(i));
                        }
                        let _ = archive::save(&self.arc.list);
                        self.demo.info = cached;
                        self.refresh_active_best_summary();
                        if fresh {
                            return self.dz_levels();
                        } else {
                            self.demo.info_busy = true;
                            self.demo.info_req = Some(req);
                            let p2 = path.clone();
                            return Task::perform(blocking(move || demo::info(&p2).map(Box::new)), move |r| Msg::Demo(DMsg::Info(req, path.clone(), r)));
                        }
                    }
                }
            }
            DMsg::Info(req, path, r) => {
                let fresh = demo::source_stamp(&path);
                if self.demo.apply_info_result(req, &path, fresh, r.ok().map(|i| *i)) {
                    if let Some(info) = &self.demo.info {
                        archive::set_info(&mut self.arc.list, &path, demo::summary(info));
                        let _ = archive::save(&self.arc.list);
                    }
                    self.refresh_active_best_summary();
                    return self.dz_levels();
                }
            }
            DMsg::Player(id) => {
                let d = &mut self.demo;
                if d.player.as_ref() != Some(&id) {
                    d.player = Some(id);
                    d.picked = if d.individual.active { BTreeSet::new() } else { d.best() };
                    d.group_picks_explicit = d.individual.active;
                    d.individual.reset_picks();
                    d.touched = true;
                    // Best across every loaded demo follows its latest chosen POV.
                    self.refresh_active_best_summary();
                }
            }
            DMsg::Toggle(r) => {
                let d = &mut self.demo;
                if let (Some(p), Some(player)) = (&d.parsed, &d.player) {
                    toggle_group(p, player, r, &mut d.picked, &mut d.individual);
                    d.touched = true;
                    d.group_picks_explicit = true;
                }
            }
            DMsg::IndividualMode(active) => {
                let d = &mut self.demo;
                switch_individual_view(&mut d.individual, active);
            }
            DMsg::IndividualRound(round) => self.demo.individual.round = round,
            DMsg::SetIndividual(id, on) => {
                let d = &mut self.demo;
                if d.individual.active {
                    if let (Some(p), Some(player)) = (&d.parsed, &d.player) {
                        set_individual_synced(p, player, id, on, &mut d.picked, &mut d.individual, &self.clip);
                        d.group_picks_explicit = true;
                        d.touched = true;
                    }
                }
            }
            DMsg::AllIndividual => {
                let d = &mut self.demo;
                let visible: Vec<KillId> = d.individual_kills().iter()
                    .filter(|(_, k)| d.shown_individual(k))
                    .map(|(_, k)| k.id.clone()).collect();
                d.individual.picked.extend(visible);
                d.touched = true;
            }
            DMsg::ClearIndividual => {
                self.demo.individual.picked.clear();
                self.demo.touched = true;
            }
            DMsg::ClearAllPicks => {
                self.demo.picked.clear();
                self.demo.individual.picked.clear();
                self.demo.group_picks_explicit = true;
                self.demo.touched = true;
            }
            DMsg::CombineIndividual(on) => {
                self.clip.combine_individual_frags = on;
                self.save_clip(None);
            }
            DMsg::Kind(i) => self.demo.filter[i] = !self.demo.filter[i],
            DMsg::Category(i, on) => {
                if let Some(active) = self.demo.categories.get_mut(i) { *active = on; }
            }
            DMsg::ClearCategories => self.demo.categories = [false; 3],
            DMsg::Sort(s) => self.demo.by_score = s,
            DMsg::Best => {
                let best=self.demo.best();
                if self.demo.score_strict {self.demo.picked.extend(best)} else {self.demo.picked=best}
                self.demo.group_picks_explicit = true;
                self.demo.touched = true;
            }
            DMsg::All => {
                let all: BTreeSet<u32> = self.demo.rounds().iter().filter(|r| self.demo.shown(r)).map(|r| r.round).collect();
                self.demo.picked.extend(all);
                self.demo.group_picks_explicit = true;
                self.demo.touched = true;
            }
            DMsg::Clear => {
                self.demo.picked.clear();
                self.demo.group_picks_explicit = true;
                self.demo.touched = true;
            }
            DMsg::Chooser(on) => self.demo.chooser = on,
            DMsg::Close => {
                self.cancel_archive_bulk();
                // Close the editor, not its persistent basket picks.
                self.demo.touched=true;
                self.carry("");
                // a parse that's still running isn't needed anymore
                let d = &mut self.demo;
                d.req += 1;
                if let (Some(path), Some(stamp)) = (d.current_path(), d.stamp.as_ref()) {
                    let key = d.key(path);
                    let choice = d.snapshot();
                    // Existing basket picks and the user's POV remain recoverable.
                    d.remembered_choices.insert(key, (stamp.clone(), choice));
                }
                d.parsed = None;
                d.stamp = None;
                d.opening = None;
                d.open_return = None;
                d.pending_restore = None;
                d.info = None;
                d.info_req = None;
                d.info_busy = false;
                d.error = None;
                d.fix_note = None;
                d.player = None;
                d.picked.clear();
                d.group_picks_explicit = false;
                d.individual.reset_picks();
                d.chooser = false;
            }
            DMsg::Query(q) => self.demo.query = q,
            DMsg::More => self.demo.all_recent = !self.demo.all_recent,
            DMsg::Adding(on) => self.demo.adding = on,
            DMsg::ReelAdd(path) => {
                // an explicit "add from another demo": the open demo's picks go to the reel, even auto-picks
                self.demo.touched = true;
                self.demo.adding = false;
                return match path {
                    Some(p) => self.demo_open(p),
                    None => self.demo_update(DMsg::Pick),
                };
            }
            DMsg::ReelRemove(path) => {
                self.cancel_archive_bulk();
                let d = &mut self.demo;
                let key=d.key(&path);
                d.loaded_best.remove(&key);
                d.forget_reel_path(&path);
                d.clear_cached_picks(Some(&path));
                d.persist_raw_basket();
            }
            DMsg::ReelClear => {
                self.cancel_archive_bulk();
                let d = &mut self.demo;
                let cur = d.current_path().map(|p| d.key(p));
                d.loaded_best.retain(|key,_|Some(key)==cur.as_ref());
                let mut entries = std::mem::take(&mut d.reel);
                entries.retain(|e| Some(d.key(&e.demo)) == cur);
                d.reel = entries;
                d.clear_cached_picks(None);
                d.persist_raw_basket();
            }
            DMsg::BulkArchive => return self.start_archive_bulk(),
            DMsg::BulkPlanned(id,items) => {
                if !self.demo.bulk.accepts(id) { return Task::none(); }
                if let Some(run)=&mut self.demo.bulk.run {
                    run.planning=false;
                    run.report.duplicates=run.report.total.saturating_sub(items.len());
                    run.report.total=items.len();
                    run.queue=items.into();
                }
                return Task::done(Msg::Demo(DMsg::BulkNext(id)));
            }
            DMsg::BulkNext(id) => return self.archive_bulk_next(id),
            DMsg::BulkLoaded(id,item,result) => {
                if !self.demo.bulk.accepts(id) { return Task::none(); }
                let wanted=self.demo.bulk.run.as_ref().map(|r|r.wanted.clone()).unwrap_or_default();
                let result=result.and_then(|loaded|{
                    if demo::source_stamp(&loaded.parsed.path).as_ref()!=Some(&loaded.stamp) {
                        return Err(t!("The demo changed while it was being parsed; open it again").into());
                    }
                    self.demo.install_archive_loaded(&item,*loaded,&wanted)
                });
                let key=self.demo.remember_path(&item.path,demo::source_stamp(&item.path).as_ref());
                if let Err(error)=&result {
                    self.demo.loaded_best.remove(&key);
                    self.demo.load_errors.insert(key,error.clone());
                }
                if let Some(run)=&mut self.demo.bulk.run {
                    run.report.done+=1;
                    run.current=None;
                    match result {
                        Ok(true)=>run.report.reused+=1,
                        Ok(false)=>run.report.added+=1,
                        Err(error)=>run.report.errors.push((item.path,error)),
                    }
                }
                return Task::done(Msg::Demo(DMsg::BulkNext(id)));
            }
            DMsg::BulkCancel => self.cancel_archive_bulk(),
            DMsg::BestAllLoaded => return self.start_best_all_loaded(false),
            DMsg::AddRankedLoaded => return self.start_best_all_loaded(true),
            DMsg::ScoreMinimum(min) => { self.demo.score_min=min; self.demo.score_page=0; }
            DMsg::ScoreStrict(strict) => self.demo.score_strict=strict,
            DMsg::ScoreScope(scope) => { self.demo.score_scope=scope; self.demo.score_page=0; }
            DMsg::ScoreDetails(key) => {
                self.demo.score_expanded=if self.demo.score_expanded.as_ref()==Some(&key) {None}else{Some(key)};
            }
            DMsg::ScoreGlobal(open) => self.demo.score_global=open,
            DMsg::ScorePage(page) => self.demo.score_page=page,
            DMsg::BestAllChecked(id,checked) => {
                if self.demo.bulk.best_checking!=Some(id) { return Task::none(); }
                self.demo.bulk.best_checking=None;
                let ranked=self.demo.bulk.best_ranked;
                self.refresh_active_best_summary();
                let mut demos=0;
                let mut added=0;
                let mut kept=0;
                let mut no_best=0;
                let mut errors=Vec::new();
                for (key,stamp,valid) in checked {
                    // A removed source stays removed, even if its validation returned later.
                    if !self.demo.loaded_best.contains_key(&key) { continue; }
                    if !valid || self.demo.loaded_best.get(&key).is_some_and(|best|demo::source_stamp(&best.path).as_ref()!=Some(&stamp)) {
                        if let Some(best)=self.demo.loaded_best.remove(&key) {
                            let error=t!("Selected demo changed: {path}. Open it again before recording.", path=best.path);
                            self.demo.load_errors.insert(key,error.clone());
                            errors.push(error);
                        }
                        continue;
                    }
                    if !ranked && self.demo.loaded_best.get(&key).is_some_and(|best|best.entries.is_empty()) {
                        no_best+=1;
                    }
                    let result=if ranked {self.demo.apply_bulk_ranked(&key,&stamp)} else {self.demo.apply_bulk_best(&key,&stamp)};
                    if let Some((new,partial))=result {
                        demos+=1;
                        added+=new;
                        kept+=partial;
                    }
                }
                self.demo.bulk.best_errors=errors;
                self.demo.bulk.best_note=Some(if ranked {
                    t!("Ranked selection: {demos} demos, {added} new clip entries; existing picks kept.",demos,added)
                } else {t!("Best selection: {demos} demos, {added} new groups, {kept} individual selections preserved, {no_best} demos without renderable best moments.", demos,added,kept,no_best)});
                self.demo.persist_raw_basket();
            }
        }
        Task::none()
    }

    // ---------- view ----------

    pub(crate) fn demo_page(&self) -> Element<'_, Msg> {
        let d = &self.demo;
        let loaded = d.opening.is_none() && d.parsed.is_some();
        let step = self.wz_step();
        let mut page = column![self.rise(self.steps_bar(), self.enter(0.0))].spacing(18).max_width(1260);
        match step {
            0 => {
                page = page.push(self.rise(self.file_card(), self.enter(0.03)));
                page = page.push(self.basket_card());
                if d.ordered_paths().len() > 1 || !d.loaded_best.is_empty() || d.bulk.best_note.is_some() {
                    page = page.push(self.rise(self.loaded_demos_card(), self.enter(0.04)));
                    if !d.loaded_best.is_empty() {page=page.push(self.global_score_card());}
                }
                // no open demo (or picking another one): recent ones from the archive
                if (!loaded && d.opening.is_none()) || (loaded && d.chooser) {
                    page = page.push(self.rise(self.recent_card(), self.enter(0.05)));
                }
                if loaded && (d.info.is_some() || d.info_busy) {
                    page = page.push(self.rise(self.dossier_card(), self.enter(0.06)));
                }
                if loaded {
                    page = page.push(self.rise(self.analysis_card(), self.enter(0.07)));
                }
                if loaded || !d.other_reel_entries().is_empty() {
                    page = page.push(self.rise(self.reel_card(), self.enter(0.09)));
                }
            }
            1 => page = page.push(self.rise(self.video_step(), self.enter(0.04))),
            5 => page = page.push(self.rise(self.skins_step(), self.enter(0.04))),
            2 => page = page.push(self.rise(self.effects_step(), self.enter(0.04))),
            3 => page = page.push(self.rise(self.camera_step(), self.enter(0.04))),
            4 => page = page.push(self.rise(self.sound_step(), self.enter(0.04))),
            6 => page = page.push(self.rise(self.render_step(), self.enter(0.04))),
            i => page = page.push(self.rise(self.step_todo(i), self.enter(0.04))),
        }
        // room at the bottom for the Back / Next bar
        container(page).padding(Padding { top: 48.0, bottom: 110.0, left: 40.0, right: 40.0 }).center_x(Length::Fill).into()
    }

    /// Map of the open demo: from the match info, otherwise from the archive
    pub(crate) fn demo_map(&self) -> String {
        let d = &self.demo;
        let Some(p) = d.parsed.as_ref() else { return String::new() };
        d.info.as_ref().and_then(|i| i["map"].as_str()).map(str::to_string).unwrap_or_else(|| {
            self.arc.list.iter().find(|a| a.path.eq_ignore_ascii_case(&p.path)).map(|a| a.map().to_string()).unwrap_or_default()
        })
    }

    /// "3D" button of an open demo's moment (in both Demo and Bodycam)
    pub(crate) fn moment_3d<'a>(&self, c: &Clip, id: H) -> Element<'a, Msg> {
        match self.s3d_target(c) {
            Some(t) => self.s3d_btn(id, t),
            None => Space::new().into(),
        }
    }

    pub(crate) fn s3d_target(&self, c: &Clip) -> Option<crate::s3d::Target> {
        let p = self.demo.parsed.as_ref()?;
        Some(crate::s3d::Target {
            demo: p.path.clone(),
            steamid: c.steamid.clone(),
            map: self.demo_map(),
            cs2: self.cs2_path().unwrap_or_default(),
            round: c.round,
            name: c.name.clone(),
            start: c.start,
            end: c.end,
            kills: c.kill_ticks.clone(),
            hlae: self.settings.paths.hlae.clone(),
            ..Default::default()
        })
    }

    /// "Whole match in 3D" button in the dossier: follows your player (the clips' player) from round one
    pub(crate) fn match_3d_btn<'a>(&self) -> Element<'a, Msg> {
        let Some(p) = self.demo.parsed.as_ref() else { return Space::new().into() };
        let t = crate::s3d::Target {
            demo: p.path.clone(),
            steamid: p.clips.first().map(|c| c.steamid.clone()).unwrap_or_default(),
            map: self.demo_map(),
            cs2: self.cs2_path().unwrap_or_default(),
            round: 1,
            name: String::new(),
            hlae: self.settings.paths.hlae.clone(),
            full: true,
            ..Default::default()
        };
        let id = H::Dm(HV_3D + 999);
        let h = self.hv(id);
        let b = container(
            row![text("3D").font(MONO_B).size(11).color(mix(col(ACC), Color::WHITE, h)), text(t!("Whole match in 3D")).font(UI_M).size(12.5).color(mix(col(TEXT), Color::WHITE, h))]
                .spacing(8)
                .align_y(iced::Alignment::Center),
        )
        .padding([6, 12])
        .style(move |_| container::Style {
            background: Some(Background::Color(mix(white(0.03), ca(ACC, 0.14), h))),
            border: Border { color: mix(col(LINE_HI), ca(ACC, 0.7), h), width: 1.0, radius: 8.0.into() },
            ..Default::default()
        });
        mouse_area(b)
            .on_press(Msg::S3d(crate::s3d::S3Msg::Open(Box::new(t))))
            .on_enter(Msg::Hover(id, true))
            .on_exit(Msg::Hover(id, false))
            .interaction(mouse::Interaction::Pointer)
            .into()
    }

    fn demo_title(&self, path: &str) -> String {
        self.arc.list.iter().find(|a| a.path.eq_ignore_ascii_case(path)).map_or_else(|| file_name(path).to_string(), |a| a.name().to_string())
    }

    fn file_card(&self) -> Element<'_, Msg> {
        let d = &self.demo;
        let loaded = d.parsed.is_some() && d.opening.is_none();
        let mut body = column![].spacing(10);
        if let Some(path) = &d.opening {
            let map = self.arc.list.iter().find(|a| a.path.eq_ignore_ascii_case(path)).map(|a| a.map().to_string()).unwrap_or_default();
            let sub = if d.unpacking { t!("unpacking...").to_string() } else if map.is_empty() { t!("opening...").to_string() } else { format!("{} · {}", home::map_name(&map), t!("opening...")) };
            let info = column![text(self.demo_title(path)).font(MONO_B).size(16).color(Color::WHITE), text(sub).font(MONO).size(12).color(col(ACC))].spacing(6);
            body = body.push(self.loaded_box(info.into(), false, true));
        } else if let Some(p) = &d.parsed {
            let mut meta = String::new();
            // the map is a label next to the title, only the score and the source here
            if let Some(i) = &d.info {
                let s = demo::summary(i);
                for part in [s.score, s.source] {
                    if !part.is_empty() {
                        meta += &format!("{part} · ");
                    }
                }
            }
            meta += &format!("{} · {} · {}", fmt_size(p.size), clipforge_core::i18n::plural(p.players.len() as u64, "{n} player", "{n} players"), clipforge_core::i18n::plural(p.clips.len() as u64, "{n} moment", "{n} moments"));
            let mut title = row![].spacing(10).align_y(iced::Alignment::Center);
            if let Some(m) = d.info.as_ref().and_then(|i| i["map"].as_str()).filter(|m| !m.is_empty()) {
                title = title.push(map_tag(m));
            }
            title = title.push(text(self.demo_title(&p.path)).font(MONO_B).size(16).color(Color::WHITE));
            let info = column![title, text(meta).font(MONO).size(12).color(col(DIM))].spacing(6);
            body = body.push(self.loaded_box(info.into(), true, false));
        } else {
            body = body.push(self.drop_zone());
        }
        if let (Some(f), true) = (&d.fix_note, loaded) {
            body = body.push(text(f.clone()).size(13).color(col(TEAL)));
        }
        if let Some(e) = &d.error {
            body = body.push(text(e.clone()).font(MONO).size(12).color(col(RED)));
        }
        body = body.push(self.bulk_archive_controls());
        let meta = if loaded { t!("loaded") } else if d.opening.is_some() && d.unpacking { t!("unpacking...") } else if d.opening.is_some() { t!("reading...") } else { t!("waiting") };
        self.card(t!("Demo file"), meta.into(), body, Length::Fill)
    }

    fn bulk_archive_controls(&self) -> Element<'_, Msg> {
        let d=&self.demo;
        let mut body=column![].spacing(8);
        if let Some(run)=&d.bulk.run {
            let status=if run.planning { t!("Preparing archived demos...").to_string() } else {
                t!("Archive loaded: {done}/{total} (new: {added}, ready: {reused}, errors: {errors})",
                    done=run.report.done,total=run.report.total,added=run.report.added,reused=run.report.reused,errors=run.report.errors.len())
            };
            body=body.push(row![
                text(status).font(MONO_B).size(12).color(col(ACC)),
                space::horizontal(),
                self.chip_btn(H::Dm(HV_BULK_CANCEL),t!("Cancel archive loading"),Msg::Demo(DMsg::BulkCancel)),
            ].spacing(8).align_y(iced::Alignment::Center));
            if let Some(path)=&run.current {
                body=body.push(text(t!("Loading: {name}",name=path)).size(12).color(col(DIM)));
            }
            if !run.planning && run.report.total>0 {
                body=body.push(iced::widget::progress_bar(0.0..=run.report.total as f32,run.report.done as f32).girth(5));
            }
            body=body.push(text(t!("Cancel stops the remaining demos. Already loaded choices stay; switching to another editor also stops the batch.")).size(11.5).color(col(DIM)));
        } else {
            let can_load=!self.arc.list.is_empty() && !d.bulk.busy() && d.opening.is_none() && !self.rend.busy_for_selection();
            body=body.push(row![
                self.chip_btn(H::Dm(HV_BULK_ARCHIVE),t!("Add all demos from archive"),
                    if can_load {Msg::Demo(DMsg::BulkArchive)} else {Msg::Nop}),
                space::horizontal(),
                text(t!("{n} demos in archive",n=self.arc.list.len())).font(MONO).size(12).color(col(DIM)),
            ].spacing(8).align_y(iced::Alignment::Center));
            body=body.push(text(t!("Loads archive demos into Moments without choosing extra clips. Use the best-moments button after loading.")).size(11.5).color(col(DIM)));
        }
        if let Some(report)=&d.bulk.report {
            body=body.push(text(t!("Archive loaded: {done}/{total} (new: {added}, ready: {reused}, errors: {errors})",
                done=report.done,total=report.total,added=report.added,reused=report.reused,errors=report.errors.len())).font(MONO_B).size(12).color(col(ACC)));
            if report.cancelled {
                body=body.push(text(t!("Archive loading cancelled; completed demos kept.")).size(12).color(col(DIM)));
            }
            if report.duplicates>0 {
                body=body.push(text(t!("Skipped {n} duplicate archive paths",n=report.duplicates)).size(12).color(col(DIM)));
            }
            for (path,error) in &report.errors {
                body=body.push(text(format!("{}: {}",file_name(path),error)).font(MONO).size(11.5).color(col(RED)));
            }
        }
        body.into()
    }

    /// The already loaded editors and saved reel in stable addition order.
    /// No filesystem metadata checks occur during drawing; clicking validates it.
    fn loaded_demos_card(&self) -> Element<'_, Msg> {
        let d = &self.demo;
        let current = d.current_path().map(|p| d.key(p));
        let opening = d.opening.as_deref().map(|p| d.key(p));
        let mut cards = Vec::new();
        for (i, path) in d.ordered_paths().into_iter().enumerate() {
            let key = d.key(&path);
            let active = current.as_ref() == Some(&key) && opening.is_none();
            let loading = opening.as_ref() == Some(&key);
            let warm = d.cache.iter().any(|c| c.key == key);
            let ready=d.loaded_best.contains_key(&key);
            let status = if active { t!("Current editor") } else if loading { t!("opening...") }
                else if d.load_errors.contains_key(&key) { t!("Could not open") }
                else if warm { t!("Ready in memory") } else if ready { t!("Loaded; editor on demand") } else { t!("Load when editing") };
            let id = H::Dm(HV_REEL_NAV + i as u32);
            let h = self.hv(id);
            let color = if d.load_errors.contains_key(&key) { col(RED) }
                else if active || warm || ready { col(ACC) } else { col(DIM) };
            let content = column![
                text(format!("{}. {}", i + 1, self.demo_title(&path))).font(UI_M).size(13.5).color(col(TEXT)).wrapping(text::Wrapping::None),
                text(status).font(MONO).size(11).color(color),
            ].spacing(3);
            let b = container(content).width(Length::Fill).clip(true).padding([9, 12]).style(move |_| container::Style {
                background: Some(Background::Color(if active { ca(ACC, 0.1) } else { white(0.02 + 0.03*h) })),
                border: Border { color: if active { ca(ACC, 0.7) } else { mix(col(LINE), col(LINE_HI), h) }, width: 1.0, radius: 10.0.into() },
                ..Default::default()
            });
            cards.push(hoverable(b, id, Msg::Demo(DMsg::Open(path))));
        }
        let can_best=!d.loaded_best.is_empty() && !d.bulk.busy() && d.opening.is_none() && !self.rend.busy_for_selection();
        let mut body = column![
            row![
                self.chip_btn(H::Dm(HV_BULK_BEST),t!("Add best moments from all loaded demos"),
                    if can_best {Msg::Demo(DMsg::BestAllLoaded)} else {Msg::Nop}),
                space::horizontal(),
                text(t!("{n} demos ready",n=d.loaded_best.len())).font(MONO).size(12).color(col(DIM)),
            ].spacing(8).align_y(iced::Alignment::Center),
            text(t!("Adds the usual best moments of each demo's selected player. Individually selected partial groups stay unchanged.")).size(11.5).color(col(DIM)),
            text(t!("Switch editors without losing the reel order or your selections.")).size(12).color(col(DIM)),
            equal_rows(cards, 3),
        ].spacing(8);
        if d.bulk.best_checking.is_some() {
            body=body.push(text(t!("Checking loaded demos...")).font(MONO_B).size(12).color(col(ACC)));
        }
        if let Some(note)=&d.bulk.best_note {
            body=body.push(text(note.clone()).font(MONO_B).size(12).color(col(ACC)));
        }
        for error in &d.bulk.best_errors {
            body=body.push(text(error.clone()).font(MONO).size(11.5).color(col(RED)));
        }
        self.card(t!("Loaded demos"), t!("{n} selected", n = d.picked_len(&self.clip)), body, Length::Fill)
    }

    /// Empty Demo tab: drop a file or pick it in Explorer
    fn drop_zone(&self) -> Element<'_, Msg> {
        let h = self.hv(H::Dm(HV_FILE)).max(self.arc.drop_over as u8 as f32);
        let inner = column![
            text(t!("Drop a .dem file here")).font(UI_M).size(18).color(Color::WHITE),
            text(t!("or click to pick a file, a packed .dem.zst is fine too. Highlights are found automatically. Recent demos are below.")).size(13.5).color(col(DIM)),
        ]
        .spacing(6)
        .align_x(iced::Alignment::Center);
        let zone = container(inner).padding([24, 24]).width(Length::Fill).align_x(iced::Alignment::Center).style(move |_| container::Style {
            background: Some(Background::Color(mix(white(0.01), ca(ACC, 0.06), h))),
            border: Border { color: mix(col(LINE_HI), col(ACC), h), width: 1.0, radius: 12.0.into() },
            ..Default::default()
        });
        hoverable(zone, H::Dm(HV_FILE), Msg::Demo(DMsg::Pick))
    }

    /// Open (or opening) demo: info on the left, switch / pick a file / close on the right
    fn loaded_box<'a>(&'a self, info: Element<'a, Msg>, loaded: bool, busy: bool) -> Element<'a, Msg> {
        let chooser = self.demo.chooser;
        let mut acts = row![].spacing(8).align_y(iced::Alignment::Center);
        if !busy {
            acts = acts.push(self.chip_btn(H::Dm(HV_SWAP), if chooser { t!("Hide list") } else { t!("Another demo") }, Msg::Demo(DMsg::Chooser(!chooser))));
            acts = acts.push(self.chip_btn(H::Dm(HV_BROWSE), t!("File..."), Msg::Demo(DMsg::Pick)));
        }
        acts = acts.push(self.close_btn());
        let r = row![container(info).width(Length::Fill), acts].spacing(16).align_y(iced::Alignment::Center);
        container(r)
            .padding([18, 20])
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(if loaded { ca(TEAL, 0.04) } else { ca(ACC, 0.04) })),
                border: Border { color: if loaded { fade(col(TEAL), 0.5) } else { ca(ACC, 0.5) }, width: 1.0, radius: 12.0.into() },
                ..Default::default()
            })
            .into()
    }

    fn close_btn(&self) -> Element<'_, Msg> {
        let id = H::Dm(HV_CLOSE);
        let h = self.hv(id);
        let b = container(text("✕").size(14).color(mix(col(DIM), col(RED), h))).center_x(34).center_y(34).style(move |_| container::Style {
            background: Some(Background::Color(mix(white(0.03), ca(RED, 0.08), h))),
            border: Border { color: mix(col(LINE_HI), ca(RED, 0.5), h), width: 1.0, radius: 9.0.into() },
            ..Default::default()
        });
        hoverable(b, id, Msg::Demo(DMsg::Close))
    }

    /// Recent demos from the archive, click to open. Search by title, file and map.
    fn recent_card(&self) -> Element<'_, Msg> {
        let open = self.chip_btn(H::Dm(HV_ARCHIVE), t!("Open archive"), Msg::Tab(crate::tab::ARCHIVE));
        let (meta, body) = self.recent_list(self.arc.list.clone(), |_| true, open);
        self.card(t!("Recent demos"), meta, body, Length::Fill)
    }

    /// When the match of a demo was played, as the match history shows it, with its source, score and length. None: it isn't
    /// in the history
    fn played(&self, path: &str) -> Option<(u64, &'static str, String, u64)> {
        let name = file_name(path).to_lowercase();
        let row = self.hist.rows.iter().find(|x| x.demo.and_then(|i| self.hist.replays.get(i)).is_some_and(|r| same_file(&r.path, path)));
        // the file has the name of its match
        let valve = self.hist.vm().iter().find(|v| !v.name.is_empty() && name.contains(&v.name)).map(|v| (v.started, "Valve MM", v.score.clone(), v.duration));
        let known = valve.or_else(|| self.hist.fc.iter().find(|f| !f.id.is_empty() && name.contains(&f.id.to_lowercase())).map(|f| (f.started, "FACEIT", f.score.clone(), f.finished.saturating_sub(f.started) / 1000)));
        let (at, source, score, secs) = known.or(row.map(|x| (x.t, "", String::new(), 0)))?;
        Some((row.map_or(at, |x| x.t), source, score, secs))
    }

    /// The archive together with demos from the replays folder of CS2 that weren't opened here yet. Demos of the CS:GO clip
    /// come first, then the latest. A match has the time when it was played, also for a name
    pub(crate) fn all_demos(&self) -> Vec<archive::Demo> {
        let known = |r: &&clipforge_core::replays::Replay| !self.arc.list.iter().any(|d| same_file(&d.path, &r.path));
        let fresh = self.hist.replays.iter().filter(known).map(|r| {
            let info = archive::Info { map: r.map.clone(), ..Default::default() };
            archive::Demo { path: r.path.clone(), file: file_name(&r.path).to_string(), title: String::new(), size: r.size, clips: None, info: Some(info), added_at: r.modified, opened_at: r.modified }
        });
        let mut all: Vec<archive::Demo> = self.arc.list.iter().cloned().chain(fresh).collect();
        for d in &mut all {
            let Some((at, source, score, secs)) = self.played(&d.path) else { continue };
            d.opened_at = at;
            if d.title.is_empty() { d.title = home::when(at); }
            let i = d.info.get_or_insert_default();
            if i.source.is_empty() { i.source = source.into(); }
            if i.score.is_empty() { i.score = score; }
            i.match_sec = i.match_sec.or((secs > 0).then_some(secs));
        }
        all.sort_by_key(|d| (self.cg_rounds(&d.path).is_empty() && !self.is_open(&d.path), std::cmp::Reverse(d.opened_at)));
        all
    }

    fn is_open(&self, path: &str) -> bool {
        self.demo.current_path().is_some_and(|p| same_file(p, path))
    }

    /// Score and time of the match of a demo, or its name
    pub(crate) fn match_name(&self, path: &str) -> String {
        let archived = self.arc.list.iter().find(|d| same_file(&d.path, path));
        let played = self.played(path);
        let score = archived.and_then(|d| d.info.as_ref()).map(|i| i.score.clone()).filter(|s| !s.is_empty()).or(played.as_ref().map(|p| p.2.clone())).unwrap_or_default();
        let name = archived.map(|d| d.title.clone()).filter(|t| !t.is_empty()).or(played.map(|p| home::when(p.0))).unwrap_or_else(|| file_name(path).to_string());
        if score.is_empty() { name } else { format!("{score} · {name}") }
    }

    /// Search and cards of the demos in `all` whose map passes `fits`, with a button beside the search.
    /// Demos that weren't parsed yet have no map and always pass
    pub(crate) fn recent_list<'a>(&'a self, all: Vec<archive::Demo>, fits: impl Fn(&str) -> bool, btn: Element<'a, Msg>) -> (String, Element<'a, Msg>) {
        let d = &self.demo;
        let current = d.parsed.as_ref().map(|p| p.path.to_lowercase());
        let q = d.query.trim().to_lowercase();
        let empty = all.is_empty();
        // there the open demo is marked and not left out
        let csgo = self.tab == crate::tab::CSGO;
        let list: Vec<archive::Demo> = all
            .into_iter()
            .filter(|a| (csgo || current.as_deref() != Some(a.path.to_lowercase().as_str())) && (a.map().is_empty() || fits(a.map())))
            .filter(|a| q.is_empty() || a.name().to_lowercase().contains(&q) || a.file.to_lowercase().contains(&q) || home::map_name(a.map()).to_lowercase().contains(&q))
            .collect();
        let total = list.len();
        let shown = if d.all_recent || !q.is_empty() { total } else { total.min(RECENT) };

        let mut body = column![].spacing(12);
        // the Demo tab has it in the file card
        if let Some(e) = d.error.as_ref().filter(|_| self.tab != crate::tab::DEMO) {
            body = body.push(text(e.clone()).font(MONO).size(12).color(col(RED)));
        }
        if empty {
            body = body.push(text(t!("The archive is empty for now: demos you open show up here so you can reopen them in one click.")).size(13.5).color(col(DIM))).push(btn);
            return (t!("archive is empty").into(), body.into());
        }
        body = body.push(
            row![
                container(crate::settings_view::input(t!("search: title, file or map"), &d.query, |v| Msg::Demo(DMsg::Query(v)))).width(Length::Fixed(360.0)),
                space::horizontal(),
                btn,
            ]
            .spacing(10)
            .align_y(iced::Alignment::Center),
        );
        let cards: Vec<Element<Msg>> = list.iter().take(shown).enumerate().map(|(i, a)| self.rise_nth(self.recent_item(i, a), i)).collect();
        if cards.is_empty() {
            body = body.push(text(t!("Nothing found.")).size(13.5).color(col(DIM)));
        } else {
            body = body.push(equal_rows(cards, 4));
        }
        if q.is_empty() && total > RECENT {
            let label = if d.all_recent { t!("Collapse").to_string() } else { t!("Show all ({total})", total) };
            let id = H::Dm(HV_MORE);
            let h = self.hv(id);
            let more = container(text(label).font(MONO).size(12).color(mix(col(DIM), col(ACC), h))).center_x(Length::Fill).padding([6, 0]);
            body = body.push(hoverable(more, id, Msg::Demo(DMsg::More)));
        }
        (t!("{total} in the archive", total), body.into())
    }

    fn recent_item<'a>(&self, i: usize, a: &archive::Demo) -> Element<'a, Msg> {
        let id = H::Dm(HV_RECENT + i as u32);
        let h = self.hv(id);
        let mut top = row![].spacing(8).align_y(iced::Alignment::Center);
        if !a.map().is_empty() {
            top = top.push(map_tag(a.map()));
        }
        top = top.push(space::horizontal());
        if let Some(sc) = a.info.as_ref().map(|i| i.score.clone()).filter(|s| !s.is_empty()) {
            top = top.push(text(sc).font(MONO_B).size(12.5).color(col(ACC)));
        }
        let mut meta = Vec::new();
        if let Some(info) = &a.info {
            if !info.source.is_empty() {
                meta.push(info.source.clone());
            }
            if let Some(m) = info.match_sec.filter(|m| *m > 0) {
                meta.push(t!("{m} min", m = (m + 30) / 60));
            }
        }
        if let Some(c) = a.clips {
            meta.push(t!("{c} mom.", c));
        }
        // on the CS:GO tab: whether the demo is open and what is taken from it
        let csgo = self.tab == crate::tab::CSGO;
        let taken = if csgo { self.cg_rounds(&a.path) } else { Vec::new() };
        let open = csgo && self.demo.opening.is_none() && self.is_open(&a.path);
        let when = home::when(a.opened_at);
        let note = if !taken.is_empty() {
            text(t!("in the clip: {rounds}", rounds = taken.join(", "))).font(MONO_B).color(col(TEAL))
        } else if open {
            text(t!("open now")).font(MONO_B).color(col(ACC))
        } else {
            text(if a.title == when { String::new() } else { when }).font(MONO).color(fade(col(DIM), 0.7))
        };
        let body = column![
            top,
            text(a.name().to_string()).font(UI_M).size(14).color(mix(col(TEXT), Color::WHITE, h)).wrapping(text::Wrapping::None),
            text(meta.join(" · ")).font(MONO).size(11).color(col(DIM)).wrapping(text::Wrapping::None),
            note.size(10.5).wrapping(text::Wrapping::None),
        ]
        .spacing(6);
        let (line, back) = if !taken.is_empty() { (ca(TEAL, 0.6), ca(TEAL, 0.06)) } else if open { (ca(ACC, 0.6), ca(ACC, 0.05)) } else { (col(LINE), white(0.02)) };
        let b = container(body).padding([12, 14]).width(Length::Fill).clip(true).style(move |_| container::Style {
            background: Some(Background::Color(mix(back, ca(ACC, 0.07), h))),
            border: Border { color: mix(line, ca(ACC, 0.6), h), width: 1.0, radius: 12.0.into() },
            ..Default::default()
        });
        hoverable(b, id, if open { Msg::Cg(crate::csgo_view::CgMsg::Demos(false)) } else { Msg::Demo(DMsg::Open(a.path.clone())) })
    }

    fn analysis_card(&self) -> Element<'_, Msg> {
        let d = &self.demo;
        let Some(p) = &d.parsed else { return Space::new().into() };
        let rounds = d.rounds();
        let mut events: Vec<&RoundView> = rounds.iter().filter(|r| d.shown(r)).collect();
        if d.by_score {
            events.sort_by(|a,b| score_ui::rank_cmp(a.clip.expect("shown"),b.clip.expect("shown")));
        }
        let top = rounds.iter().map(|r| r.score()).max().unwrap_or(0).max(60) as f32;
        let mut stats = [0u32; 4];
        for r in &rounds {
            if let Some(k) = r.kind() {
                stats[kind_idx(k)] += 1;
            }
        }

        let mut body = column![].spacing(14);
        // the player is picked by clicking a name in the dossier; if the dossier failed, the pick is here
        let counts = demo::clip_count(&p.clips);
        let mut player_btns: Vec<Element<Msg>> = Vec::new();
        for (i, pl) in p.players.iter().enumerate() {
            let on = d.player.as_ref() == Some(&pl.id);
            let id = H::Dm(HV_PLAYER + i as u32);
            let h = if on { 0.0 } else { self.hv(id) };
            let sl = self.sel(id, on);
            let n = counts.get(&pl.id).copied().unwrap_or(0);
            let b = container(
                column![
                    text(pl.name.clone()).font(UI_M).size(13.5).color(mix(mix(col(TEXT), Color::WHITE, h), Color::WHITE, sl)).wrapping(text::Wrapping::None),
                    text(format!("{} K · {}", pl.kills, clipforge_core::i18n::plural(n as u64, "{n} clip", "{n} clips"))).font(MONO).size(10.5).color(col(DIM)),
                ]
                .spacing(3),
            )
            .padding([8, 12])
            .width(Length::Fill)
            .clip(true)
            .style(move |_| container::Style {
                background: Some(Background::Color(mix(white(0.02 + 0.04 * h), ca(ACC, 0.1), sl))),
                border: Border { color: mix(mix(col(LINE_HI), col(0x44444f), h), ca(ACC, 0.7), sl), width: 1.0, radius: 12.0.into() },
                ..Default::default()
            });
            player_btns.push(hoverable(b, id, Msg::Demo(DMsg::Player(pl.id.clone()))));
        }
        // 5 per row: whole names, not cut off
        if d.info.is_none() && !d.info_busy {
            body = body.push(equal_rows(player_btns, 5));
        } else if let Some(pl) = p.players.iter().find(|x| d.player.as_ref() == Some(&x.id)) {
            body = body.push(text(t!("Moments of {name} · for someone else, click a name in the dossier", name = pl.name)).font(MONO).size(12).color(col(DIM)));
        }

        // Two views over one combined selection.
        body = body.push(row![
            self.seg(H::Dm(HV_MODE_BEST), t!("Best moments"), !d.individual.active, Msg::Demo(DMsg::IndividualMode(false))),
            self.seg(H::Dm(HV_MODE_FRAGS), t!("Individual frags"), d.individual.active, Msg::Demo(DMsg::IndividualMode(true))),
            space::horizontal(),
            self.chip_btn(H::Dm(HV_CLEAR_ALL_PICKS), t!("Clear both selections"), Msg::Demo(DMsg::ClearAllPicks)),
        ].spacing(6).align_y(iced::Alignment::Center));
        if let Some(banner)=self.basket_focus_banner(){body=body.push(banner);}
        let selected_ids = d.selected_ids();
        body = body.push(text(t!("{groups} groups, {frags} selected frags, {clips} clips in render",
            groups = d.picked.len(), frags = selected_ids.len(), clips = d.mine(&self.clip).len())).font(MONO_B).size(12).color(col(ACC)));
        body = body.push(text(t!("Both views share the selection. Frags in selected groups are checked; a partially selected group is marked with a dash.")).size(12).color(col(DIM)));
        body = body.push(text(t!("Unchecking one frag in a grouped moment keeps the other frags as individual clips. Frags at the same tick are inseparable and selected together.")).size(12).color(col(DIM)));
        body = body.push(checkbox(self.clip.combine_individual_frags)
            .label(t!("Combine frags into a clip")).size(18)
            .on_toggle(|on| Msg::Demo(DMsg::CombineIndividual(on))));
        body = body.push(text(t!("Only consecutive selected individual frags of the same demo, player and round are combined; skipping an intervening frag keeps them separate.")).size(12).color(col(DIM)));
        body = body.push(self.moment_category_filters());
        body = body.push(self.score_controls());
        body = body.push(text(t!("Frag Score estimates visual highlight quality; unknown evidence is not rated.")).size(11.5).color(col(DIM)));
        if d.individual.active {
            return self.individual_analysis(body);
        }

        // kind filters and how many are picked
        let mut chips = row![].spacing(8).align_y(iced::Alignment::Center);
        for (i, (k, label)) in KINDS.iter().enumerate() {
            let on = d.filter[i];
            let id = H::Dm(HV_KIND + i as u32);
            let h = self.hv(id);
            let sl = self.sel(id, on);
            let c = kind_color(k);
            let fg = if on { c } else { mix(col(DIM), col(TEXT), h) };
            let b = container(row![text(clipforge_core::i18n::tr(label)).font(UI_M).size(12.5).color(fg), text(stats[i].to_string()).font(MONO_B).size(12.5).color(fg)].spacing(8))
                .padding([7, 14])
                .style(move |_| container::Style {
                    background: Some(Background::Color(mix(white(0.02 + 0.04 * h), fade(c, 0.07), sl))),
                    border: Border { color: mix(mix(col(LINE_HI), col(0x44444f), h), fade(c, 0.8), sl), width: 1.0, radius: 9.0.into() },
                    ..Default::default()
                });
            chips = chips.push(hoverable(b, id, Msg::Demo(DMsg::Kind(i))));
        }
        chips = chips.push(space::horizontal());
        chips = chips.push(text(t!("{n} selected", n = d.picked.len())).font(MONO).size(12).color(col(DIM)));
        body = body.push(chips);

        if rounds.iter().any(|r| r.clip.is_some()) {
            let sort = row![
                self.seg(H::Dm(HV_SORT), t!("Best first"), d.by_score, Msg::Demo(DMsg::Sort(true))),
                self.seg(H::Dm(HV_SORT + 1), t!("By round"), !d.by_score, Msg::Demo(DMsg::Sort(false))),
            ]
            .spacing(6);
            body = body.push(
                row![
                    sort,
                    space::horizontal(),
                    self.chip_btn(H::Dm(HV_BEST), t!("✦ Best"), Msg::Demo(DMsg::Best)),
                    self.chip_btn(H::Dm(HV_ALL), t!("Select shown groups"), Msg::Demo(DMsg::All)),
                    self.chip_btn(H::Dm(HV_NONE), t!("Remove grouped clips"), Msg::Demo(DMsg::Clear)),
                ]
                .spacing(8)
                .align_y(iced::Alignment::Center),
            );
        }

        // round scale: bar height is the moment's score
        let mut bars = row![].spacing(3).height(SCALE_H);
        for r in &rounds {
            let hit = d.shown(r);
            let state = r.clip.map_or(GroupPick::None, |group| d.group_pick(group, &selected_ids));
            let picked = hit && state == GroupPick::Full;
            let partial = hit && state == GroupPick::Partial;
            let id = H::Dm(HV_BAR + r.round);
            let h = if hit { self.hv(id) } else { 0.0 };
            let frac = r.clip.map_or(0.08, |c| 0.14 + score_ui::score_fraction(c) * 0.86);
            let kind = if hit { r.kind() } else { None };
            let base = match kind {
                None => col(0x22222c),
                Some("multi") => col(0x3d3d4d),
                Some(k) => fade(kind_color(k), 0.35),
            };
            let fill_c = if picked { kind.map_or(base, kind_color) }
                else if partial { mix(base, col(ACC), 0.55) }
                else { mix(base, Color::WHITE, 0.18 * h) };
            let glow = if picked { fade(kind.map_or(base, kind_color), 0.5) } else { Color::TRANSPARENT };
            let fill = container(Space::new()).width(Length::Fill).height((SCALE_H - 12.0) * frac.min(1.0)).style(move |_| container::Style {
                background: Some(Background::Color(fill_c)),
                border: Border { radius: iced::border::Radius::new(2.0).top(4.0), ..Default::default() },
                shadow: crate::sh(Shadow { color: glow, offset: Vector::ZERO, blur_radius: 10.0 }),
                ..Default::default()
            });
            let bar = container(fill).width(Length::Fill).height(Length::Fill).align_y(iced::Alignment::End);
            let el: Element<Msg> = if hit { hoverable(bar, id, Msg::Demo(DMsg::Toggle(r.round))) } else { bar.into() };
            bars = bars.push(el);
        }
        let scale = container(bars).padding([6, 8]).width(Length::Fill).style(|_| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.2))),
            border: Border { radius: 12.0.into(), ..Default::default() },
            ..Default::default()
        });
        let n = rounds.len();
        let axis = row![
            text("R1").font(MONO).size(10.5).color(col(DIM)),
            space::horizontal(),
            text(format!("R{}", n / 2)).font(MONO).size(10.5).color(col(DIM)),
            space::horizontal(),
            text(format!("R{n}")).font(MONO).size(10.5).color(col(DIM)),
        ]
        .padding([0, 8]);
        body = body.push(column![scale, axis].spacing(6));

        // moment cards, 4 per row, equal height within a row
        let mut grid = column![equal_rows(events.iter().enumerate().map(|(i, ev)| self.rise_nth(self.moment(ev, top, &selected_ids), i)).collect(), 4)];
        if events.is_empty() {
            grid = grid.push(text(t!("This player has no moments that match the filters.")).size(13.5).color(col(DIM)));
        }
        body = body.push(grid);

        self.card(t!("Match analysis"), t!("{n} events", n = events.len()), body, Length::Fill)
    }

    /// A shared view-only filter; switching modes or categories never mutates the selected
    /// clips. Select shown uses the same predicate as the rows and group cards.
    fn moment_category_filters(&self) -> Element<'_, Msg> {
        let d = &self.demo;
        let counts = d.category_counts();
        let mut chips = row![].spacing(14).align_y(iced::Alignment::Center);
        for (i, (_, title)) in MOMENT_CATEGORIES.iter().enumerate() {
            let label = format!("{} ({})", clipforge_core::i18n::tr(title), counts[i]);
            chips = chips.push(checkbox(d.categories[i])
                .label(label).size(17)
                .on_toggle(move |on| Msg::Demo(DMsg::Category(i, on))));
        }
        let mut head = row![
            text(t!("Highlight categories")).font(UI_M).size(13.5).color(col(TEXT)),
            space::horizontal(),
        ].align_y(iced::Alignment::Center);
        if d.categories.iter().any(|&on| on) {
            head = head.push(self.chip_btn(H::Dm(HV_CLEAR_CATEGORIES), t!("All categories"), Msg::Demo(DMsg::ClearCategories)));
        }
        container(column![
            head,
            chips.wrap(),
            text(t!("Choose any category to show matching clips. No categories selected shows all. Hidden selections are kept for rendering.")).size(12).color(col(DIM)),
            text(t!("Categories use available demo evidence; untagged frags are not confirmed.")).size(11.5).color(col(DIM)),
            text(t!("Flick: an evidence-based estimate (25° within 125 ms, peak 350°/s). One-shot: one confirmed lethal shot; no other shot in the preceding second or since the last confirmed frag, if later; no previous own damage to that victim in the round. Ambiguous collaterals and shotguns are excluded; not necessarily from full HP.")).size(11.5).color(col(DIM)),
        ].spacing(7)).padding([9, 10]).width(Length::Fill)
            .style(|_| container::Style {
                background: Some(Background::Color(white(0.025))),
                border: Border {color: col(LINE), width: 1.0, radius: 10.0.into()},
                ..Default::default()
            }).into()
    }

    fn individual_analysis<'a>(&'a self, mut body: iced::widget::Column<'a, Msg>) -> Element<'a, Msg> {
        let d = &self.demo;
        let kills = d.individual_kills();
        let rounds: BTreeSet<u32> = kills.iter().map(|(_, k)| k.id.round).collect();
        let filters: Vec<RoundFilter> = std::iter::once(RoundFilter(None))
            .chain(rounds.into_iter().map(|r| RoundFilter(Some(r)))).collect();
        let mut shown: Vec<_> = kills.iter().copied()
            .filter(|(_, k)| d.shown_individual(k)).collect();
        if d.by_score {shown.sort_by(|(_,a),(_,b)|score_ui::rank_cmp(&a.clip,&b.clip));}
        let selected_ids = d.selected_ids();
        let effective_single_ids: BTreeSet<KillId> = d.mine(&self.clip).iter()
            .flat_map(|c| c.single_ids()).collect();

        let filter = pick_list(
            filters,
            Some(RoundFilter(d.individual.round)),
            |round: RoundFilter| Msg::Demo(DMsg::IndividualRound(round.0)),
        ).width(Length::Fixed(160.0)).padding([7, 12]);

        body = body.push(row![
            self.seg(H::Dm(HV_SORT), t!("Best first"), d.by_score, Msg::Demo(DMsg::Sort(true))),
            self.seg(H::Dm(HV_SORT + 1), t!("By round"), !d.by_score, Msg::Demo(DMsg::Sort(false))),
        ].spacing(6)).push(row![
            filter,
            self.chip_btn(H::Dm(HV_FRAGS_ALL), t!("Select shown frags"), Msg::Demo(DMsg::AllIndividual)),
            self.chip_btn(H::Dm(HV_FRAGS_CLEAR), t!("Remove individual clips"), Msg::Demo(DMsg::ClearIndividual)),
            self.chip_btn(H::Dm(HV_NONE), t!("Remove grouped clips"), Msg::Demo(DMsg::Clear)),
            space::horizontal(),
            text(t!("{n} selected", n = selected_ids.len())).font(MONO).size(12).color(col(DIM)),
        ].spacing(8).align_y(iced::Alignment::Center));
        body = body.push(text(t!("Filtering by round or category does not clear other selected frags.")).size(12).color(col(DIM)));
        if shown.is_empty() {
            body = body.push(text(t!("No individual frags in this selection.")).size(13.5).color(col(DIM)));
        } else {
            body = body.push(row![
                Space::new().width(30),
                text(t!("Round")).font(MONO).size(11).color(col(DIM)).width(60),
                text(t!("Demo time")).font(MONO).size(11).color(col(DIM)).width(100),
                text(t!("Victim / weapon")).font(MONO).size(11).color(col(DIM)).width(Length::Fill),
            ].spacing(10).padding([0, 10]));
            let mut list = column![].spacing(6);
            for &(index, kill) in &shown {
                let picked = selected_ids.contains(&kill.id);
                let covered = picked && !effective_single_ids.contains(&kill.id);
                list = list.push(self.individual_row(index, kill, picked, covered));
            }
            body = body.push(list);
        }
        self.card(t!("Match analysis"), t!("{shown} of {total} frags", shown = shown.len(), total = kills.len()), body, Length::Fill)
    }

    fn individual_row<'a>(&'a self, index: usize, k: &'a KillMoment, picked: bool, covered: bool) -> Element<'a, Msg> {
        let id = k.id.clone();
        let check = checkbox(picked).size(18).on_toggle(move |on| Msg::Demo(DMsg::SetIndividual(id.clone(), on)));
        let victim = if k.victim_name.is_empty() { t!("Unknown victim") } else { k.victim_name.as_str() };
        let weapon = if k.weapon.is_empty() { t!("Unknown weapon") } else { k.weapon.trim_start_matches("weapon_") };
        let mut label = row![
            text(victim).font(UI_M).size(14).color(col(TEXT)),
            text(weapon).font(MONO).size(12).color(col(DIM)),
        ].spacing(8).align_y(iced::Alignment::Center);
        if k.clip.hs > 0 {
            label = label.push(text("HS").font(MONO_B).size(11).color(col(ACC)));
        }
        // Show each detected category once; an absent tag is unknown / unconfirmed.
        for (i, yes) in detected_categories(&k.clip).into_iter().enumerate() {
            if yes {
                label = label.push(text(demo::tag_label(MOMENT_CATEGORIES[i].0)).font(MONO).size(11).color(col(SKILL)));
            }
        }
        if covered {
            label = label.push(text(t!("In grouped clip")).font(MONO).size(11).color(col(DIM)));
        }

        let path=self.demo.current_path().unwrap_or_default();
        let mut item=column![row![
            container(check).width(30),
            text(format!("R{:02}", k.id.round)).font(MONO_B).size(12).color(col(DIM)).width(60),
            text(demo_tick_time(k.id.tick)).font(MONO).size(12).color(col(DIM)).width(100),
            container(label.wrap()).width(Length::Fill),
            score_ui::score_badge(&k.clip),
            self.score_details_btn(&k.clip,path,index as u32,true),
            self.moment_3d(&k.clip, H::Dm(HV_FRAG_3D + index as u32)),
        ].spacing(10).align_y(iced::Alignment::Center)].spacing(6);
        if self.demo.score_expanded.as_ref()==Some(&ScoreKey::new(path,&k.clip)) {
            item=item.push(score_ui::score_breakdown(&k.clip));
        }
        container(item).padding([9, 10]).width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(if picked { ca(ACC, 0.08) } else { white(0.02) })),
                border: Border { color: if picked { ca(ACC, 0.55) } else { col(LINE) }, width: 1.0, radius: 10.0.into() },
                ..Default::default()
            }).into()
    }

    fn moment<'a>(&self, r: &RoundView<'a>, _top: f32, ids: &BTreeSet<KillId>) -> Element<'a, Msg> {
        let c = r.clip.expect("only rounds with a moment are listed");
        let state = self.demo.group_pick(c, ids);
        let picked = state == GroupPick::Full;
        let partial = state == GroupPick::Partial;
        let grouped = self.demo.picked.contains(&r.round);
        let id = H::Dm(HV_MO + r.round);
        let h = self.hv(id);
        let (_, tier, tier_name) = demo::tier_of(c.score);
        let kc = kind_color(&c.kind);
        let lead = if c.clutch > 0 { format!("1v{}", c.clutch) } else { c.tags.first().map(|t| demo::tag_label(t)).unwrap_or_default() };
        let rest = grouped_tag_labels(c, &lead);

        let tag = container(text(lead).font(MONO_B).size(11).color(kc)).padding([1, 6]).style(move |_| container::Style {
            border: Border { color: fade(kc, 0.8), width: 1.0, radius: 6.0.into() },
            ..Default::default()
        });
        let (tf, tb, tbg) = match tier {
            "legend" => (col(0x07090d), col(ACC), Some(col(ACC))),
            "epic" => (col(EPIC), col(EPIC), None),
            "top" => (col(TEAL), fade(col(TEAL), 0.6), None),
            "good" => (col(TEXT), col(LINE_HI), None),
            _ => (col(DIM), col(LINE_HI), None),
        };
        let tier_el = container(text(tier_name.to_uppercase()).font(MONO_B).size(9.5).color(tf)).padding([2, 6]).style(move |_| container::Style {
            background: tbg.map(Background::Color),
            border: Border { color: tb, width: 1.0, radius: 4.0.into() },
            ..Default::default()
        });
        let check = container(Space::new()).width(18).height(18).style(move |_| container::Style {
            background: picked.then(|| Background::Color(col(ACC))),
            border: Border { color: if picked { col(ACC) } else { col(LINE_HI) }, width: if picked { 4.0 } else { 1.0 }, radius: 9.0.into() },
            ..Default::default()
        });
        // the picked one gets a dark inner ring, like the inset shadow in Lumen
        let check: Element<Msg> = if picked {
            container(container(Space::new()).width(10).height(10).style(|_| container::Style {
                background: Some(Background::Color(col(ACC))),
                border: Border { radius: 5.0.into(), ..Default::default() },
                ..Default::default()
            }))
            .width(18)
            .height(18)
            .center(18)
            .style(|_| container::Style { background: Some(Background::Color(col(0x131318))), border: Border { color: col(ACC), width: 1.5, radius: 9.0.into() }, ..Default::default() })
            .into()
        } else if partial {
            container(text("-").font(MONO_B).size(16).color(col(ACC)))
                .width(18).height(18).center(18)
                .style(|_| container::Style {
                    background: Some(Background::Color(ca(ACC, 0.10))),
                    border: Border { color: col(ACC), width: 1.0, radius: 9.0.into() },
                    ..Default::default()
                }).into()
        } else {
            check.into()
        };
        let head = row![
            text(format!("R{:02}", r.round)).font(MONO).size(11.5).color(col(DIM)),
            tag,
            tier_el,
            space::horizontal(),
            self.moment_3d(c, H::Dm(HV_3D + r.round)),
            check,
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center);
        let meter_c = match tier {
            "legend" => col(ACC),
            "epic" => col(EPIC),
            "top" => col(TEAL),
            _ => col(DIM),
        };
        let frac = score_ui::score_fraction(c);
        let meter = container(row![
            container(Space::new()).width(Length::FillPortion((frac * 1000.0) as u16 + 1)).height(3).style(move |_| crate::bg(meter_c)),
            Space::new().width(Length::FillPortion(((1.0 - frac) * 1000.0) as u16 + 1)),
        ])
        .height(3)
        .style(|_| crate::bg(col(LINE)));
        let path=self.demo.current_path().unwrap_or_default();
        let mut col_ = column![head, meter,row![score_ui::score_badge(c),self.score_details_btn(c,path,r.round,false)].spacing(5).align_y(iced::Alignment::Center)].spacing(7);
        if self.demo.score_expanded.as_ref()==Some(&ScoreKey::new(path,c)) {
            col_=col_.push(score_ui::score_breakdown(c));
        }
        if partial {
            col_ = col_.push(text(t!("Some frags selected")).size(11).color(col(ACC)));
        } else if picked && !grouped {
            col_ = col_.push(text(t!("All frags selected individually")).size(11).color(col(ACC)));
        }
        if !rest.is_empty() {
            let mut tags = row![].spacing(4);
            for t in rest {
                tags = tags.push(container(text(t).font(MONO_B).size(10.5).color(col(DIM))).padding([1, 6]).style(|_| container::Style {
                    background: Some(Background::Color(white(0.04))),
                    border: Border { color: col(LINE), width: 1.0, radius: 4.0.into() },
                    ..Default::default()
                }));
            }
            col_ = col_.push(tags.wrap());
        }
        let legend = tier == "legend";
        let b = container(col_).padding([10, 12]).width(Length::Fill).style(move |_| container::Style {
            background: Some(Background::Color(if picked { ca(ACC, 0.08) } else if partial { ca(ACC, 0.04) } else { white(0.02 + 0.02 * h) })),
            border: Border {
                color: if picked { ca(ACC, 0.55) } else if partial { ca(ACC, 0.35) } else if legend { ca(ACC, 0.35) } else { mix(col(LINE), col(LINE_HI), h) },
                width: 1.0,
                radius: 12.0.into(),
            },
            ..Default::default()
        });
        hoverable(b, id, Msg::Demo(DMsg::Toggle(r.round)))
    }

    /// Reel: everything that goes to the render, by demo. The open demo is the first row, then moments
    /// picked in other demos. "+ moments from another demo" keeps the open demo's picks in the reel.
    fn reel_card(&self) -> Element<'_, Msg> {
        let d = &self.demo;
        let others = d.others(&self.clip);
        // by demo, in the order they were added
        let mut demos: Vec<(String, String, String, Vec<Clip>)> = Vec::new();
        for e in &others {
            match demos.iter_mut().find(|x| x.0 == e.demo) {
                Some(x) => x.3.push(e.clip.clone()),
                None => demos.push((e.demo.clone(), e.title.clone(), e.map.clone(), vec![e.clip.clone()])),
            }
        }
        let mine = d.mine(&self.clip);
        let total = mine.len() + others.len();
        let n_demos = demos.len() + usize::from(!mine.is_empty());
        let mut body = column![].spacing(8);

        let line = |map: &str, title: String, clips: Vec<Clip>, tail: Element<'static, Msg>, current: bool| -> Element<'static, Msg> {
            let tint = col(home::map_tint(map));
            let mut name = column![].spacing(3);
            if !map.is_empty() {
                name = name.push(text(home::map_name(map)).font(UI_M).size(13.5).color(Color::WHITE));
            }
            name = name.push(text(title).font(MONO).size(11).color(col(DIM)).wrapping(text::Wrapping::None));
            let mut tags = row![].spacing(5);
            if clips.is_empty() {
                tags = tags.push(text(t!("nothing picked")).font(MONO).size(11.5).color(col(DIM)));
            }
            for c in clips {
                let lead = if let Some(id) = c.single_id() {
                    format!("{}K {}", c.kills, demo_tick_time(id.tick))
                } else if c.clutch > 0 {
                    format!("1v{}", c.clutch)
                } else {
                    c.tags.first().map(|t| demo::tag_label(t)).unwrap_or_else(|| format!("{}K", c.kills))
                };
                let kc = kind_color(&c.kind);
                tags = tags.push(container(text(format!("R{:02} {lead}", c.round)).font(MONO_B).size(10.5).color(kc)).padding([2, 7]).style(move |_| container::Style {
                    background: Some(Background::Color(fade(kc, 0.08))),
                    border: Border { color: fade(kc, 0.55), width: 1.0, radius: 6.0.into() },
                    ..Default::default()
                }));
            }
            let stripe = container(Space::new()).width(3).height(Length::Fill).style(move |_| container::Style {
                background: Some(Background::Color(tint)),
                border: Border { radius: 2.0.into(), ..Default::default() },
                ..Default::default()
            });
            let r = row![
                stripe,
                container(name).width(Length::Fixed(230.0)).clip(true),
                container(tags.wrap()).width(Length::Fill),
                tail,
            ]
            .spacing(14)
            .height(Length::Shrink)
            .align_y(iced::Alignment::Center);
            container(r)
                .padding([10, 14])
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(if current { ca(ACC, 0.05) } else { white(0.02) })),
                    border: Border { color: if current { ca(ACC, 0.4) } else { col(LINE) }, width: 1.0, radius: 12.0.into() },
                    ..Default::default()
                })
                .into()
        };

        let current_key = d.current_path().map(|p| d.key(p));
        let mut rows: Vec<_> = demos.into_iter().map(|(p, t, m, c)| (p, t, m, c, false)).collect();
        if let Some(p) = d.parsed.as_ref().filter(|_| d.opening.is_none()) {
            let map = d.info.as_ref().and_then(|i| i["map"].as_str()).map(str::to_string).unwrap_or_else(|| {
                self.arc.list.iter().find(|a| a.path.eq_ignore_ascii_case(&p.path)).map(|a| a.map().to_string()).unwrap_or_default()
            });
            rows.push((p.path.clone(), self.demo_title(&p.path), map, mine, true));
        }
        rows.sort_by_key(|(path, _, _, _, _)| d.order_rank(path));
        for (i, (path, title, map, clips, current)) in rows.into_iter().enumerate() {
            let active = current && current_key.as_ref() == Some(&d.key(&path));
            if active {
                let badge: Element<Msg> = container(text(t!("OPEN")).font(MONO_B).size(10).color(col(ACC))).padding([3, 8]).style(|_| container::Style {
                    border: Border { color: ca(ACC, 0.5), width: 1.0, radius: 6.0.into() },
                    ..Default::default()
                }).into();
                body = body.push(line(&map, title, clips, badge, true));
            } else {
                let id = HV_REEL + 2 * i as u32;
                let x = H::Dm(id + 1);
                let h = self.hv(x);
                let del = container(text("x").size(12).color(mix(col(DIM), col(RED), h))).center_x(30).center_y(30).style(move |_| container::Style {
                    background: Some(Background::Color(mix(white(0.03), ca(RED, 0.08), h))),
                    border: Border { color: mix(col(LINE_HI), ca(RED, 0.5), h), width: 1.0, radius: 8.0.into() },
                    ..Default::default()
                });
                let acts: Element<Msg> = row![
                    self.chip_btn(H::Dm(id), t!("Change"), Msg::Demo(DMsg::Open(path.clone()))),
                    hoverable(del, x, Msg::Demo(DMsg::ReelRemove(path))),
                ].spacing(8).align_y(iced::Alignment::Center).into();
                body = body.push(line(&map, title, clips, acts, false));
            }
        }

        // add moments from another demo: recent ones from the archive, or a file
        let mut add = row![self.chip_btn(H::Dm(HV_REEL_ADD), if d.adding { t!("Hide") } else { t!("+ moments from another demo") }, Msg::Demo(DMsg::Adding(!d.adding)))]
            .spacing(12)
            .align_y(iced::Alignment::Center);
        add = add.push(text(t!("what you picked stays in the reel, pick more in the next demo")).font(MONO).size(11.5).color(col(DIM)));
        add = add.push(space::horizontal());
        if !others.is_empty() {
            add = add.push(self.chip_btn(H::Dm(HV_REEL_CLEAR), t!("Remove other demos"), Msg::Demo(DMsg::ReelClear)));
        }
        body = body.push(add);
        if d.adding {
            let cur = d.current_path().map(str::to_lowercase);
            let mut recent: Vec<&archive::Demo> = self.arc.list.iter().filter(|a| Some(a.path.to_lowercase()) != cur).collect();
            recent.sort_by_key(|a| std::cmp::Reverse(a.opened_at));
            let mut items: Vec<Element<Msg>> = recent
                .into_iter()
                .take(7)
                .enumerate()
                .map(|(i, a)| {
                    let id = H::Dm(HV_REEL_PICK + i as u32);
                    let h = self.hv(id);
                    let mut c = column![].spacing(3);
                    if !a.map().is_empty() {
                        c = c.push(text(home::map_name(a.map())).font(UI_M).size(13).color(col(home::map_tint(a.map()))));
                    }
                    c = c.push(text(a.name().to_string()).font(MONO).size(11).color(mix(col(DIM), col(TEXT), h)).wrapping(text::Wrapping::None));
                    let b = container(c).padding([9, 12]).width(Length::Fill).clip(true).style(move |_| container::Style {
                        background: Some(Background::Color(mix(white(0.02), ca(ACC, 0.07), h))),
                        border: Border { color: mix(col(LINE), ca(ACC, 0.6), h), width: 1.0, radius: 10.0.into() },
                        ..Default::default()
                    });
                    hoverable(b, id, Msg::Demo(DMsg::ReelAdd(Some(a.path.clone()))))
                })
                .collect();
            let id = H::Dm(HV_REEL_FILE);
            let h = self.hv(id);
            let file = container(text(t!("choose a .dem file...")).font(MONO).size(12).color(mix(col(DIM), col(ACC), h))).padding([9, 12]).width(Length::Fill).style(move |_| container::Style {
                background: Some(Background::Color(white(0.01))),
                border: Border { color: mix(col(LINE_HI), ca(ACC, 0.6), h), width: 1.0, radius: 10.0.into() },
                ..Default::default()
            });
            items.push(hoverable(file, id, Msg::Demo(DMsg::ReelAdd(None))));
            body = body.push(equal_rows(items, 4));
        }
        let meta = if total > 0 {
            t!("{clips} from {demos}, all in one render", clips = clipforge_core::i18n::plural(total as u64, "{n} clip", "{n} clips"), demos = clipforge_core::i18n::plural(n_demos as u64, "{n} demo", "{n} demos"))
        } else {
            t!("empty for now, click moments above").into()
        };
        self.card(t!("Reel"), meta, body, Length::Fill)
    }

    /// One of the "Best first / By round" pair
    fn seg<'a>(&self, id: H, label: &'a str, on: bool, msg: Msg) -> Element<'a, Msg> {
        let h = if on { 0.0 } else { self.hv(id) };
        let sl = self.sel(id, on);
        let b = container(text(label).font(MONO_B).size(12).color(mix(mix(col(DIM), col(TEXT), h), col(ACC), sl))).padding([6, 12]).style(move |_| container::Style {
            background: Some(Background::Color(mix(white(0.02 + 0.04 * h), ca(ACC, 0.1), sl))),
            border: Border { color: mix(mix(col(LINE_HI), col(0x44444f), h), ca(ACC, 0.7), sl), width: 1.0, radius: 9.0.into() },
            ..Default::default()
        });
        hoverable(b, id, msg)
    }
}

/// Map label in its color
pub(crate) fn map_tag<'a>(map: &str) -> Element<'a, Msg> {
    let tint = col(home::map_tint(map));
    container(text(home::map_name(map)).font(MONO_B).size(11).color(tint))
        .padding([2, 8])
        .style(move |_| container::Style {
            background: Some(Background::Color(fade(tint, 0.12))),
            border: Border { color: fade(tint, 0.4), width: 1.0, radius: 6.0.into() },
            ..Default::default()
        })
        .into()
}

pub(crate) fn grid(items: Vec<Element<'_, Msg>>, per: usize) -> Element<'_, Msg> {
    equal_rows(items, per)
}

/// Grid: `per` per row, equal height within a row, empty slots in an unfinished row
fn equal_rows(items: Vec<Element<'_, Msg>>, per: usize) -> Element<'_, Msg> {
    let mut rows = column![].spacing(8);
    let mut it = items.into_iter().peekable();
    while it.peek().is_some() {
        let mut chunk: Vec<Element<Msg>> = it.by_ref().take(per).collect();
        while chunk.len() < per {
            chunk.push(Space::new().into());
        }
        rows = rows.push(crate::equal::equal(chunk, 8.0));
    }
    rows.into()
}

fn hoverable<'a>(e: impl Into<Element<'a, Msg>>, id: H, msg: Msg) -> Element<'a, Msg> {
    mouse_area(e).on_press(msg).on_enter(Msg::Hover(id, true)).on_exit(Msg::Hover(id, false)).interaction(mouse::Interaction::Pointer).into()
}


/// Headless R8 verification uses the production ranking and selector, without
/// app settings, game startup, or reel persistence. Fingerprint excludes paths.
pub(crate) fn frag_score_check(p: &Parsed) -> Result<Value, String> {
    use clipforge_core::demo::StrictEligibility;
    let mut rows: Vec<_> = p.clips.iter().chain(p.single_kills.iter().map(|k| &k.clip)).collect();
    rows.sort_by(|a,b| (&a.steamid,a.round,&a.kind,&a.raw_ticks,&a.victims,a.start)
        .cmp(&(&b.steamid,b.round,&b.kind,&b.raw_ticks,&b.victims,b.start)));
    let mut n = 0usize;
    let mut provisional = 0usize;
    let mut eligible = 0usize;
    let mut ineligible = 0usize;
    let mut unknown = 0usize;
    let mut coverage: u64 = 0;
    let mut min: f32 = 10.;
    let mut max: f32 = 1.;
    let mut fingerprint_rows = Vec::new();
    for c in rows {
        let s = &c.frag_score;
        fingerprint_rows.push((&c.steamid, c.round, &c.kind, &c.raw_ticks, &c.victims, s));
        let Some(s)=s else { continue; };
        let valid=|x: f32| x.is_finite() && (1.0..=10.0).contains(&x);
        if !valid(s.overall) || s.coverage>100
            || [s.cleanliness,s.mechanics,s.difficulty,s.spectacle,s.pace,s.context]
                .into_iter().flatten().any(|x| !valid(x)) {
            return Err("Invalid Frag Score scale or evidence coverage".into());
        }
        n+=1; coverage+=u64::from(s.coverage);
        min=min.min(s.overall); max=max.max(s.overall);
        if s.coverage<65 { provisional+=1; }
        match s.strict {
            StrictEligibility::Eligible if s.max_confirmed_misses.is_some_and(|m|m<=1) => eligible+=1,
            StrictEligibility::Ineligible if s.max_confirmed_misses.is_some_and(|m|m>1) => ineligible+=1,
            StrictEligibility::Unknown => unknown+=1,
            _ => return Err("Inconsistent strict miss evidence".into()),
        }
    }
    let bytes=serde_json::to_vec(&fingerprint_rows).map_err(|e|e.to_string())?;
    // Non-cryptographic fingerprint, only for deterministic numerical comparison.
    let fp=bytes.into_iter().fold(0xcbf29ce484222325u64,|h,b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
    let mut plan=Vec::new();
    for pl in &p.players {
        if !pl.slot.is_some_and(|slot|(1..=10).contains(&slot)) {continue;}
        let Some(best)=LoadedBest::new(p,Some(pl.id.clone()),"Diagnostic","") else {
            return Err("Missing parsed demo provenance".into());
        };
        let mut choice=DemoUi::with_reel(vec![],true).snapshot();
        choice.player=Some(pl.id.clone());
        let manual=p.single_kills.iter().find(|k|k.clip.steamid==pl.id).map(|k| k.id.clone());
        if let Some(id)=&manual { choice.individual.picked.insert(id.clone()); }
        let (added,_)=score_ui::add_ranked(&mut choice,&best,ScoreMin(8),true,Scope::All);
        if added.iter().any(|e| e.clip.steamid!=pl.id || !score_ui::strict_ok(&e.clip,true)) {
            return Err("Ranked selection crossed POV or bypassed strict eligibility".into());
        }
        let mut ids=BTreeSet::new();
        if let Some(id)=&manual { ids.insert(id.clone()); }
        for e in &added {
            let c=&e.clip;
            let picked=if c.kind=="single" {c.single_ids()} else {demo::covered_single_ids(p,c)};
            if picked.iter().any(|id|!ids.insert(id.clone())) {
                return Err("Ranked selection duplicated an existing kill".into());
            }
        }
        let (again,_)=score_ui::add_ranked(&mut choice,&best,ScoreMin(8),true,Scope::All);
        if !again.is_empty() || manual.as_ref().is_some_and(|id|!choice.individual.picked.contains(id)) {
            return Err("Ranked selection is non-idempotent or dropped manual pick".into());
        }
        plan.push(serde_json::json!({"added":added.len(),"manualKept":true,"idempotent":true}));
    }
    Ok(serde_json::json!({
        "ok":true,"fingerprint":format!("{fp:016x}"),"candidates":fingerprint_rows.len(),
        "scored":n,"unscored":fingerprint_rows.len()-n,
        "provisional":provisional,"eligible":eligible,"ineligible":ineligible,"unknown":unknown,
        "min":(n>0).then_some(min),"max":(n>0).then_some(max),
        "meanCoverage":(n>0).then(|| coverage as f64/n as f64),
        "rankedSelectionChecks":plan,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn your_own_account_is_chosen_first() {
        let players: Vec<demo::Player> = ["best", "me", "friend"].iter().map(|id| demo::Player { id: id.to_string(), name: String::new(), kills: 1, slot: None }).collect();
        let first = |wanted: &[&str]| first_player(&players, &wanted.iter().map(|w| w.to_string()).collect::<Vec<_>>());
        assert_eq!(first(&["me", "friend"]).as_deref(), Some("me"));
        // not in this demo: the one chosen before stays
        assert_eq!(first(&["", "friend", "me"]).as_deref(), Some("friend"));
        assert_eq!(first(&["nobody"]).as_deref(), Some("best"));
        assert_eq!(first_player(&[], &["me".into()]), None);
    }

    #[test]
    fn packed_demo_is_unpacked_first() {
        let mut app = App::new().0;
        app.tab = crate::tab::DEMO;
        drop(app.demo_open("C:/dl/notes.zip".into()));
        assert!(app.demo.opening.is_none());
        drop(app.demo_open("C:/dl/a.dem.zst".into()));
        assert!(app.demo.unpacking && app.demo.opening.as_deref() == Some("C:/dl/a.dem.zst"));
        let req = app.demo.req;
        drop(app.demo_update(DMsg::Unpacked(req, Ok("C:/dl/a.dem".into()))));
        assert!(!app.demo.unpacking && app.demo.opening.as_deref() == Some("C:/dl/a.dem"));
        // another demo was opened meanwhile: the old answer doesn't count
        drop(app.demo_update(DMsg::Unpacked(req, Err("late".into()))));
        assert!(app.demo.error.is_none() && app.demo.opening.is_some());
        drop(app.demo_open("C:/dl/b.dem.bz2".into()));
        drop(app.demo_update(DMsg::Unpacked(app.demo.req, Err("damaged".into()))));
        assert!(app.demo.opening.is_none() && app.demo.error.as_deref() == Some("damaged"));
    }
}

#[cfg(test)]
mod individual_selection_tests {
    use super::*;

    fn frag(player: &str, round: u32, tick: i64, victim: &str) -> KillMoment {
        KillMoment {
            id: KillId { round, tick, victim: victim.into() },
            clip: Clip {
                steamid: player.into(),
                round,
                kills: 1,
                kind: "single".into(),
                start: tick - 64,
                end: tick + 64,
                kill_ticks: vec![tick],
                raw_ticks: vec![tick],
                victims: vec![victim.into()],
                ..Default::default()
            },
            victim_name: victim.into(),
            weapon: "ak47".into(),
        }
    }

    #[test]
    fn exact_frags_are_independent_and_filtering_never_drops_picks() {
        let a = frag("me", 2, 200, "a");
        let b = frag("me", 2, 200, "b");
        let c = frag("me", 3, 300, "c");
        let mut selection = IndividualSelection { active: true, ..Default::default() };
        selection.set(a.id.clone(), true);
        selection.set(b.id.clone(), true);
        selection.set(c.id.clone(), true);
        selection.round = Some(2);
        assert!(selection.shows(&a.id) && selection.shows(&b.id));
        assert!(!selection.shows(&c.id));
        assert_eq!(selection.picked.len(), 3);
        selection.set(a.id.clone(), false);
        assert!(selection.picked.contains(&b.id) && selection.picked.contains(&c.id));
    }

    #[test]
    fn both_views_share_selection_and_backend_deduplicates_group_coverage() {
        let a = frag("me", 2, 200, "a");
        let b = frag("me", 2, 245, "b");
        let c = frag("me", 3, 300, "c");
        let other = frag("other", 2, 245, "b");
        let p = Parsed {
            clips: vec![Clip {
                steamid: "me".into(), round: 2, kills: 2, kind: "multi".into(),
                start: 190, end: 260, kill_ticks: vec![200, 245], ..Default::default()
            }],
            single_kills: vec![b, other, a, c],
            ..Default::default()
        };
        let mut rounds = BTreeSet::from([2]);
        let mut selection = IndividualSelection::default();
        for k in &p.single_kills {
            selection.set(k.id.clone(), true);
        }
        assert_eq!(raw_selected_clips(&p, "me", &rounds, &selection).len(), 4);
        switch_individual_view(&mut selection, true);
        selection.round = Some(3); // view filters never remove picks
        let raw: Vec<Clip> = raw_selected_clips(&p, "me", &rounds, &selection).into_iter().cloned().collect();
        assert_eq!(raw.len(), 4);
        let clips = job::normalize_selected_clips("me", raw);
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[0].kind, "multi");
        assert_eq!(clips[1].kill_ticks, vec![300]);
        assert!(clips.iter().all(|c| c.steamid == "me"));
        switch_individual_view(&mut selection, false);
        assert_eq!(raw_selected_clips(&p, "me", &rounds, &selection).len(), 4);
        assert_eq!(selection.picked.len(), 3);
    }

    #[test]
    fn switching_views_keeps_the_same_groups_and_selected_frags() {
        let group = Clip {
            steamid: "me".into(), round: 2, kind: "multi".into(), kills: 2,
            kill_ticks: vec![200, 245], raw_ticks: vec![200, 245],
            victims: vec!["a".into(), "b".into()], ..Default::default()
        };
        let a = frag("me", 2, 200, "a");
        let b = frag("me", 2, 245, "b");
        let c = frag("me", 3, 300, "c");
        let p = Parsed { clips: vec![group], single_kills: vec![a, b, c], ..Default::default() };
        let groups = BTreeSet::from([2]);
        let mut individual = IndividualSelection::default();
        let initial = selected_ids(&p, "me", &groups, &individual);
        assert_eq!(initial.len(), 2);

        switch_individual_view(&mut individual, true);
        assert!(individual.active);
        assert_eq!(selected_ids(&p, "me", &groups, &individual), initial);
        switch_individual_view(&mut individual, false);
        assert_eq!(selected_ids(&p, "me", &groups, &individual), initial);
    }

    #[test]
    fn solo_partial_and_group_deselection_stay_synchronized() {
        let group = Clip {
            steamid: "me".into(), round: 2, kind: "multi".into(), kills: 2,
            kill_ticks: vec![200, 245], raw_ticks: vec![200, 245],
            victims: vec!["a".into(), "b".into()], ..Default::default()
        };
        let a = frag("me", 2, 200, "a");
        let b = frag("me", 2, 245, "b");
        let c = frag("me", 3, 300, "c");
        let a_id = a.id.clone();
        let b_id = b.id.clone();
        let c_id = c.id.clone();
        let p = Parsed { clips: vec![group], single_kills: vec![a, b, c], ..Default::default() };
        let mut groups = BTreeSet::new();
        let mut individual = IndividualSelection::default();
        set_individual_synced(&p, "me", a_id.clone(), true, &mut groups, &mut individual, &ClipSettings::default());
        let state = |groups: &BTreeSet<u32>, individual: &IndividualSelection| {
            group_pick(&p, &p.clips[0], groups, &selected_ids(&p, "me", groups, individual))
        };
        assert_eq!(state(&groups, &individual), GroupPick::Partial);
        assert!(groups.is_empty());
        // Selecting a partial group's card chooses the full group.
        toggle_group(&p, "me", 2, &mut groups, &mut individual);
        assert_eq!(state(&groups, &individual), GroupPick::Full);
        assert!(selected_ids(&p, "me", &groups, &individual).contains(&b_id));
        set_individual_synced(&p, "me", c_id.clone(), true, &mut groups, &mut individual, &ClipSettings::default());
        // Unchecking one frag must remove the group (otherwise it would still render).
        set_individual_synced(&p, "me", a_id.clone(), false, &mut groups, &mut individual, &ClipSettings::default());
        assert!(groups.is_empty());
        assert_eq!(selected_ids(&p, "me", &groups, &individual), BTreeSet::from([b_id.clone(), c_id.clone()]));
        assert_eq!(state(&groups, &individual), GroupPick::Partial);
        assert_eq!(raw_selected_clips(&p, "me", &groups, &individual).len(), 2);
        // Choosing, then clearing, the whole group clears its covered ids only.
        toggle_group(&p, "me", 2, &mut groups, &mut individual);
        toggle_group(&p, "me", 2, &mut groups, &mut individual);
        assert_eq!(state(&groups, &individual), GroupPick::None);
        assert_eq!(selected_ids(&p, "me", &groups, &individual), BTreeSet::from([c_id]));
    }

    #[test]
    fn other_demo_queue_normalizes_without_losing_saved_manual_entries() {
        let a = frag("me", 2, 200, "a");
        let b = frag("me", 2, 200, "b");
        let c = frag("me", 3, 300, "c");
        let group = Clip {
            steamid: "me".into(), round: 3, kind: "multi".into(), kills: 2,
            start: 270, end: 340, kill_ticks: vec![290, 300], ..Default::default()
        };
        let raw = vec![a.clip, b.clip, c.clip, group].into_iter().map(|clip| reel::Entry {
            demo: "demo.dem".into(), clip, ..Default::default()
        }).collect::<Vec<_>>();
        let effective = effective_reel_entries(raw.clone(), &ClipSettings::default());
        assert_eq!(raw.len(), 4);
        assert_eq!(effective.len(), 2);
        assert_eq!(effective[0].clip.single_ids().len(), 2);
        assert_eq!(effective[1].clip.kind, "multi");
    }

    #[test]
    fn effective_queue_uses_the_current_padding_but_raw_picks_survive() {
        let single = frag("me", 5, 1250, "solo");
        let group = Clip {
            steamid: "me".into(), round: 5, kind: "skill".into(), kills: 1,
            start: 904, end: 1128, kill_ticks: vec![1000], raw_ticks: vec![1000],
            victims: vec!["grouped".into()], ..Default::default()
        };
        let raw: Vec<_> = vec![group, single.clip].into_iter().map(|clip| reel::Entry {
            demo: "demo.dem".into(), clip, ..Default::default()
        }).collect();

        let mut settings = ClipSettings::default();
        settings.trim = true;
        settings.cut_gaps = false;
        settings.pad.before = 1.5;
        settings.pad.after = 2.0;
        assert_eq!(effective_reel_entries(raw.clone(), &settings).len(), 2);

        settings.pad.after = 5.0;
        assert_eq!(effective_reel_entries(raw.clone(), &settings).len(), 1);
        assert!(raw[1].clip.single_id().is_some()); // still restorable when padding changes
    }

    #[test]
    fn restores_exact_ids_not_whole_rounds() {
        let a = frag("me", 4, 400, "a");
        let b = frag("me", 4, 450, "b");
        let saved = BTreeSet::from([b.clip.single_id().expect("reel clip retains exact frag identity")]);
        let p = Parsed { single_kills: vec![a, b], ..Default::default() };
        let mut selection = IndividualSelection::default();
        selection.restore(&p, "me", &saved);
        assert!(selection.active);
        assert_eq!(selection.picked, saved);
        assert_eq!(raw_selected_clips(&p, "me", &BTreeSet::new(), &selection)[0].kill_ticks, vec![450]);
    }

    #[test]
    fn time_uses_demo_ticks() {
        assert_eq!(demo_tick_time(0), "00:00.0");
        assert_eq!(demo_tick_time(64 * 62 + 32), "01:02.5");
    }
}

#[cfg(test)]
mod demo_editor_cache_tests {
    use super::*;
    use std::{path::PathBuf, time::{Duration, UNIX_EPOCH}};

    fn stamp(path: &str, version: u64) -> DemoStamp {
        DemoStamp {
            canonical: PathBuf::from(path),
            size: 1000 + version,
            modified: UNIX_EPOCH + Duration::from_secs(version),
            created: Some(UNIX_EPOCH),
        }
    }

    fn parsed(path: &str, stamp: &DemoStamp, player: &str) -> Parsed {
        let solo = Clip {
            steamid: player.into(), round: 2, kind: "single".into(), kills: 1,
            start: 190, end: 220, kill_ticks: vec![200], raw_ticks: vec![200],
            victims: vec!["victim".into()], ..Default::default()
        };
        Parsed {
            path: path.into(), size: stamp.size, source_stamp: Some(stamp.clone()), max_round: 2,
            players: vec![demo::Player { id: player.into(), name: player.into(), slot: Some(1), kills: 1 }],
            clips: vec![Clip {
                steamid: player.into(), round: 1, kind: "multi".into(), kills: 2,
                start: 60, end: 150, kill_ticks: vec![80, 110], raw_ticks: vec![80, 110],
                victims: vec!["one".into(),"two".into()], ..Default::default()
            }],
            single_kills: vec![KillMoment {
                id: solo.single_id().unwrap(), clip: solo, victim_name: "Victim".into(), weapon: "ak47".into(),
            }],
            ..Default::default()
        }
    }

    fn open_fixture(d: &mut DemoUi, path: &str, stamp: &DemoStamp, player: &str) {
        let key = d.remember_path(path, Some(stamp));
        d.known_stamps.insert(key, stamp.clone());
        d.parsed = Some(parsed(path, stamp, player));
        d.stamp = Some(stamp.clone());
        d.player = Some(player.into());
        d.opening = None;
        d.info_req = None;
        d.info_busy = false;
        d.info = Some(serde_json::json!({"map":player, "v":INFO_V}));
        d.picked = BTreeSet::new();
        d.individual = IndividualSelection::default();
        d.group_picks_explicit = true;
        d.touched = true;
    }

    #[test]
    fn switch_a_b_a_restores_exact_editor_and_order_without_parser_call() {
        let mut d = DemoUi::with_reel(vec![], true);
        let a = stamp("C:/demos/A.dem", 1);
        let b = stamp("C:/demos/B.dem", 2);
        open_fixture(&mut d, "C:/demos/A.dem", &a, "alpha");
        d.picked.insert(1);
        let solo = d.parsed.as_ref().unwrap().single_kills[0].id.clone();
        d.individual.set(solo.clone(), true);
        d.individual.active = true;
        d.individual.round = Some(2);
        d.filter = [true, false, false, true];
        d.categories = [true, false, true];
        d.by_score = false;

        // The same cache-take/validate/install path that demo_open uses before
        // ever reaching the backend parser.
        let a_key = d.stash_active(true).unwrap();
        open_fixture(&mut d, "C:/demos/B.dem", &b, "beta");
        // Explicitly empty B must not repopulate automatic best picks.
        d.group_picks_explicit = true;
        let b_key = d.stash_active(true).unwrap();
        let cached = d.take_cached(&a_key).unwrap();
        assert!(cached.matches(Some(&a)));
        d.install_cached(cached);
        assert_eq!(d.player.as_deref(), Some("alpha"));
        assert_eq!(d.picked, BTreeSet::from([1]));
        assert_eq!(d.individual.picked, BTreeSet::from([solo]));
        assert!(d.individual.active && d.individual.round == Some(2));
        assert_eq!(d.filter, [true, false, false, true]);
        assert_eq!(d.categories, [true, false, true]);
        assert!(!d.by_score);
        assert_eq!(d.info.as_ref().unwrap()["map"], "alpha");

        let mut sources = vec![job::Source { demo:"C:/demos/B.dem".into(), ..Default::default() },
            job::Source { demo:"C:/demos/A.dem".into(), ..Default::default() }];
        d.sort_render_sources(&mut sources);
        assert_eq!(sources[0].demo, "C:/demos/A.dem");
        d.stash_active(true);
        let cached_b = d.take_cached(&b_key).unwrap();
        assert!(cached_b.matches(Some(&b)));
        d.install_cached(cached_b);
        assert!(d.raw_mine().is_empty() && d.group_picks_explicit);
        assert_eq!(d.player.as_deref(), Some("beta"));
    }

    #[test]
    fn canonical_aliases_have_one_editor_and_one_queue_entry() {
        let path = "C:/demos/A.dem";
        let a = stamp(path, 1);
        let mut d = DemoUi::with_reel(vec![], true);
        let key = d.remember_path(path, Some(&a));
        let alias = "c:/DEMOS/./A.dem";
        assert_eq!(d.remember_path(alias, Some(&a)), key);
        assert_eq!(d.ordered_paths().len(), 1);
        assert_eq!(normalized_demo_path(r"\\?\C:\DEMOS\A.dem"), normalized_demo_path(path));
        let group = parsed(path,&a,"alpha").clips.remove(0);
        d.reel = vec![
            reel::Entry { demo: path.into(), clip: group.clone(), ..Default::default() },
            reel::Entry { demo: alias.into(), clip: group, ..Default::default() },
        ];
        assert_eq!(d.other_reel_entries().len(),1);
    }

    #[test]
    fn changed_and_stale_results_never_replace_active_editor() {
        let mut d = DemoUi::with_reel(vec![], true);
        let a = stamp("C:/A.dem",1);
        let b = stamp("C:/B.dem",2);
        open_fixture(&mut d, "C:/A.dem",&a,"alpha");
        d.info = None;
        d.info_req=Some(5);
        d.info_busy=true;
        let a_key=d.stash_active(true).unwrap();
        open_fixture(&mut d,"C:/B.dem",&b,"beta");
        d.req=6;
        assert!(!d.is_current_request(5));
        // A's pending info finishes while B is open. It may update cached A, not B.
        assert!(!d.apply_info_result(5, "C:/A.dem", Some(a.clone()), Some(serde_json::json!({"map":"a-new"}))));
        assert_eq!(d.info.as_ref().unwrap()["map"],"beta");
        let cached = d.take_cached(&a_key).unwrap();
        assert_eq!(cached.info.as_ref().unwrap()["map"],"a-new");
        assert!(!cached.matches(Some(&stamp("C:/A.dem",99))));
        // Wrong fingerprint for B's current info request also must be ignored.
        d.info_req=Some(6);
        d.info_busy=true;
        assert!(!d.apply_info_result(6, "C:/B.dem", Some(stamp("C:/B.dem",99)), Some(serde_json::json!({"map":"wrong"}))));
        assert_eq!(d.info.as_ref().unwrap()["map"],"beta");
    }

    #[test]
    fn failure_restores_previous_usable_editor_and_keeps_raw_choices() {
        let mut d=DemoUi::with_reel(vec![],true);
        let a=stamp("C:/A.dem",1);
        open_fixture(&mut d,"C:/A.dem",&a,"alpha");
        d.picked.insert(1);
        let a_key=d.stash_active(true).unwrap();
        d.open_return=Some(a_key.clone());
        d.opening=Some("C:/bad.dem".into());
        // Recovery uses the same predicate as the actual failed parse handler.
        d.recover_previous(|p| (p=="C:/A.dem").then(||a.clone()));
        assert_eq!(d.current_path(),Some("C:/A.dem"));
        assert_eq!(d.picked,BTreeSet::from([1]));
        assert!(d.opening.is_none());

        // On failed or canceled changed-source load, the lightweight selection
        // remains available for a later retry; exact old keys can be revalidated.
        d.stash_active(true);
        let cached=d.take_cached(&a_key).unwrap();
        d.remembered_choices.insert(a_key.clone(),(cached.stamp.clone(),cached.choice.clone()));
        d.pending_restore=Some((cached.choice,true));
        d.pending_restore=None; // superseded by an unrelated request
        let (_,mut remembered)=d.remembered_choices.get(&a_key).unwrap().clone();
        let mut changed=parsed("C:/A.dem",&stamp("C:/A.dem",3),"alpha");
        changed.clips[0].kill_ticks=vec![999];
        remembered.revalidate(&changed);
        assert!(remembered.picked.is_empty());
    }

    #[test]
    fn changed_persisted_reel_requires_matching_group_kills_after_relaunch() {
        let path = "C:/replaced.dem";
        let old = stamp(path, 1);
        let fresh = stamp(path, 2);
        let previous = parsed(path,&old,"alpha");
        let entry = reel::Entry {
            demo:path.into(), source_stamp:Some(old.clone()), clip:previous.clips[0].clone(),
            ..Default::default()
        };
        let mut current = parsed(path,&fresh,"alpha");
        assert!(saved_group_matches(&current,&entry));
        current.clips[0].raw_ticks = vec![900,901];
        current.clips[0].kill_ticks = vec![900,901]; // same POV/round but different actual kills
        assert!(!saved_group_matches(&current,&entry));
    }

    #[test]
    fn evicts_heavy_editors_and_retains_lightweight_choices() {
        let mut d=DemoUi::with_reel(vec![],true);
        for i in 0..12 {
            let path=format!("C:/demo{i}.dem");
            let fp=stamp(&path,i);
            open_fixture(&mut d,&path,&fp,"alpha");
            d.picked.insert(1);
            // Pin each demo in reel to exercise the all-pinned case.
            d.reel.push(reel::Entry { demo:path.clone(), clip:d.parsed.as_ref().unwrap().clips[0].clone(), ..Default::default() });
            d.stash_active(true);
        }
        assert!(d.cache.len() <= 8);
        assert_eq!(d.cache.len()+d.remembered_choices.len(),12);
        assert!(d.remembered_choices.values().all(|(_, choice)| choice.picked == BTreeSet::from([1])));
    }
}

#[cfg(test)]
mod synchronized_collateral_tests {
    use super::*;

    #[test]
    fn same_tick_peers_select_and_clear_together() {
        let frags: Vec<_> = ["a","b"].into_iter().map(|victim| {
            let clip=Clip { steamid:"me".into(),round:1,kind:"single".into(),kills:1,
                kill_ticks:vec![120],raw_ticks:vec![120],victims:vec![victim.into()],..Default::default() };
            KillMoment { id:clip.single_id().unwrap(),clip,victim_name:victim.into(),weapon:"awp".into() }
        }).collect();
        let p=Parsed { single_kills:frags,..Default::default() };
        let mut groups=BTreeSet::new();
        let mut individual=IndividualSelection::default();
        // An older reel may have only one victim selected: both display and raw
        // render cover the inseparable physical event.
        individual.set(p.single_kills[0].id.clone(),true);
        assert_eq!(selected_ids(&p,"me",&groups,&individual).len(),2);
        assert_eq!(raw_selected_clips(&p,"me",&groups,&individual).len(),2);
        set_individual_synced(&p,"me",p.single_kills[1].id.clone(),false,&mut groups,&mut individual,&ClipSettings::default());
        assert!(individual.picked.is_empty());
        assert!(raw_selected_clips(&p,"me",&groups,&individual).is_empty());
    }

    #[test]
    fn combine_option_is_off_and_only_adjacent_selected_frags_join() {
        let settings=ClipSettings::default();
        assert!(!settings.combine_individual_frags);
        let make=|tick:i64,start:i64,end:i64,victim:&str| Clip {
            steamid:"me".into(),round:1,kind:"single".into(),kills:1,
            start,end,kill_ticks:vec![tick],raw_ticks:vec![tick],victims:vec![victim.into()],
            single_bounds:Some(demo::SingleBounds {start,end:Some(end)}),..Default::default()
        };
        let first=make(100,50,150,"a");
        let second=make(200,150,250,"b");
        let last=make(400,350,450,"d");
        let raw=vec![first,second,last];
        assert_eq!(job::normalize_selected_clips_for_render("me",raw.clone(),&settings).len(),3);
        let mut enabled=settings;
        enabled.combine_individual_frags=true;
        assert_eq!(job::normalize_selected_clips_for_render("me",raw,&enabled).len(),2);
    }
}

#[cfg(test)]
mod highlight_category_tests {
    use super::*;

    fn frag(round: u32, tick: i64, tags: &[&str], victim: &str) -> KillMoment {
        let c = Clip {
            steamid: "me".into(), round, kind: "single".into(), kills: 1, hs: 1,
            tags: tags.iter().map(|t| t.to_string()).collect(),
            kill_ticks: vec![tick], raw_ticks: vec![tick], victims: vec![victim.into()],
            ..Default::default()
        };
        KillMoment { id: c.single_id().unwrap(), clip: c, victim_name: victim.into(), weapon: "ak47".into() }
    }

    fn group(round: u32, ticks: &[i64], victims: &[&str], tags: &[&str]) -> Clip {
        Clip {
            steamid: "me".into(), round, kind: "multi".into(), kills: ticks.len() as u32,
            tags: tags.iter().map(|t| t.to_string()).collect(),
            kill_ticks: ticks.to_vec(), raw_ticks: ticks.to_vec(),
            victims: victims.iter().map(|v| v.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn highlight_categories_exact_or_and_unknown() {
        let flick = frag(1, 100, &["flick"], "a");
        let air = frag(2, 200, &["jumping", "\u{0432} \u{043f}\u{0440}\u{044b}\u{0436}\u{043a}\u{0435}"], "b");
        let shot = frag(3, 300, &["one shot one kill"], "c");
        let unknown = frag(4, 400, &["wallbang"], "d"); // HS only doesn't verify one-shot
        let all = [&flick.clip, &air.clip, &shot.clip, &unknown.clip];
        assert_eq!(detected_categories(&air.clip), [false, true, false]);
        assert_eq!(detected_categories(&unknown.clip), [false; 3]);
        assert_eq!(count_categories(all.iter().copied()), [1, 1, 1]);
        assert!(all.iter().all(|c| category_matches(&[false; 3], c)));
        assert_eq!(all.iter().filter(|c| category_matches(&[true, false, true], c)).count(), 2);
        assert!(!category_matches(&[false, false, true], &unknown.clip));

        let mut d = DemoUi::with_reel(vec![], true);
        d.player = Some("me".into());
        d.parsed = Some(Parsed {
            clips: vec![group(1, &[100, 110], &["a","b"], &["flick"]),
                        group(2, &[200, 210], &["c","d"], &["jumping"])],
            single_kills: vec![flick, air, shot, unknown],
            max_round: 4, ..Default::default()
        });
        d.categories = [true, true, false];
        assert_eq!(d.rounds().iter().filter(|r| d.shown(r)).count(), 2);
        d.filter[kind_idx("multi")] = false;
        assert_eq!(d.rounds().iter().filter(|r| d.shown(r)).count(), 0);
        d.individual.active = true;
        assert_eq!(d.individual_kills().iter().filter(|(_, k)| d.shown_individual(k)).count(), 2);
        d.individual.round = Some(2);
        assert_eq!(d.individual_kills().iter().filter(|(_, k)| d.shown_individual(k)).count(), 1);
        assert_eq!(d.category_counts(), [0, 1, 0]);
    }

    #[test]
    fn highlight_categories_filter_only_selection_survives_and_select_shown() {
        let flick = frag(1, 100, &["flick"], "a");
        let plain = frag(1, 110, &[], "b");
        let shot = frag(2, 200, &["one shot one kill"], "c");
        let air = frag(3, 300, &["jumping"], "d");
        let mut d = DemoUi::with_reel(vec![], true);
        d.player = Some("me".into());
        d.parsed = Some(Parsed {
            clips: vec![group(1, &[100,110], &["a","b"], &["flick"])],
            single_kills: vec![flick.clone(), plain.clone(), shot.clone(), air.clone()],
            max_round: 3, ..Default::default()
        });
        d.picked.insert(1);
        d.individual.picked.insert(shot.id.clone());
        let initial = d.selected_ids();
        d.categories = [false, true, false];
        assert_eq!(d.rounds().iter().filter(|r| d.shown(r)).count(), 0);
        assert_eq!(d.selected_ids(), initial);
        d.individual.active = true;
        let visible: Vec<KillId> = d.individual_kills().iter()
            .filter(|(_, k)| d.shown_individual(k))
            .map(|(_, k)| k.id.clone()).collect();
        assert_eq!(visible, vec![air.id.clone()]);
        d.individual.picked.extend(visible);
        assert_eq!(d.selected_ids(), BTreeSet::from([flick.id, plain.id, shot.id, air.id]));
        d.categories = [false; 3];
        assert_eq!(d.individual_kills().iter().filter(|(_, k)| d.shown_individual(k)).count(), 4);
        assert_eq!(d.selected_ids().len(), 4);
    }

    #[test]
    fn highlight_category_badges_are_prioritized_and_not_duplicated() {
        let c = group(1, &[100,110], &["a","b"], &[
            "2K", "wallbang", "through smoke", "no-scope", "while blind", "zeus",
            "jumping", "\u{0432} \u{043f}\u{0440}\u{044b}\u{0436}\u{043a}\u{0435}", "flick", "one shot one kill"
        ]);
        let labels = grouped_tag_labels(&c, &demo::tag_label("2K"));
        assert_eq!(labels.len(), 5);
        for (key, _) in MOMENT_CATEGORIES {
            assert_eq!(labels.iter().filter(|label| demo::norm_tag(label) == key).count(), 1);
        }
        let lead = demo::tag_label("jumping");
        assert!(!grouped_tag_labels(&c, &lead).contains(&lead));
    }
}

#[cfg(test)]
mod archive_bulk_ui_tests {
    use super::*;
    use std::{path::PathBuf,time::{Duration,UNIX_EPOCH}};
    fn stamp(path:&str,version:u64)->DemoStamp{
        DemoStamp {canonical:PathBuf::from(path),size:version+1000,modified:UNIX_EPOCH+Duration::from_secs(version),created:None}
    }

    fn item(path:&str)->archive::Demo{
        archive::Demo {path:path.into(),file:file_name(path).into(),title:String::new(),size:1000,clips:None,
            info:None,added_at:0,opened_at:0}
    }

    fn model(path:&str,version:u64)->demo::ArchiveLoaded{
        let stamp=stamp(path,version);
        let mut clips=Vec::new();
        let mut single_kills=Vec::new();
        for player in ["me","other"] {
            // Good ranked group and a separate ordinary frag.
            let group=Clip {steamid:player.into(),round:1,kind:"multi".into(),kills:2,score:60,
                start:64,end:220,kill_ticks:vec![100,180],raw_ticks:vec![100,180],
                victims:vec!["a".into(),"b".into()],..Default::default()};
            clips.push(group);
            clips.push(Clip {steamid:player.into(),round:2,kind:"multi".into(),kills:2,score:20,
                start:290,end:430,kill_ticks:vec![320,400],raw_ticks:vec![320,400],
                victims:vec!["c".into(),"d".into()],..Default::default()});
            for (round,tick,victim) in [(1,100,"a"),(1,180,"b"),(2,320,"c"),(2,400,"d")] {
                let clip=Clip {steamid:player.into(),round,kind:"single".into(),kills:1,
                    start:tick-20,end:tick+20,kill_ticks:vec![tick],raw_ticks:vec![tick],
                    victims:vec![victim.into()],..Default::default()};
                single_kills.push(KillMoment {id:clip.single_id().unwrap(),clip,victim_name:victim.into(),weapon:"ak47".into()});
            }
        }
        let parsed=Parsed {path:path.into(),size:stamp.size,max_round:2,source_stamp:Some(stamp.clone()),clips,single_kills,
            players:vec![
                demo::Player {id:"bad".into(),name:"bad".into(),slot:None,kills:100},
                demo::Player {id:"me".into(),name:"Me".into(),slot:Some(1),kills:4},
                demo::Player {id:"other".into(),name:"Other".into(),slot:Some(2),kills:4}],
            ..Default::default()};
        demo::ArchiveLoaded {parsed,stamp,info:None}
    }

    #[test]
    fn import_keeps_current_pov_and_empty_choices_no_duplicate_paths() {
        let mut d=DemoUi::with_reel(vec![],true);
        let a="C:/a.dem";
        let b="C:/b.dem";
        let wanted=vec!["bad".into(),"me".into()];
        assert!(!d.install_archive_loaded(&item(a),model(a,1),&wanted).unwrap());
        assert_eq!(d.current_path(),Some(a));
        assert_eq!(d.player.as_deref(),Some("me"));
        assert!(d.picked.is_empty() && d.group_picks_explicit);
        // Existing manual POV choice must survive reimport.
        d.player=Some("other".into());
        d.refresh_active_best("A","");
        d.individual.active=true;
        d.individual.round=Some(2);
        let picked=d.parsed.as_ref().unwrap().single_kills.iter().find(|k|k.clip.steamid=="other"&&k.id.round==2).unwrap().id.clone();
        d.individual.picked.insert(picked.clone());
        assert!(!d.install_archive_loaded(&item(b),model(b,2),&wanted).unwrap());
        assert_eq!(d.current_path(),Some(a));
        assert_eq!(d.player.as_deref(),Some("other"));
        assert!(d.individual.picked.contains(&picked));
        assert_eq!(d.individual.round,Some(2));
        let bp=stamp(b,2);
        assert!(d.warm_archive_best("c:/B.dem",&bp,"B",""));
        assert!(d.warm_archive_best(b,&bp,"B",""));
        assert_eq!(d.loaded_best.len(),2);
        assert_eq!(d.cache.len(),1);
        assert_eq!(d.ordered_paths().len(),2);
        assert!(d.reel.is_empty()); // importing is not selecting clips
    }

    #[test]
    fn best_all_preserves_partial_solos_and_is_idempotent_in_actual_reel() {
        let mut d=DemoUi::with_reel(vec![],true);
        let a="C:/a.dem";
        let b="C:/b.dem";
        let wanted=vec!["me".into()];
        d.install_archive_loaded(&item(a),model(a,1),&wanted).unwrap();
        d.install_archive_loaded(&item(b),model(b,2),&wanted).unwrap();
        let akey=d.key(a);
        let bkey=d.key(b);
        let sid=d.parsed.as_ref().unwrap().single_kills.iter().find(|k|k.clip.steamid=="me"&&k.id.tick==100).unwrap().id.clone();
        d.individual.picked.insert(sid.clone());
        // A's best group is partially chosen as solo; never re-add its other frag.
        assert_eq!(d.apply_bulk_best(&akey,&stamp(a,1)),Some((0,1)));
        assert!(d.picked.is_empty());
        assert!(d.individual.picked.contains(&sid));

        // B's best is added to the physical reel, not just its inactive editor.
        assert_eq!(d.apply_bulk_best(&bkey,&stamp(b,2)),Some((1,0)));
        assert_eq!(d.apply_bulk_best(&bkey,&stamp(b,2)),Some((0,0)));
        assert_eq!(d.reel.len(),1);
        assert_eq!(d.reel[0].clip.round,1);
        assert_eq!(d.reel[0].clip.steamid,"me");
        let cached=d.cache.iter().find(|c|c.key==bkey).unwrap();
        let source=job::Source::of_clips(&cached.parsed,"me",
            d.other_reel_entries().into_iter().map(|e|e.clip).collect(),clipforge_core::skincat::Choice::default()).unwrap();
        assert_eq!(source.clips.len(),1);
        assert_eq!(cached.choice.picked,BTreeSet::from([1]));
        assert!(cached.choice.group_signatures.contains_key(&1));
    }

    #[test]
    fn evicted_models_keep_best_summary_and_exact_choice_for_warm_reimport() {
        let mut d=DemoUi::with_reel(vec![],true);
        let wanted=vec!["me".into()];
        for i in 0..12u64 {
            let path=format!("C:/demo{i}.dem");
            d.install_archive_loaded(&item(&path),model(&path,i+1),&wanted).unwrap();
        }
        assert_eq!(d.loaded_best.len(),12);
        assert!(d.cache.len()<=8);
        let key=d.key("C:/demo1.dem");
        assert!(d.remembered_choices.contains_key(&key));
        let fp=stamp("C:/demo1.dem",2);
        assert!(d.warm_archive_best("C:/demo1.dem",&fp,"D1",""));
        assert_eq!(d.apply_bulk_best(&key,&fp),Some((1,0)));
        assert_eq!(d.apply_bulk_best(&key,&fp),Some((0,0)));
        let (_,choice)=d.remembered_choices.get(&key).unwrap();
        assert_eq!(choice.picked,BTreeSet::from([1]));
        assert!(choice.group_signatures.contains_key(&1));
        assert_eq!(d.reel.iter().filter(|e|d.key(&e.demo)==key).count(),1);
    }

    #[test]
    fn changed_active_source_is_not_overwritten() {
        let mut d=DemoUi::with_reel(vec![],true);
        let a="C:/a.dem";
        let wanted=vec!["me".into()];
        d.install_archive_loaded(&item(a),model(a,1),&wanted).unwrap();
        d.picked.insert(1);
        assert!(d.install_archive_loaded(&item(a),model(a,2),&wanted).is_err());
        assert_eq!(d.stamp.as_ref(),Some(&stamp(a,1)));
        assert_eq!(d.picked,BTreeSet::from([1]));
    }

    #[test]
    fn mixed_failure_report_and_cancellation_reject_late_results() {
        let mut bulk=BulkUi::default();
        let id=bulk.token();
        bulk.run=Some(BulkRun{id,planning:false,queue:VecDeque::from([item("C:/next.dem")]),
            current:None,wanted:vec![],report:BulkReport{total:4,done:2,added:1,
            errors:vec![("C:/missing.dem".into(),"missing".into())],..Default::default()}});
        assert!(bulk.accepts(id) && bulk.busy());
        bulk.finish(true);
        assert!(!bulk.accepts(id)&&!bulk.busy());
        assert!(bulk.report.as_ref().unwrap().cancelled);
        assert_eq!(bulk.report.as_ref().unwrap().added,1);
        assert_eq!(bulk.report.as_ref().unwrap().errors.len(),1);
        let next=bulk.token();
        assert_ne!(id,next);
    }
}

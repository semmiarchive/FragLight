// Demo parsing: kills from scripts/parse.cjs → moment clips. Every round of every player gets a score and tags (clutches, opening kills, wallbangs,
// no-scopes, multikill speed, eco, ninja defuses). Clips are multikills, won clutches and single
// frags if they're actually pretty.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

#[path = "demo_cache.rs"]
mod cache;
pub use cache::{cached_parse, invalidate_parse, parse_cache_stats, source_stamp, DemoStamp, ParseCacheStats};

#[path = "frag_score.rs"]
mod frag_score;
pub use frag_score::{FragScore, StrictEligibility};

pub const TICKRATE: f64 = 64.0;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Clip {
    pub steamid: String,
    pub name: String,
    pub slot: Option<u32>,
    pub round: u32,
    pub kills: u32,
    pub hs: u32,
    pub score: u32,
    /// ace, clutch, multi, skill
    pub kind: String,
    /// tags are data ("3K", "clutch 1v2", "wallbang"…), see norm_tag
    pub tags: Vec<String>,
    pub clutch: u32,
    pub start: i64,
    pub end: i64,
    pub kill_ticks: Vec<i64>,
    pub raw_ticks: Vec<i64>,
    pub victims: Vec<String>,
    pub hs_ticks: Vec<i64>,
    /// the player's gun shots inside the clip (shake on shots)
    #[serde(default)]
    pub shot_ticks: Vec<i64>,
    pub ends_round: bool,
    pub respawn: Option<i64>,
    pub next_start: Option<i64>,
    /// Allowed span of an individual kill. Old/reel grouped clips keep None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub single_bounds: Option<SingleBounds>,
    /// Confirmed POV defuse intervals, exclusive end. None denotes a pre-R7 saved clip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defuse_spans: Option<Vec<DefuseSpan>>,
    /// Aesthetic heuristic, separate from legacy competitive ranking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frag_score: Option<FragScore>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefuseSpan {
    pub start: i64,
    pub end: i64,
}

/// Stable identifier for one kill of the selected player in a demo. Two
/// collateral victims may share a tick but are still different picks.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KillId {
    pub round: u32,
    pub tick: i64,
    pub victim: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SingleBounds {
    pub start: i64,
    /// Exclusive upper recording bound; None if an old demo has no reliable end.
    pub end: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct KillMoment {
    pub id: KillId,
    pub clip: Clip,
    pub victim_name: String,
    pub weapon: String,
}

impl Clip {
    pub fn single_id(&self) -> Option<KillId> {
        if self.kind != "single" { return None; }
        Some(KillId {
            round: self.round,
            tick: *self.raw_ticks.first().or_else(|| self.kill_ticks.first())?,
            victim: self.victims.first()?.clone(),
        })
    }

    /// A combined same-tick collateral recording may represent several manual IDs.
    pub fn single_ids(&self) -> Vec<KillId> {
        let Some(first) = self.single_id() else { return vec![] };
        let ticks = if self.raw_ticks.is_empty() { &self.kill_ticks } else { &self.raw_ticks };
        self.victims.iter().enumerate().map(|(i, victim)| KillId {
            round: self.round, tick: ticks.get(i).copied().unwrap_or(first.tick), victim: victim.clone(),
        }).collect()
    }

    /// Recalculate a single from its actual kill tick, rather than moving
    /// already-clamped edges when the recording padding changes.
    pub(crate) fn set_single_padding(&mut self, before: f64, after: f64) {
        let Some(id) = self.single_id() else { return };
        let bounds = self.single_bounds.unwrap_or(SingleBounds { start: 0, end: None });
        let pad = |s: f64| (s.max(0.0) * TICKRATE).round() as i64;
        let last = self.kill_ticks.iter().copied().max().unwrap_or(id.tick).max(id.tick);
        self.start = id.tick.saturating_sub(pad(before)).max(bounds.start).min(id.tick);
        self.end = last.saturating_add(pad(after)).max(last.saturating_add(1));
        if let Some(end) = bounds.end { self.end = self.end.min(end).max(last.saturating_add(1)); }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Player {
    pub id: String,
    pub name: String,
    pub kills: u32,
    pub slot: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Member {
    pub id: String,
    pub name: String,
    pub team: i64,
    pub slot: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Hurt {
    pub steamid: String,
    pub victim: String,
    pub tick: i64,
    pub dmg: i64,
    pub head: bool,
}

/// What the demo "fixed" by itself (scripts/fixdemo.cjs): the FACEIT chicken and broken text
#[derive(Debug, Clone, Default)]
pub struct Fixed {
    pub error: Option<String>,
    pub crash: Vec<String>,
    pub text: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Parsed {
    pub path: String,
    /// Provenance from the stable parser run, not the current metadata at selection time.
    pub source_stamp: Option<DemoStamp>,
    pub size: u64,
    pub players: Vec<Player>,
    pub roster: Vec<Member>,
    pub clips: Vec<Clip>,
    /// Zero-frag defuse achievements remain available to badges, never to the recorder.
    pub defuse_badges: Vec<Clip>,
    /// All eligible individual kills, independent of the grouped highlight score.
    pub single_kills: Vec<KillMoment>,
    pub hurts: Vec<Hurt>,
    pub max_round: u32,
    pub fixed: Option<Fixed>,
}

// ---------- JSON helpers ----------

/// steamid as a string; null and empty become ""
fn sid(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}
fn num(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.parse().unwrap_or(0.0),
        Value::Bool(b) => *b as i64 as f64,
        _ => 0.0,
    }
}
fn int(v: &Value) -> i64 {
    num(v) as i64
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Null => false,
        _ => true,
    }
}
// Do not treat nonempty "false"/"0" strings as evidence of airborne.
// New classifier evidence is JSON booleans exclusively.
fn observed_flag(v: &Value) -> bool {
    v.as_bool() == Some(true) || v.as_i64() == Some(1) ||
        v.as_str().is_some_and(|s| s == "1" || s.eq_ignore_ascii_case("true"))
}
fn highlight_flag(event: &Value, name: &str) -> bool {
    event["fraglight_highlight"][name].as_bool() == Some(true)
}
const CATEGORY_TAGS: [&str; 3] = ["flick", "jumping", "one shot one kill"];
fn add_category(tags: &mut Vec<String>, tag: &str) {
    if !tags.iter().any(|t| t == tag) { tags.push(tag.into()); }
}
fn has_category(tags: &[String]) -> bool {
    CATEGORY_TAGS.iter().any(|category| tags.iter().any(|t| t.as_str() == *category))
}

fn team(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))
}
fn arr(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], |a| a.as_slice())
}

// ---------- scores ----------

const P_KILL: u32 = 10;
const P_HS: u32 = 4;
const P_WALL: u32 = 8;
const P_SMOKE: u32 = 6;
const P_NOSCOPE: u32 = 12;
const P_AIR: u32 = 8;
const P_BLIND: u32 = 10;
const P_KNIFE: u32 = 15;
const P_TASER: u32 = 10;
const P_LONG: u32 = 5;
const P_COLLAT: u32 = 15;
const P_FAST: u32 = 14;
const P_QUICK: u32 = 7;
const P_ALL_HS: u32 = 10;
const P_OPENING: u32 = 5;
const P_CLUTCH_PER_ENEMY: u32 = 20;
const P_CLUTCH_TRY: u32 = 4;
const P_ECO: u32 = 5;
const P_PISTOL: u32 = 4;
const P_DECISIVE: u32 = 10;
const P_NINJA: u32 = 25;
const P_DEFUSE: u32 = 5;
const SINGLE_MIN: u32 = 22;

fn multi_pts(n: usize) -> u32 {
    match n.min(5) {
        2 => 8,
        3 => 22,
        4 => 45,
        5 => 90,
        _ => 0,
    }
}

/// Saved tags (badges, reels) may be stored translated. This brings any tag to its English key,
/// numbers included.
pub fn norm_tag(t: &str) -> String {
    for tpl in ["clutch 1v{n}", "{v} m", "in {v} s"] {
        if let Some(en) = crate::i18n::untranslate(tpl, t) {
            return en;
        }
    }
    crate::i18n::to_en(t).to_string()
}

/// Tag text for the UI in the current language
pub fn tag_label(t: &str) -> String {
    let t = norm_tag(t);
    if let Some(n) = t.strip_prefix("clutch 1v") {
        return t!("clutch 1v{n}", n);
    }
    if let Some(v) = t.strip_suffix(" m") {
        return t!("{v} m", v);
    }
    if let Some(v) = t.strip_prefix("in ").and_then(|r| r.strip_suffix(" s")) {
        return t!("in {v} s", v);
    }
    crate::i18n::tr_any(&t).to_string()
}

/// Tiers: (threshold, id, name)
pub const TIERS: [(u32, &str, &str); 5] = [(130, "legend", "Legend"), (80, "epic", "Epic"), (45, "top", "Top"), (25, "good", "Good"), (0, "ok", "Regular")];
pub fn tier_of(score: u32) -> (u32, &'static str, &'static str) {
    let t = *TIERS.iter().find(|t| score >= t.0).unwrap_or(&TIERS[4]);
    (t.0, t.1, crate::i18n::tr(t.2))
}

fn wname(w: &Value) -> String {
    let s = match w {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    };
    s.strip_prefix("weapon_").map(str::to_string).unwrap_or(s)
}
fn is_sniper(w: &str) -> bool {
    ["awp", "ssg08", "scar20", "g3sg1"].iter().any(|s| w.contains(s))
}
fn is_knife(w: &str) -> bool {
    w.contains("knife") || w.contains("bayonet")
}

struct Snap {
    team: i64,
    equip: f64,
    score: Option<f64>,
}
struct RoundCtx {
    start: i64,
    players: Vec<(String, Snap)>,
}

fn snap_of(r: &Value) -> RoundCtx {
    RoundCtx {
        start: int(&r["start"]),
        players: arr(&r["players"])
            .iter()
            .map(|p| (sid(&p["id"]), Snap { team: int(&p["team"]), equip: num(&p["equip"]), score: p["score"].as_f64() }))
            .collect(),
    }
}

struct Kill {
    tick: i64,
    victim: String,
    hs: bool,
    wall: bool,
    smoke: bool,
    noscope: bool,
    air: bool,
    shot_air: bool,
    flick: bool,
    one_shot: bool,
    blind: bool,
    knife: bool,
    taser: bool,
    dist: f64,
    opening: bool,
    left: Option<usize>,
}

struct Mover {
    id: String,
    name: String,
    team: Option<i64>,
    kills: Vec<Kill>,
    defuse: Option<(i64, bool)>,
}

/// One decimal with halves rounded up (Rust rounds to even: 0.25 → "0.2" instead of "0.3").
/// Seconds here are ticks / 64, ten times that is exact in a double.
fn js_fixed1(x: f64) -> String {
    format!("{:.1}", (x * 10.0).round() / 10.0)
}

pub fn build_moments(raw: &Value, before: f64, after: f64) -> Vec<Clip> {
    let tr = TICKRATE;
    let all_rounds = arr(&raw["rounds"]);
    let rounds: Vec<(u32, RoundCtx)> = all_rounds.iter().filter(|r| !r["round"].is_null()).map(|r| (int(&r["round"]) as u32, snap_of(r))).collect();
    let end_snap = all_rounds.iter().find(|r| r["round"].is_null()).map(snap_of);
    let by_num: HashMap<u32, &RoundCtx> = rounds.iter().map(|(n, r)| (*n, r)).collect();
    let last_round = rounds.iter().map(|r| r.0).max().unwrap_or(0);
    let half = 13;

    let score_of = |snap: Option<&RoundCtx>, id: &str| snap.and_then(|s| s.players.iter().find(|p| p.0 == id)).and_then(|p| p.1.score);
    let won_round = |r: u32, id: &str| -> Option<bool> {
        let a = score_of(by_num.get(&r).copied(), id)?;
        let b = score_of(by_num.get(&(r + 1)).copied().or(end_snap.as_ref()), id)?;
        Some(b > a)
    };

    // deaths by round (round order as in a JS Map: by first appearance)
    let mut order: Vec<u32> = Vec::new();
    let mut deaths_by: HashMap<u32, Vec<&Value>> = HashMap::new();
    for d in arr(&raw["events"]) {
        let r = (int(&d["total_rounds_played"]) + 1) as u32;
        let st = by_num.get(&r);
        if !rounds.is_empty() && st.is_none_or(|st| int(&d["tick"]) < st.start) {
            continue;
        }
        deaths_by.entry(r).or_insert_with(|| {
            order.push(r);
            Vec::new()
        });
        deaths_by.get_mut(&r).unwrap().push(d);
    }

    let respawns: Vec<i64> = arr(&raw["respawns"]).iter().map(int).collect();
    let mut moments = Vec::new();
    for r in order {
        let mut list = deaths_by.remove(&r).unwrap_or_default();
        list.sort_by_key(|d| int(&d["tick"]));
        let st = by_num.get(&r).copied();
        let players: &[(String, Snap)] = st.map_or(&[], |s| s.players.as_slice());
        let team_of: HashMap<&str, i64> = players.iter().map(|p| (p.0.as_str(), p.1.team)).collect();
        let equip_of: HashMap<&str, f64> = players.iter().map(|p| (p.0.as_str(), p.1.equip)).collect();
    // alive per side (insertion order matters: a clutch needs the single one left)
        let mut alive: HashMap<i64, Vec<String>> = HashMap::from([(2, vec![]), (3, vec![])]);
        for p in players {
            if p.1.team == 2 || p.1.team == 3 {
                let v = alive.get_mut(&p.1.team).unwrap();
                if !v.contains(&p.0) {
                    v.push(p.0.clone());
                }
            }
        }
        let other = |t: i64| if t == 2 { 3 } else { 2 };
        let mut clutch: HashMap<i64, (String, usize, i64)> = HashMap::new();
        let mut per: Vec<Mover> = Vec::new();
        let mut opened = false;

        for d in &list {
            let victim = sid(&d["user_steamid"]);
            let attacker = sid(&d["attacker_steamid"]);
            let vt = team_of.get(victim.as_str()).copied().or_else(|| team(&d["user_team_num"]));
            let at = team_of.get(attacker.as_str()).copied().or_else(|| team(&d["attacker_team_num"]));
            if let Some(v) = vt.and_then(|t| alive.get_mut(&t)) {
                v.retain(|x| *x != victim);
            }
            let real = !attacker.is_empty() && attacker != "0" && attacker != victim && at != vt;
            if real {
                let w = wname(&d["weapon"]);
                let k = Kill {
                    tick: int(&d["tick"]),
                    victim: victim.clone(),
                    hs: truthy(&d["headshot"]),
                    wall: num(&d["penetrated"]) > 0.0,
                    smoke: truthy(&d["thrusmoke"]),
                    noscope: truthy(&d["noscope"]) && is_sniper(&w),
                    air: observed_flag(&d["attackerinair"]),
                    shot_air: highlight_flag(d, "airborne"),
                    flick: highlight_flag(d, "flick"),
                    one_shot: highlight_flag(d, "oneShotOneKill"),
                    blind: truthy(&d["attackerblind"]),
                    knife: is_knife(&w),
                    taser: w.contains("taser"),
                    dist: num(&d["distance"]),
                    opening: !opened,
                    left: st.and(vt).and_then(|t| alive.get(&t)).map(|v| v.len()),
                };
                opened = true;
                let i = match per.iter().position(|m| m.id == attacker) {
                    Some(i) => i,
                    None => {
                        let name = d["attacker_name"].as_str().unwrap_or("").to_string();
                        per.push(Mover { id: attacker.clone(), name, team: at, kills: vec![], defuse: None });
                        per.len() - 1
                    }
                };
                per[i].kills.push(k);
            }
    // clutch: the player is the last one alive on their side
            if st.is_some() {
                let tick = int(&d["tick"]);
                for t in [2, 3] {
                    if !clutch.contains_key(&t) && alive[&t].len() == 1 && !alive[&other(t)].is_empty() {
                        clutch.insert(t, (alive[&t][0].clone(), alive[&other(t)].len(), tick));
                    }
                }
            }
        }

    // defuse: "ninja" if terrorists are still alive
        let next = by_num.get(&(r + 1)).map(|s| s.start);
        if let Some(st) = st {
            for df in arr(&raw["defuses"]) {
                let tick = int(&df["tick"]);
                if tick < st.start || next.is_some_and(|n| tick >= n) {
                    continue;
                }
                let mut t_alive: HashSet<&str> = st.players.iter().filter(|p| p.1.team == 2).map(|p| p.0.as_str()).collect();
                for d in &list {
                    if int(&d["tick"]) <= tick {
                        let u = sid(&d["user_steamid"]);
                        t_alive.remove(u.as_str());
                    }
                }
                let id = sid(&df["id"]);
                let i = match per.iter().position(|m| m.id == id) {
                    Some(i) => i,
                    None => {
                        per.push(Mover { id: id.clone(), name: String::new(), team: team_of.get(id.as_str()).copied(), kills: vec![], defuse: None });
                        per.len() - 1
                    }
                };
                per[i].defuse = Some((tick, !t_alive.is_empty()));
            }
        }

        for m in per {
            let ks = &m.kills;
            let n = ks.len();
            let mut s: u32 = 0;
            let mut tags: Vec<String> = Vec::new();
            let mut add = |s: &mut u32, pts: u32, tag: Option<String>| {
                *s += pts;
                if let Some(t) = tag {
                    if !tags.contains(&t) {
                        tags.push(t);
                    }
                }
            };
            for k in ks {
                s += P_KILL;
                if k.hs {
                    s += P_HS;
                }
                if k.wall {
                    add(&mut s, P_WALL, Some("wallbang".into()));
                }
                if k.smoke {
                    add(&mut s, P_SMOKE, Some("through smoke".into()));
                }
                if k.noscope {
                    add(&mut s, P_NOSCOPE, Some("no-scope".into()));
                }
                if k.air {
                    add(&mut s, P_AIR, Some("jumping".into()));
                }
                if k.blind {
                    add(&mut s, P_BLIND, Some("while blind".into()));
                }
                if k.knife {
                    add(&mut s, P_KNIFE, Some("knife kills".into()));
                }
                if k.taser {
                    add(&mut s, P_TASER, Some("zeus".into()));
                }
            }
            let far = ks.iter().map(|k| k.dist).fold(0.0, f64::max);
            if far >= 40.0 {
        add(&mut s, P_LONG, Some(format!("{} m", far.round() as i64)));
            }
            if ks.windows(2).any(|w| w[1].tick - w[0].tick <= 1) {
                add(&mut s, P_COLLAT, Some("collateral".into()));
            }
            if n >= 2 {
                s += multi_pts(n);
                let span = (ks[n - 1].tick - ks[0].tick) as f64 / tr;
                if span <= 3.0 {
        add(&mut s, P_FAST, Some(format!("in {} s", js_fixed1(span))));
                } else if span <= 6.0 {
        add(&mut s, P_QUICK, Some(format!("in {} s", js_fixed1(span))));
                }
            }
            let hs = ks.iter().filter(|k| k.hs).count();
            if n >= 3 && hs == n {
                add(&mut s, P_ALL_HS, Some("all headshots".into()));
            }
            if ks.first().is_some_and(|k| k.opening) {
                add(&mut s, P_OPENING, Some("opening kill".into()));
            }

            let cl = m.team.and_then(|t| clutch.get(&t)).filter(|c| c.0 == m.id).cloned();
            let won = won_round(r, &m.id) == Some(true);
            let mut clutch_won = false;
            if let Some(cl) = &cl {
                let after_n = ks.iter().filter(|k| k.tick >= cl.2).count() as u32;
                if won {
                    clutch_won = true;
        add(&mut s, P_CLUTCH_PER_ENEMY * cl.1 as u32, Some(format!("clutch 1v{}", cl.1)));
                } else if after_n > 0 {
                    s += P_CLUTCH_TRY * after_n;
                }
            }
            let me = equip_of.get(m.id.as_str()).copied().unwrap_or(0.0);
            let enemies: Vec<f64> = players.iter().filter(|p| p.1.team != 0 && Some(p.1.team) != m.team && (p.1.team == 2 || p.1.team == 3)).map(|p| p.1.equip).collect();
            let enemy_avg = if enemies.is_empty() { 0.0 } else { enemies.iter().sum::<f64>() / enemies.len() as f64 };
            if n > 0 && me > 0.0 && me <= 1500.0 && enemy_avg >= 3500.0 {
                add(&mut s, P_ECO * n as u32, Some("eco".into()));
            }
            if (r == 1 || r == half) && n >= 2 {
                add(&mut s, P_PISTOL, Some("pistol round".into()));
            }
            if r == last_round && won {
                add(&mut s, P_DECISIVE, Some("deciding round".into()));
            }
            if let Some((_, ninja)) = m.defuse {
                add(&mut s, if ninja { P_NINJA } else { P_DEFUSE }, ninja.then(|| "ninja defuse".into()));
            }

            let ninja = m.defuse.is_some_and(|d| d.1);
            // Confirmed special single frags belong to the category-filtered
            // highlights even below the old generic threshold. New categories
            // are score-neutral, so existing ranked scores/tiers keep meaning.
            let special = ks.iter().any(|k| k.flick || k.air || k.shot_air || k.one_shot);
            if !(n >= 2 || clutch_won || ninja || (n == 1 && (s >= SINGLE_MIN || special))) {
                continue;
            }
            let kind = if n >= 5 {
                "ace"
            } else if clutch_won {
                "clutch"
            } else if n >= 2 {
                "multi"
            } else if ninja {
                "clutch"
            } else {
                "skill"
            };
            let lead = if n >= 5 { Some("ACE".to_string()) } else if n >= 2 { Some(format!("{n}K")) } else { None };
            let ticks: Vec<i64> = ks.iter().map(|k| k.tick).collect();
            let mut from = f64::INFINITY;
            for t in &ticks {
                from = from.min(*t as f64);
            }
            // The defuse is round context, not a second highlight anchor.
            // Retain zero-frag analytics temporarily for the badge calculation.
            if n == 0 {
                if let Some((dt, _)) = m.defuse { from = dt as f64; }
            }
            if let (Some(cl), true) = (&cl, clutch_won && n > 0) {
                from = from.min(cl.2 as f64 - tr);
            }
            let mut to = f64::NEG_INFINITY;
            for t in &ticks {
                to = to.max(*t as f64);
            }
            if n == 0 {
                if let Some((dt, _)) = m.defuse { to = dt as f64; }
            }
            if !from.is_finite() || !to.is_finite() { continue; }
            let next_start = by_num.get(&(r + 1)).map(|s| s.start);
            let mut kill_ticks = ticks.clone();
            kill_ticks.sort();
            let mut all_tags = Vec::new();
            if let Some(l) = lead {
                all_tags.push(l);
            }
            all_tags.extend(tags);
            for (has, tag) in [
                (ks.iter().any(|k| k.flick), "flick"),
                (ks.iter().any(|k| k.air || k.shot_air), "jumping"),
                (ks.iter().any(|k| k.one_shot), "one shot one kill"),
            ] {
                if has { add_category(&mut all_tags, tag); }
            }
            moments.push(Clip {
                steamid: m.id.clone(),
                name: m.name.clone(),
                slot: None,
                round: r,
                kills: n as u32,
                hs: hs as u32,
                score: s,
                kind: kind.into(),
                tags: all_tags,
                clutch: if clutch_won { cl.as_ref().map_or(0, |c| c.1 as u32) } else { 0 },
                start: (from - before * tr).round().max(0.0) as i64,
                end: (to + after * tr).round() as i64,
                kill_ticks,
                raw_ticks: ticks.clone(),
                victims: ks.iter().map(|k| k.victim.clone()).collect(),
                hs_ticks: ks.iter().filter(|k| k.hs).map(|k| k.tick).collect(),
                shot_ticks: vec![],
                ends_round: ks.last().is_some_and(|k| k.left == Some(0)) || clutch_won || m.defuse.is_some(),
                respawn: respawns.iter().copied().find(|t| (*t as f64) > to && next_start.is_none_or(|n| *t < n)),
                next_start,
                single_bounds: None,
                defuse_spans: None,
                frag_score: None,
            });
        }
    }
    moments.sort_by_key(|m| m.start);
    moments
}

/// Build separate manual choices without changing the existing ranked moments.
fn build_single_kills(raw: &Value, before: f64, after: f64) -> Vec<KillMoment> {
    let rounds: BTreeMap<u32, RoundCtx> = arr(&raw["rounds"]).iter()
        .filter_map(|r| {
            let n = r["round"].as_u64().and_then(|n| u32::try_from(n).ok())?;
            Some((n, snap_of(r)))
        }).collect();
    let demo_end = arr(&raw["rounds"]).iter().find(|r| r["round"].is_null())
        .map(|r| int(&r["start"])).filter(|&t| t > 0);
    let mut respawns: Vec<i64> = arr(&raw["respawns"]).iter().map(int).filter(|&t| t > 0).collect();
    respawns.sort_unstable();
    respawns.dedup();

    let mut deaths: Vec<&Value> = arr(&raw["events"]).iter().collect();
    deaths.sort_by_key(|d| int(&d["tick"]));
    let event_round = |d: &Value| u32::try_from(int(&d["total_rounds_played"])).ok()
        .and_then(|n| n.checked_add(1));
    // With no freeze-end snapshots, at least do not cross a known later round event.
    let mut first_event: BTreeMap<u32, i64> = BTreeMap::new();
    for d in &deaths {
        if let Some(r) = event_round(d) {
            first_event.entry(r).or_insert(int(&d["tick"]));
        }
    }
    let mut dead: HashMap<u32, HashSet<String>> = HashMap::new();
    let mut own_ticks: HashMap<(String, u32), Vec<i64>> = HashMap::new();
    let mut seen: HashSet<(String, KillId)> = HashSet::new();
    let mut out = Vec::new();
    for d in deaths {
        let Some(round) = event_round(d) else { continue };
        let tick = int(&d["tick"]);
        if tick <= 0 { continue; }
        let snap = rounds.get(&round);
        let next_start = rounds.range((std::ops::Bound::Excluded(round), std::ops::Bound::Unbounded))
            .next().map(|(_, s)| s.start);
        if snap.is_some_and(|s| tick < s.start) || next_start.is_some_and(|t| tick >= t)
            || demo_end.is_some_and(|t| tick > t) { continue; }
        if snap.is_none() && !rounds.is_empty() {
            // A missing snapshot between two known rounds is usable with
            // conservative event/respawn bounds. Do not treat unbounded
            // first/last missing snapshots as real rounds (warmup/restart).
            let prior = rounds.range(..round).next_back().map(|(_, s)| s.start);
            if !prior.is_some_and(|t| tick > t) || next_start.is_none() { continue; }
        }
        // A round_start precedes its freeze_end. Use the actual next respawn
        // as a stable cap for the entire old round, even if a stale event's
        // round number would otherwise classify a freeze-time death as a frag.
        let next_respawn = snap.and_then(|s| respawns.iter().copied().find(|&t| t > s.start
            && next_start.is_none_or(|n| t <= n)));
        if next_respawn.is_some_and(|t| tick >= t) { continue; }

        let attacker = sid(&d["attacker_steamid"]);
        let raw_victim = sid(&d["user_steamid"]);
        let victim = if raw_victim.is_empty() || raw_victim == "0" {
            // Offline bot victims can have steamid zero. Distinguish their
            // visible names/user IDs instead of conflating their collaterals.
            let name = d["user_name"].as_str().unwrap_or("");
            let entity = sid(&d["user_userid"]);
            if name.is_empty() && entity.is_empty() { continue; }
            format!("bot:{entity}:{name}")
        } else { raw_victim.clone() };
        let team_at = |id: &str, fallback: &Value| snap.and_then(|s| s.players.iter().find(|p| p.0 == id))
            .map(|p| p.1.team).filter(|&t| matches!(t, 2 | 3))
            .or_else(|| team(fallback).filter(|&t| matches!(t, 2 | 3)));
        let at = team_at(&attacker, &d["attacker_team_num"]);
        let vt = if raw_victim.is_empty() || raw_victim == "0" { team(&d["user_team_num"]) } else { team_at(&victim, &d["user_team_num"]) };
        let lost = dead.entry(round).or_default();
        if !raw_victim.is_empty() && raw_victim != "0" { lost.insert(raw_victim.clone()); }
        if attacker.is_empty() || attacker == "0" || attacker == raw_victim { continue; }
        // A non-selectable own teamkill must not leak into adjacent selected
        // enemy-kill footage either.
        own_ticks.entry((attacker.clone(),round)).or_default().push(tick);
        if at.is_some() && at == vt { continue; }
        let id = KillId { round, tick, victim: victim.clone() };
        if !seen.insert((attacker.clone(), id.clone())) { continue; }

        let lower = snap.map(|s| s.start).or_else(|| respawns.iter().rev().copied().find(|&t| t <= tick))
            .or_else(|| (!rounds.is_empty()).then(|| first_event[&round]))
            .unwrap_or(0).max(0);
        let mut upper = next_start.or_else(|| demo_end.filter(|&t| t >= tick).map(|t| t.saturating_add(1)));
        if let Some(respawn) = next_respawn.or_else(|| respawns.iter().copied().find(|&t| t > tick)) {
            upper = Some(upper.map_or(respawn, |t| t.min(respawn)));
        }
        if upper.is_none() {
            upper = first_event.range((std::ops::Bound::Excluded(round), std::ops::Bound::Unbounded))
                .map(|(_, &t)| t).find(|&t| t > tick);
        }

        let weapon = wname(&d["weapon"]);
        let hs = truthy(&d["headshot"]);
        let mut score = P_KILL + if hs { P_HS } else { 0 };
        let mut tags = Vec::new();
        for (has, pts, tag) in [
            (num(&d["penetrated"]) > 0.0, P_WALL, "wallbang"),
            (truthy(&d["thrusmoke"]), P_SMOKE, "through smoke"),
            (truthy(&d["noscope"]) && is_sniper(&weapon), P_NOSCOPE, "no-scope"),
            (observed_flag(&d["attackerinair"]), P_AIR, "jumping"),
            (truthy(&d["attackerblind"]), P_BLIND, "while blind"),
            (is_knife(&weapon), P_KNIFE, "knife kills"),
            (weapon.contains("taser"), P_TASER, "zeus"),
        ] {
            if has { score += pts; tags.push(tag.to_string()); }
        }
        // Preserve the established air score once when the game's own
        // death event says so; additional shot evidence is a tag, not a second
        // air bonus. Flick and one-shot tags never inflate ranked score.
        for (has, tag) in [
            (highlight_flag(d, "flick"), "flick"),
            (highlight_flag(d, "airborne"), "jumping"),
            (highlight_flag(d, "oneShotOneKill"), "one shot one kill"),
        ] {
            if has { add_category(&mut tags, tag); }
        }
        let ends_round = snap.is_some_and(|s| vt.is_some_and(|t| {
            let mut enemy = s.players.iter().filter(|p| p.1.team == t).peekable();
            enemy.peek().is_some() && enemy.all(|p| lost.contains(&p.0))
        }));
        let clip = Clip {
            steamid: attacker, name: d["attacker_name"].as_str().unwrap_or("").into(),
            round, kills: 1, hs: hs as u32, score, kind: "single".into(), tags,
            kill_ticks: vec![tick], raw_ticks: vec![tick], victims: vec![victim],
            hs_ticks: if hs { vec![tick] } else { vec![] },
            // Individual picks don't append the optional post-round reaction of a grouped moment.
            ends_round, respawn: None, next_start,
            single_bounds: Some(SingleBounds { start: lower, end: upper }),
            ..Clip::default()
        };
        out.push(KillMoment { id, clip, victim_name: d["user_name"].as_str().unwrap_or("").into(), weapon });
    }

    // Distinct neighbouring kills by the same player share an exclusive
    // midpoint: adjacent individual selections cannot duplicate footage or
    // accidentally include another kill. Collateral kills at the same tick
    // have identical bounds; the renderer merges their selected footage.
    for ts in own_ticks.values_mut() { ts.sort_unstable(); ts.dedup(); }
    for kill in &mut out {
        let tick = kill.id.tick;
        let ts = &own_ticks[&(kill.clip.steamid.clone(), kill.id.round)];
        let i = ts.binary_search(&tick).unwrap();
        let mid = |a: i64, b: i64| a + (b - a + 1) / 2;
        if let Some(bounds) = &mut kill.clip.single_bounds {
            if i > 0 { bounds.start = bounds.start.max(mid(ts[i - 1], tick)); }
            if let Some(&next) = ts.get(i + 1) {
                let cap = mid(tick, next);
                bounds.end = Some(bounds.end.map_or(cap, |t| t.min(cap)));
            }
        }
        kill.clip.set_single_padding(before, after);
    }
    out.sort_by(|a, b| (&a.clip.steamid, &a.id).cmp(&(&b.clip.steamid, &b.id)));
    out
}

/// Parsed demo: players, roster, clips, hits
pub fn from_raw(path: &str, raw: &Value, before: f64, after: f64) -> Parsed {
    let tr = TICKRATE;
    let roster: Vec<Member> = arr(&raw["players"])
        .iter()
        .map(|p| Member { id: sid(&p["steamid"]), name: p["name"].as_str().unwrap_or("").to_string(), team: int(&p["team_number"]), slot: int(&p["slot"]) as u32 })
        .collect();
    let slot_of: HashMap<&str, u32> = roster.iter().map(|p| (p.id.as_str(), p.slot)).collect();
    let name_of: HashMap<&str, &str> = roster.iter().map(|p| (p.id.as_str(), p.name.as_str())).collect();

    struct Group {
        id: String,
        name: String,
        round: u32,
        ticks: Vec<i64>,
        hs: u32,
        hs_ticks: Vec<i64>,
        victims: Vec<String>,
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut gidx: HashMap<(String, u32), usize> = HashMap::new();
    let mut players: Vec<Player> = Vec::new();
    for k in arr(&raw["events"]) {
        let id = sid(&k["attacker_steamid"]);
        if id.is_empty() || id == "0" || id == sid(&k["user_steamid"]) {
            continue;
        }
        let round = (int(&k["total_rounds_played"]) + 1) as u32;
        let name = k["attacker_name"].as_str().unwrap_or("").to_string();
        let i = *gidx.entry((id.clone(), round)).or_insert_with(|| {
            groups.push(Group { id: id.clone(), name: name.clone(), round, ticks: vec![], hs: 0, hs_ticks: vec![], victims: vec![] });
            groups.len() - 1
        });
        let g = &mut groups[i];
        let tick = int(&k["tick"]);
        g.ticks.push(tick);
        g.victims.push(sid(&k["user_steamid"]));
        if truthy(&k["headshot"]) {
            g.hs += 1;
            g.hs_ticks.push(tick);
        }
        match players.iter_mut().find(|p| p.id == id) {
            Some(p) => p.kills += 1,
            None => players.push(Player { id: id.clone(), name, kills: 1, slot: slot_of.get(id.as_str()).copied() }),
        }
    }

    let smart = !arr(&raw["rounds"]).is_empty();
    let mut clips: Vec<Clip> = if smart {
        build_moments(raw, before, after)
    } else {
        // old demo without round data: rounds with 2+ kills
        let mut v: Vec<Clip> = groups
            .iter()
            .filter(|g| g.ticks.len() >= 2)
            .map(|g| {
                let n = g.ticks.len() as u32;
                let mut kt = g.ticks.clone();
                kt.sort();
                Clip {
                    steamid: g.id.clone(),
                    name: g.name.clone(),
                    round: g.round,
                    kills: n,
                    hs: g.hs,
                    score: n * 15,
                    kind: if n >= 5 { "ace" } else { "multi" }.into(),
                    tags: vec![format!("{n}K")],
                    start: (kt[0] - (before * tr).round() as i64).max(0),
                    end: kt[kt.len() - 1] + (after * tr).round() as i64,
                    kill_ticks: kt,
                    raw_ticks: g.ticks.clone(),
                    victims: g.victims.clone(),
                    hs_ticks: g.hs_ticks.clone(),
                    ..Clip::default()
                }
            })
            .collect();
        v.sort_by_key(|c| c.start);
        v
    };
    let mut single_kills = build_single_kills(raw, before, after);
    if !smart {
        // Old demos without snapshots still expose category evidence from
        // eligible individual kills. Copy tags only onto represented kills,
        // never from unrelated/teamkill events or the player's other rounds.
        let represented = |k: &KillMoment, c: &Clip| {
            k.clip.steamid == c.steamid && k.id.round == c.round &&
            c.raw_ticks.iter().enumerate().any(|(i, &t)| t == k.id.tick &&
                c.victims.get(i).filter(|v| !v.is_empty() && *v != "0")
                    .is_none_or(|v| v == &k.id.victim))
        };
        for c in &mut clips {
            let category_tags: Vec<_> = CATEGORY_TAGS.into_iter().filter(|category|
                single_kills.iter().any(|k| represented(k, c) && k.clip.tags.iter().any(|t| t.as_str() == *category))
            ).collect();
            for tag in category_tags { add_category(&mut c.tags, tag); }
        }
        let extra: Vec<_> = single_kills.iter().filter(|k| has_category(&k.clip.tags) &&
            !clips.iter().any(|c| represented(k, c))).map(|k| {
                let mut c = k.clip.clone();
                c.kind = "skill".into();
                c.single_bounds = None;
                c
            }).collect();
        clips.extend(extra);
        clips.sort_by_key(|c| c.start);
    }
    // gun shots by player: weapon_fire is [tick, steamid, gun]; old caches have no third field
    let mut fires: HashMap<String, Vec<i64>> = HashMap::new();
    for f in arr(&raw["fires"]) {
        if f[2].as_i64().unwrap_or(1) != 0 {
            fires.entry(sid(&f[1])).or_default().push(int(&f[0]));
        }
    }
    let mut defuses: HashMap<String, Vec<DefuseSpan>> = HashMap::new();
    for span in arr(&raw["defuseSpans"]) {
        let id = sid(&span["id"]);
        let (start,end) = (int(&span["start"]),int(&span["end"]));
        if !id.is_empty() && id != "0" && start > 0 && end > start {
            defuses.entry(id).or_default().push(DefuseSpan {start,end});
        }
    }
    for spans in defuses.values_mut() {
        spans.sort_by_key(|s| (s.start,s.end));
        spans.dedup();
    }
    let aesthetics = frag_score::ScoreIndex::new(raw);
    for c in clips.iter_mut().chain(single_kills.iter_mut().map(|k| &mut k.clip)) {
        c.defuse_spans = Some(defuses.get(&c.steamid).cloned().unwrap_or_default());
        c.frag_score = aesthetics.score(c);
        let (lo, hi) = if let (Some(b), Some(id)) = (c.single_bounds, c.single_id()) {
            // The interval between consecutive selected kills can become part
            // of a combined clip. Keep shots inside the complete parsed
            // neighbour bounds until final render trimming.
            (b.start, b.end.unwrap_or(id.tick + 30 * 64))
        } else { (c.start, c.end) };
        c.shot_ticks = fires.get(&c.steamid).map(|v| v.iter().copied().filter(|t| (lo..=hi).contains(t)).collect()).unwrap_or_default();
        c.shot_ticks.sort();
        c.slot = slot_of.get(c.steamid.as_str()).copied();
        if c.name.is_empty() {
            c.name = name_of.get(c.steamid.as_str()).map(|s| s.to_string()).unwrap_or_default();
        }
    }

    // hits: damage within one tick (shotgun, wallbang) adds up into one number
    let mut hurts: Vec<Hurt> = Vec::new();
    let mut hidx: HashMap<(String, i64, String), usize> = HashMap::new();
    for h in arr(&raw["hurts"]) {
        let id = sid(&h["attacker_steamid"]);
        let victim = sid(&h["user_steamid"]);
        if id.is_empty() || id == "0" || id == victim {
            continue;
        }
        let tick = int(&h["tick"]);
        let head = h["hitgroup"] == 1 || h["hitgroup"] == "head";
        let dmg = int(&h["dmg_health"]);
        match hidx.get(&(id.clone(), tick, victim.clone())) {
            Some(&i) => {
                hurts[i].dmg += dmg;
                hurts[i].head |= head;
            }
            None => {
                hidx.insert((id.clone(), tick, victim.clone()), hurts.len());
                hurts.push(Hurt { steamid: id, victim, tick, dmg, head });
            }
        }
    }
    for h in &mut hurts {
        h.dmg = h.dmg.min(100);
    }

    players.sort_by(|a, b| b.kills.cmp(&a.kills));
    let fixed = raw.get("fixed").filter(|f| !f.is_null()).map(|f| Fixed {
        error: f["error"].as_str().map(str::to_string),
        crash: arr(&f["crash"]).iter().filter_map(|c| c.as_str().map(str::to_string)).collect(),
        text: match &f["text"] {
            Value::Null => None,
            Value::String(s) => Some(s.clone()),
            v => Some(v.to_string()),
        },
    });
    let defuse_badges = clips.iter().filter(|c| c.kill_ticks.is_empty()).cloned().collect();
    clips.retain(|c| !c.kill_ticks.is_empty());
    Parsed {
        path: path.to_string(),
        source_stamp: None,
        size: raw["size"].as_u64().unwrap_or(0),
        max_round: groups.iter().map(|g| g.round).max().unwrap_or(0).max(24),
        players,
        roster,
        clips,
        defuse_badges,
        single_kills,
        hurts,
        fixed,
    }
}

/// Parses a whole demo once per unchanged source and padding. Reopening an
/// already loaded demo reuses its parsed model; the actual parser is unchanged.
pub fn parse(path: &str, before: f64, after: f64) -> Result<Parsed, String> {
    cache::parse(path, before, after)
}

pub(crate) fn parse_defuse_refresh(path: &str) -> Result<Parsed, String> {
    cache::parse_readonly(path, 1.5, 2.0)
}

fn parse_uncached(path: &str, before: f64, after: f64) -> Result<Parsed, String> {
    let out = crate::node::run("parse.cjs", &[path])?;
    let raw: Value = serde_json::from_str(&out).map_err(|e| e.to_string())?;
    Ok(from_raw(path, &raw, before, after))
}

fn parse_uncached_readonly(path: &str, before: f64, after: f64) -> Result<Parsed, String> {
    // The R6 parser runtime recognises --read-only and never calls the
    // repair-in-place helper while importing an archive source.
    let invoke = crate::node::invocation("parse.cjs")?;
    // Fail closed before passing a user demo to any stale executable/script
    // pair that could silently ignore the read-only flag.
    if !std::fs::read_to_string(&invoke.script).is_ok_and(|s| s.contains("FRAGLIGHT_ARCHIVE_READ_ONLY_R6") && s.contains("FRAGLIGHT_DEFUSE_SPANS_R7")) {
        return Err(t!("The archive parser does not support read-only loading. Restore the complete portable version.").into());
    }
    let out = crate::node::run("parse.cjs", &[path, "--read-only"])?;
    let raw: Value = serde_json::from_str(&out).map_err(|e| e.to_string())?;
    if raw["readOnly"].as_bool() != Some(true) {
        return Err(t!("The archive parser does not support read-only loading. Restore the complete portable version.").into());
    }
    Ok(from_raw(path, &raw, before, after))
}

/// One result at a time for the UI's bounded, cancellable archive loading
/// sequence. A dossier is only reused here, never parsed eagerly for every demo.
#[derive(Debug, Clone)]
pub struct ArchiveLoaded {
    pub parsed: Parsed,
    pub stamp: DemoStamp,
    pub info: Option<Value>,
}

fn archive_source_stamp(path: &str) -> Result<DemoStamp, String> {
    // The archive stores extracted .dem files. Do not unpack or write files
    // next to an archive or into the game's replay directory during bulk load.
    if !crate::demofile::is_demo(path) || crate::demofile::is_packed(path) {
        return Err(t!("Only extracted .dem files can be loaded from the archive").into());
    }
    source_stamp(path).filter(|_| std::fs::File::open(path).is_ok())
        .ok_or_else(|| t!("The demo file is missing or unreadable").into())
}

pub fn load_archive_demo(path: &str) -> Result<ArchiveLoaded, String> {
    archive_source_stamp(path)?;
    let parsed = cache::parse_readonly(path, 1.5, 2.0)?;
    let stamp = parsed.source_stamp.clone()
        .ok_or_else(|| t!("The demo changed while it was being parsed; open it again").to_string())?;
    let info = cached_info(path);
    // Revalidate after the cache/dossier lookup, not just before parsing.
    if source_stamp(path).as_ref() != Some(&stamp) {
        return Err(t!("The demo changed while it was being parsed; open it again").into());
    }
    Ok(ArchiveLoaded { parsed, stamp, info })
}

/// Parse error in plain words: truncated data means a broken or partially downloaded file
pub fn error_text(path: &str, e: &str) -> String {
    let file = path.rsplit(['\\', '/']).next().unwrap_or(path);
    let l = e.to_lowercase();
    if ["malformed", "unexpected end", "eof", "truncat"].iter().any(|w| l.contains(w)) {
        t!("{file}: the demo file is damaged or not fully downloaded ({e}). Download it again.", file, e)
    } else {
        format!("{file}: {e}")
    }
}

impl Fixed {
    pub fn text(&self) -> String {
        if let Some(e) = &self.error {
            return t!("the demo is broken (FACEIT chicken) but couldn't be fixed: {e}. Close CS2 and open the demo again.", e);
        }
        let mut parts = Vec::new();
        if !self.crash.is_empty() {
            parts.push(if self.crash.iter().any(|c| c == "CChicken") {
                t!("a pet chicken on the first tick made CS2 crash on playdemo").to_string()
            } else {
                t!("{list} baseline on the first tick made CS2 crash on playdemo", list = self.crash.join(", "))
            });
        }
        if let Some(t) = &self.text {
            parts.push(t!("broken text in events: {t}", t));
        }
        t!("🐔 The demo was broken and has been fixed: {list}. Gameplay is unchanged.", list = parts.join("; "))
    }
}

// ---------- match dossier (scripts/info.cjs) ----------

/// Dossier version: older ones get recomputed
pub const INFO_V: u64 = 2;

fn info_file(path: &str) -> PathBuf {
    // case-insensitive FNV-1a of the path: the cache file name
    let mut h: u64 = 0xcbf29ce484222325;
    for b in path.to_lowercase().bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    crate::util::data_dir().join("info").join(format!("{h:016x}.json"))
}

#[derive(Serialize, Deserialize)]
struct CachedDossier {
    stamp: DemoStamp,
    value: Value,
}

fn dossier_file(stamp: &DemoStamp) -> PathBuf {
    info_file(&stamp.canonical.to_string_lossy())
}

const DOSSIER_STAMP: &str = "_fraglight_source_stamp";

fn stamp_dossier(value: &mut Value, stamp: &DemoStamp) {
    if let (Some(obj), Ok(v)) = (value.as_object_mut(), serde_json::to_value(stamp)) {
        obj.insert(DOSSIER_STAMP.into(), v);
    }
}

fn dossier_has_stamp(value: &Value, stamp: &DemoStamp) -> bool {
    value.get(DOSSIER_STAMP).cloned().and_then(|v| serde_json::from_value::<DemoStamp>(v).ok())
        .is_some_and(|s| s == *stamp)
}

fn read_dossier(stamp: &DemoStamp) -> Option<Value> {
    let raw = std::fs::read(dossier_file(stamp)).ok()?;
    let mut saved: CachedDossier = serde_json::from_slice(&raw).ok()?;
    if saved.stamp != *stamp { return None; }
    stamp_dossier(&mut saved.value, stamp);
    Some(saved.value)
}

/// The old path-only dossier was not evidence that the file stayed unchanged.
/// Recompute it once; subsequent reads validate the canonical source fingerprint.
pub fn cached_info(path: &str) -> Option<Value> {
    let stamp = source_stamp(path)?;
    let value = read_dossier(&stamp)?;
    (source_stamp(path).as_ref() == Some(&stamp)).then_some(value)
}

fn write_dossier(stamp: &DemoStamp, value: &Value) {
    let f = dossier_file(stamp);
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(json) = serde_json::to_vec(&CachedDossier { stamp: stamp.clone(), value: value.clone() }) {
        // Preserve the previous complete cache if a write fails or is interrupted.
        use std::{io::Write, sync::atomic::{AtomicU64, Ordering}};
        static TEMP_ID: AtomicU64 = AtomicU64::new(0);
        let tmp = f.with_extension(format!("{}.{}.tmp",std::process::id(),TEMP_ID.fetch_add(1,Ordering::Relaxed)));
        if let Ok(mut output) = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            let wrote = output.write_all(&json).is_ok();
            drop(output);
            if !wrote || std::fs::rename(&tmp, &f).is_err() { let _ = std::fs::remove_file(tmp); }
        }
    }
}

pub fn save_info(path: &str, v: &Value) {
    // The dossier UI updates an already parsed model. Don't label stale data
    // as a new version of a file which changed while that UI was open.
    if let Some(stamp) = source_stamp(path) {
        // A stale UI result may arrive even after the new version has been
        // parsed. Require the caller's original provenance, not just a fresh disk entry.
        if !dossier_has_stamp(v, &stamp) { return; }
        let lock = dossier_lock(&stamp.canonical);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        if source_stamp(path).as_ref() == Some(&stamp) {
            write_dossier(&stamp, v);
        }
    }
}

fn dossier_lock(canonical: &std::path::Path) -> std::sync::Arc<std::sync::Mutex<()>> {
    use std::sync::{Arc, Mutex, OnceLock, Weak};
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner());
    locks.retain(|_, v| v.strong_count() > 0);
    if let Some(lock) = locks.get(canonical).and_then(Weak::upgrade) { return lock; }
    let lock = Arc::new(Mutex::new(()));
    locks.insert(canonical.to_path_buf(), Arc::downgrade(&lock));
    lock
}

/// Dossier parsing is also single-flight per source via a lock and recheck;
/// a changed file during parsing is never returned or written as a fresh cache.
pub fn info(path: &str) -> Result<Value, String> {
    for _ in 0..4 {
        let Some(stamp) = source_stamp(path) else { return Err(t!("The demo file is missing or unreadable").into()) };
        let lock = dossier_lock(&stamp.canonical);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        if source_stamp(path).as_ref() != Some(&stamp) { continue; }
        if let Some(v) = read_dossier(&stamp).filter(|v| v["v"].as_u64() == Some(INFO_V)) {
            if source_stamp(path).as_ref() == Some(&stamp) { return Ok(v); }
            continue;
        }
        let out = {
            let _permit = cache::parser_permit();
            if source_stamp(path).as_ref() != Some(&stamp) { continue; }
            cache::note_info_parse();
            crate::node::run("info.cjs", &[path])
        };
        if source_stamp(path).as_ref() != Some(&stamp) { continue; }
        let mut v: Value = serde_json::from_str(&out?).map_err(|e| e.to_string())?;
        v["v"] = INFO_V.into();
        stamp_dossier(&mut v, &stamp);
        if source_stamp(path).as_ref() != Some(&stamp) { continue; }
        write_dossier(&stamp, &v);
        if source_stamp(path).as_ref() == Some(&stamp) { return Ok(v); }
    }
    Err(t!("The demo changed while it was being parsed; open it again").into())
}

/// Short dossier summary for the archive: map, source, duration, score
pub fn summary(i: &Value) -> crate::archive::Info {
    let teams = arr(&i["teams"]);
    crate::archive::Info {
        map: i["map"].as_str().unwrap_or("").into(),
        source: i["source"].as_str().unwrap_or("").into(),
        match_sec: i["matchSec"].as_f64().map(|s| s.round() as u64),
        score: if teams.len() >= 2 { format!("{}:{}", int(&teams[0]["score"]), int(&teams[1]["score"])) } else { String::new() },
    }
}

/// Exact logical individual kill IDs represented by a grouped highlight.
pub fn covered_single_ids(p: &Parsed, group: &Clip) -> Vec<KillId> {
    let ticks = if group.raw_ticks.is_empty() { &group.kill_ticks } else { &group.raw_ticks };
    let mut ids: Vec<_> = p.single_kills.iter().filter(|k| {
        k.clip.steamid == group.steamid && k.id.round == group.round &&
        ticks.iter().enumerate().any(|(i, &t)| t == k.id.tick && group.victims.get(i)
            .filter(|v| !v.is_empty() && *v != "0").is_none_or(|v| v == &k.id.victim))
    }).map(|k| k.id.clone()).collect();
    ids.sort();
    ids.dedup();
    ids
}

/// Existing Best button's rank rule, shared by one editor and all loaded
/// archive editors. The chosen POV remains a caller-specific decision.
pub fn best_rounds(p: &Parsed, player: &str) -> BTreeSet<u32> {
    p.clips.iter().filter(|c| c.steamid == player &&
        (c.kind == "ace" || c.kind == "clutch" || c.score >= 45))
        .map(|c| c.round).collect()
}

/// Moment count per player
pub fn clip_count(clips: &[Clip]) -> BTreeMap<String, u32> {
    let mut m = BTreeMap::new();
    for c in clips {
        *m.entry(c.steamid.clone()).or_insert(0) += 1;
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_bulk_rejects_missing_or_packed_sources_without_parser() {
        let dir=std::env::temp_dir().join(format!("fraglight_archive_missing_{}_{}",std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let missing=dir.join("missing.dem"); let packed=dir.join("unopened.dem.zst");
        assert!(load_archive_demo(&missing.to_string_lossy()).is_err());
        assert!(load_archive_demo(&packed.to_string_lossy()).is_err());
        assert!(!dir.exists());
    }

    #[test]
    fn parse_cache_dossier_provenance_cannot_be_relabelled() {
        let a = DemoStamp { canonical: PathBuf::from("fixture.dem"), size: 12,
            modified: std::time::UNIX_EPOCH, created: None };
        let b = DemoStamp { size: 13, ..a.clone() };
        let mut v = serde_json::json!({"v":INFO_V,"map":"de_test"});
        assert!(!dossier_has_stamp(&v,&a));
        stamp_dossier(&mut v,&a);
        assert!(dossier_has_stamp(&v,&a));
        assert!(!dossier_has_stamp(&v,&b));
        let raw = serde_json::to_vec(&CachedDossier{stamp:a.clone(),value:v.clone()}).unwrap();
        let envelope: CachedDossier = serde_json::from_slice(&raw).unwrap();
        assert_eq!(envelope.stamp,a);
        assert!(dossier_has_stamp(&envelope.value,&a));
    }

    #[test]
    fn group_coverage_matches_victims_round_and_player() {
        let single = |player: &str, round, tick, victim: &str| KillMoment {
            id: KillId { round, tick, victim: victim.into() },
            clip: Clip { steamid: player.into(), round, kind: "single".into(), ..Clip::default() },
            victim_name: victim.into(), weapon: "ak47".into(),
        };
        let p = Parsed { single_kills: vec![
            single("1", 3, 100, "2"), single("1", 3, 100, "3"),
            single("1", 3, 130, "4"), single("1", 4, 100, "2"), single("9", 3, 100, "2"),
        ], ..Parsed::default() };
        let mut group = Clip { steamid: "1".into(), round: 3, kind: "multi".into(),
            raw_ticks: vec![100,130], victims: vec!["2".into(),"4".into()], ..Clip::default() };
        let ids = covered_single_ids(&p,&group);
        assert_eq!(ids.iter().map(|k| k.victim.as_str()).collect::<Vec<_>>(),vec!["2","4"]);
        group.victims.clear(); // old groups without per-event victim data match the known tick
        assert_eq!(covered_single_ids(&p,&group).len(),3);
        group.raw_ticks.clear();
        assert!(covered_single_ids(&p,&group).is_empty());
    }

    #[test]
    fn individual_kills_include_regular_frags_and_respect_boundaries() {
        let event = |round: u32, tick: i64, victim: &str, team: i64, hs: bool| serde_json::json!({
            "attacker_steamid":"1","attacker_name":"Alice","attacker_team_num":2,
            "user_steamid":victim,"user_name":"Victim","user_team_num":team,
            "tick":tick,"total_rounds_played":round-1,"weapon":"weapon_ak47","headshot":hs
        });
        let last = event(2, 995, "3", 3, true);
        let raw = serde_json::json!({
            "players":[{"steamid":"1","name":"Alice","slot":4,"team_number":2}],
            "rounds":[{"round":1,"start":100,"players":[]},{"round":2,"start":500,"players":[]},{"round":null,"start":1000,"players":[]}],
            "respawns":[90,450],
            "events":[event(1,90,"9",3,false),event(1,104,"2",3,false),
                event(2,510,"2",3,false),event(2,530,"5",3,false),event(2,540,"4",2,false),
                last.clone(),last.clone(),event(2,995,"6",3,false)],
            "fires":[[100,"1",1],[104,"1",1],[510,"1",1],[530,"1",1]]
        });
        let p = from_raw("fixture.dem", &raw, 1.5, 2.0);
        let mine = &p.single_kills;
        assert_eq!(mine.len(), 5);
        assert!(p.clips.iter().all(|c| c.kind != "single"));
        assert!(!p.clips.iter().any(|c| c.round == 1)); // ordinary single remains absent from ranked highlights
        assert_eq!((mine[0].id.tick, mine[0].clip.start, mine[0].clip.kills), (104,100,1));
        assert_eq!(mine[0].clip.slot, Some(4));
        assert_eq!(mine[0].victim_name, "Victim");
        assert_eq!(mine[0].weapon, "ak47");
        assert_eq!(mine[1].clip.end, mine[2].clip.start); // no duplicate overlapping padding
        assert!(mine[2].clip.end < 540); // no later teamkill in padding
        assert_eq!(mine[4].clip.end,1001); // last snapshot, exclusive
        assert_eq!(mine[3].id.tick,mine[4].id.tick);
        assert_ne!(mine[3].id,mine[4].id);
        let mut c = mine[0].clip.clone();
        c.set_single_padding(0.0,30.0);
        assert_eq!(c.start,104);
        assert_eq!(c.end,450); // next round's respawn, not its later freeze end
        let serialized = serde_json::to_value(&c).unwrap();
        let restored: Clip = serde_json::from_value(serialized).unwrap();
        assert_eq!(restored.single_id(),Some(mine[0].id.clone()));
        assert_eq!(restored.single_bounds,c.single_bounds);
    }

    #[test]
    fn individual_kills_exclude_next_freeze_and_keep_named_bots_distinct() {
        let e = |tick, name| serde_json::json!({"attacker_steamid":"1", "user_steamid":"0", "user_name":name,
            "attacker_team_num":2,"user_team_num":3,"tick":tick,"total_rounds_played":0});
        let raw = serde_json::json!({
            "rounds":[{"round":1,"start":100},{"round":2,"start":300},{"round":null,"start":500}],
            "respawns":[80,250],"events":[e(120,"Bot A"),e(120,"Bot B"),e(260,"Bot C")]
        });
        let p = from_raw("bots.dem",&raw,1.5,2.0);
        assert_eq!(p.single_kills.len(),2);
        assert_ne!(p.single_kills[0].id,p.single_kills[1].id);
        assert!(p.single_kills.iter().all(|k| k.clip.end <= 250));
    }

    #[test]
    fn verified_categories_reach_solo_group_and_special_single_without_score_inflation() {
        let event = |round: u32, at: i64, attacker: &str, victim: &str, air: bool| serde_json::json!({
            "attacker_steamid": attacker, "attacker_name": attacker, "attacker_team_num": 2,
            "user_steamid": victim, "user_name": victim, "user_team_num": 3,
            "tick": at, "total_rounds_played": round-1, "weapon": "ak47",
            "attackerinair": air, "headshot": false
        });
        let mut a = event(1, 120, "1", "2", false);
        a["fraglight_highlight"] = serde_json::json!({"flick":true,"airborne":true,"oneShotOneKill":true});
        let mut b = event(1, 150, "1", "3", true);
        b["fraglight_highlight"] = serde_json::json!({"airborne":true});
        let mut c = event(2, 330, "4", "5", false);
        c["fraglight_highlight"] = serde_json::json!({"flick":true});
        let mut unknown = event(2, 350, "6", "7", false);
        // Unknown/serialized truthiness is not confirmed evidence.
        unknown["fraglight_highlight"] = serde_json::json!({"flick":"true","oneShotOneKill":1});
        let mut air = event(2, 390, "8", "9", true);
        air["fraglight_highlight"] = serde_json::json!({"airborne":true});
        let raw = serde_json::json!({
            "rounds":[{"round":1,"start":100},{"round":2,"start":300},{"round":null,"start":500}],
            "events":[a,b,c,unknown,air]
        });
        let p = from_raw("verified.dem",&raw,1.5,2.0);
        let mut baseline = raw.clone();
        for e in baseline["events"].as_array_mut().unwrap() {
            e.as_object_mut().unwrap().remove("fraglight_highlight");
        }
        let old = from_raw("baseline.dem",&baseline,1.5,2.0);
        let multi = p.clips.iter().find(|c| c.steamid == "1").unwrap();
        let same = old.clips.iter().find(|c| c.steamid == "1").unwrap();
        assert_eq!(multi.score, same.score); // no extra rank points
        for tag in CATEGORY_TAGS {
            assert_eq!(multi.tags.iter().filter(|t| t.as_str() == tag).count(),1);
        }
        let first = p.single_kills.iter().find(|k| k.id.tick == 120).unwrap();
        assert_eq!(first.clip.score,P_KILL); // shot-air tag alone doesn't add a score
        assert!(CATEGORY_TAGS.iter().all(|tag| first.clip.tags.iter().any(|t| t.as_str() == *tag)));
        let jumping = p.single_kills.iter().find(|k| k.id.tick == 150).unwrap();
        assert_eq!(jumping.clip.score,P_KILL+P_AIR);
        assert_eq!(jumping.clip.tags.iter().filter(|t| t.as_str()=="jumping").count(),1);
        let flick_single = p.clips.iter().find(|c| c.steamid=="4").unwrap();
        assert_eq!((flick_single.kind.as_str(), flick_single.kills),("skill",1));
        assert!(flick_single.score < SINGLE_MIN);
        assert!(flick_single.tags.iter().any(|t| t=="flick"));
        assert!(!old.clips.iter().any(|c| c.steamid=="4"));
        assert!(!p.clips.iter().any(|c| c.steamid=="6")); // no guessed category
        assert!(p.clips.iter().any(|c| c.steamid=="8" && c.tags.iter().any(|t| t=="jumping")));
    }

    #[test]
    fn verified_categories_work_for_missing_round_snapshots() {
        let raw = serde_json::json!({"events":[{
            "attacker_steamid":"1","user_steamid":"2","tick":75,"total_rounds_played":0,
            "fraglight_highlight":{"flick":true}
        }]});
        let p = from_raw("old-special.dem", &raw,1.5,2.0);
        assert_eq!(p.single_kills.len(),1);
        assert_eq!(p.clips.len(),1);
        assert_eq!(p.clips[0].kind,"skill");
        assert!(p.clips[0].tags.iter().any(|t| t=="flick"));
        assert_eq!(p.clips[0].score,P_KILL);
    }

    #[test]
    fn individual_kills_handle_bounded_missing_round_snapshot() {
        let raw = serde_json::json!({
            "rounds":[{"round":1,"start":100},{"round":3,"start":500},{"round":null,"start":700}],
            "respawns":[90,290,450],
            "events":[{"attacker_steamid":"1","user_steamid":"2","tick":310,"total_rounds_played":1}]
        });
        let p = from_raw("partial.dem",&raw,1.5,2.0);
        assert_eq!(p.single_kills.len(),1);
        assert_eq!(p.single_kills[0].id.round,2);
        assert_eq!(p.single_kills[0].clip.start,290);
        assert!(p.single_kills[0].clip.end <= 450);
    }

    #[test]
    fn confirmed_defuse_is_context_not_a_clip_anchor_and_remains_pov_specific() {
        let raw=serde_json::json!({
            "players":[{"steamid":"1","name":"me","slot":4,"team_number":3},{"steamid":"2","slot":2,"team_number":2}],
            "rounds":[{"round":1,"start":500,"players":[{"id":"1","team":3,"score":0},{"id":"2","team":2,"score":0},{"id":"3","team":2,"score":0},{"id":"4","team":2,"score":0}]},
                      {"round":null,"start":3000,"players":[{"id":"1","team":3,"score":1}]}],
            "events":[{"attacker_steamid":"1","user_steamid":"2","attacker_team_num":3,"user_team_num":2,"tick":1000,"total_rounds_played":0},
                      {"attacker_steamid":"1","user_steamid":"3","attacker_team_num":3,"user_team_num":2,"tick":1100,"total_rounds_played":0}],
            "defuses":[{"id":"1","tick":2400}],"defuseSpans":[{"id":"1","start":1760,"end":2400},{"id":"2","start":700,"end":800}]
        });
        let p=from_raw("fixture.dem",&raw,1.5,2.0);
        let c=p.clips.iter().find(|c|c.steamid=="1").unwrap();
        assert!(c.start <= 904);
        assert_eq!(c.end,1228);
        assert_eq!(c.kill_ticks,vec![1000,1100]);
        assert_eq!(c.defuse_spans,Some(vec![DefuseSpan{start:1760,end:2400}]));
        assert!(p.single_kills.iter().all(|k|k.clip.defuse_spans==c.defuse_spans));
        let encoded=serde_json::to_value(c).unwrap();
        assert_eq!(serde_json::from_value::<Clip>(encoded).unwrap().defuse_spans,c.defuse_spans);
    }

    #[test]
    fn ninja_defuse_without_frags_is_badge_only_not_recordable() {
        let raw=serde_json::json!({
            "players":[{"steamid":"1","name":"me","slot":4,"team_number":3},{"steamid":"2","slot":2,"team_number":2}],
            "rounds":[{"round":1,"start":500,"players":[{"id":"1","team":3,"score":0},{"id":"2","team":2,"score":0},{"id":"3","team":3,"score":0}]},
                      {"round":null,"start":3000,"players":[{"id":"1","team":3,"score":1},{"id":"2","team":2,"score":0}]}],
            "events":[{"attacker_steamid":"2","user_steamid":"3","attacker_team_num":2,"user_team_num":3,"tick":1000,"total_rounds_played":0}],
            "defuses":[{"id":"1","tick":2400}],"defuseSpans":[{"id":"1","start":1760,"end":2400}]
        });
        let p=from_raw("fixture.dem",&raw,1.5,2.0);
        assert!(p.clips.iter().all(|c| !c.kill_ticks.is_empty()));
        assert!(p.defuse_badges.iter().any(|c| c.steamid=="1" && c.tags.iter().any(|t| t=="ninja defuse")));
    }

    #[test]
    fn individual_kills_work_without_round_snapshots() {
        let raw = serde_json::json!({"events":[{"attacker_steamid":"1","user_steamid":"2","tick":75,"total_rounds_played":0}]});
        let p = from_raw("old.dem", &raw,1.5,2.0);
        assert!(p.clips.is_empty());
        assert_eq!(p.single_kills.len(),1);
        assert_eq!(p.single_kills[0].clip.start,0);
        assert_eq!(p.single_kills[0].clip.end,203);
    }

    /// Check against reference clips on a real demo: CF_TEST_RAW is parse.cjs output, CF_TEST_JS the expected clips
    #[test]
    fn matches_js() {
        let (Ok(raw), Ok(js)) = (std::env::var("CF_TEST_RAW"), std::env::var("CF_TEST_JS")) else { return };
        let raw: Value = serde_json::from_slice(&std::fs::read(raw).unwrap()).unwrap();
        let js: Value = serde_json::from_slice(&std::fs::read(js).unwrap()).unwrap();
        let p = from_raw("t.dem", &raw, 1.5, 2.0);
        let jc = js["clips"].as_array().unwrap();
        assert_eq!(p.clips.len(), jc.len(), "clip count");
        for (c, j) in p.clips.iter().zip(jc) {
            let tags: Vec<String> = j["tags"].as_array().unwrap().iter().map(|t| norm_tag(t.as_str().unwrap())).collect();
            assert_eq!((c.round, c.steamid.as_str(), c.score as i64, c.kind.as_str(), c.start, c.end), (int(&j["round"]) as u32, j["steamid"].as_str().unwrap(), int(&j["score"]), j["kind"].as_str().unwrap(), int(&j["start"]), int(&j["end"])));
            assert_eq!(c.tags, tags, "tags of round {}", c.round);
            assert_eq!(c.ends_round, truthy(&j["endsRound"]));
            assert_eq!(c.respawn, j["respawn"].as_i64());
            assert_eq!(c.clutch as i64, int(&j["clutch"]));
        }
        assert_eq!(p.max_round as i64, int(&js["maxRound"]));
        assert_eq!(p.hurts.len(), js["hurts"].as_array().unwrap().len());
        let jp: Vec<&str> = js["players"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap()).collect();
        assert_eq!(p.players.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), jp);
    }
}

// Render job from the picked moments and clip settings: clips with trimming and cut gaps, damage,
// victim POV replays, post-round reaction, voice chat, skins. Then the system check,
// HLAE/ffmpeg/ReShade and rec::render.
//
// "FragLight HUD" and key frames are drawn by hud.rs; the spawn fly-around ("post-round reaction") is an
// HLAE camera path built from the player's position (cine.cjs). Clips can come from several demos (a reel,
// reel.rs), each with its own player, roster and skins, all recorded in one CS2 session. The only music so far is the Pixel world tracks (rec/pixel.rs).
use crate::clip::{ClipSettings, dead_time};
use crate::demo::{Clip, Hurt, Member, Parsed};
use crate::rec::host::Sink;
use crate::skincat::Choice;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

const TICK: f64 = 64.0;
const STEAM64_BASE: u64 = 76561197960265728;
const TAIL_DELAY: i64 = 64;
/// a camera path point roughly every 0.1 s; HLAE smooths the curve in between
const STEP: f64 = 6.0;

/// Demo and player whose moments go into the render
#[derive(Clone, Default)]
pub struct Source {
    pub demo: String,
    /// Original parser fingerprints carried through the reel; empty for older saved data.
    pub source_stamps: Vec<crate::demo::DemoStamp>,
    pub player: String,
    /// player slot in the demo (1..=10)
    pub slot: u32,
    pub roster: Vec<Member>,
    pub hurts: Vec<Hurt>,
    /// picked moments, by round
    pub clips: Vec<Clip>,
    pub skins: Choice,
}

impl Source {
    pub fn of(p: &Parsed, player: &str, rounds: &BTreeSet<u32>, skins: Choice) -> Result<Source, String> {
        Self::of_clips(p, player, p.clips.iter().filter(|c| c.steamid == player && rounds.contains(&c.round)).cloned().collect(), skins)
    }

    /// The manual picker passes its actual selected clips, not just round IDs.
    pub fn of_clips(p: &Parsed, player: &str, clips: Vec<Clip>, skins: Choice) -> Result<Source, String> {
        let slot = p.players.iter().find(|x| x.id == player).and_then(|x| x.slot).filter(|s| (1..=10).contains(s));
        let Some(slot) = slot else {
            return Err(t!("Couldn't find the player's slot in the demo - try another demo").into());
        };
        Ok(Source {
            demo: p.path.clone(),
            source_stamps: p.source_stamp.iter().cloned().collect(),
            player: player.to_string(),
            slot,
            roster: p.roster.clone(),
            hurts: p.hurts.clone(),
            clips: normalize_selected_clips(player, clips),
            skins,
        })
    }

    /// Reel moments from other demos: one source per "demo + player" pair, in the order they were added
    pub fn from_reel(list: &[crate::reel::Entry]) -> Vec<Source> {
        let mut out: Vec<Source> = Vec::new();
        for e in list {
            let sid = &e.clip.steamid;
            if let Some(s) = out.iter_mut().find(|s| s.demo == e.demo && &s.player == sid) {
                s.clips.push(e.clip.clone());
                if let Some(stamp) = &e.source_stamp {
                    if !s.source_stamps.contains(stamp) { s.source_stamps.push(stamp.clone()); }
                }
                s.hurts.extend(e.hurts.iter().cloned());
                continue;
            }
            out.push(Source {
                demo: e.demo.clone(),
                source_stamps: e.source_stamp.iter().cloned().collect(),
                player: sid.clone(),
                slot: e.slot,
                roster: e.roster.clone(),
                hurts: e.hurts.clone(),
                clips: vec![e.clip.clone()],
                skins: crate::skincat::choice(&e.demo, sid),
            });
        }
        for s in &mut out {
            s.clips.sort_by_key(|c| c.round);
            s.clips = normalize_selected_clips(&s.player, std::mem::take(&mut s.clips));
        }
        out
    }

    /// Voice chat mask (voicePayload): (indices, indicesHigh)
    fn voice(&self, mode: &str) -> (i64, i64) {
        let me = self.roster.iter().find(|m| m.id == self.player).map(|m| m.team);
        let mask = |team: bool| self.roster.iter().filter(|m| m.slot > 0 && (Some(m.team) == me) == team).fold(0i64, |a, m| a | (1 << (m.slot - 1)));
        match mode {
            "team" => (mask(true), 0),
            "enemy" => (mask(false), 0),
            "all" => (-1, -1),
            _ => (0, 0),
        }
    }
}

/// Avoid recording the same kill twice if a reel contains both a grouped
/// highlight and individual choices. At a shared tick (collateral) selecting
/// two victims still records just one physical clip, with both victim IDs.
pub fn normalize_selected_clips(player: &str, clips: Vec<Clip>) -> Vec<Clip> {
    normalize_picks(player, clips, None)
}

/// The effective set after recording padding is known. A grouped clip can
/// physically contain a nearby individual kill even if it wasn't in its
/// original highlight list; don't record that kill twice.
pub fn normalize_selected_clips_for_render(player: &str, mut clips: Vec<Clip>, cs: &ClipSettings) -> Vec<Clip> {
    for c in &mut clips { apply_recording_padding(c, cs); }
    clips.retain(|c| !(c.defuse_spans.is_some() && c.kill_ticks.is_empty() && c.raw_ticks.is_empty()));
    let mut selected = normalize_picks(player, clips, Some(cs.cut_gaps));
    if cs.combine_individual_frags {
        selected = combine_consecutive_individuals(selected);
    }
    // When combining, retain the original neighbouring-boundary shot metadata
    // until the final combined span is known (including the selected gap).
    for c in &mut selected {
        trim_defuse_edges(c);
        if c.kind == "single" {
            let (lo, hi) = (c.start, c.end);
            c.shot_ticks.retain(|t| (lo..hi).contains(t));
        }
    }
    selected
}

fn combine_consecutive_individuals(clips: Vec<Clip>) -> Vec<Clip> {
    let mut out: Vec<Clip> = Vec::new();
    for mut c in clips {
        let join = out.last().is_some_and(|prev| {
            prev.kind == "single" && c.kind == "single" && prev.steamid == c.steamid && prev.round == c.round
                && prev.single_bounds.zip(c.single_bounds).is_some_and(|(a,b)| a.end == Some(b.start))
                && prev.kill_ticks.last().zip(c.kill_ticks.first()).is_some_and(|(a,b)| a < b)
        });
        if !join { out.push(c); continue; }
        let prev = out.last_mut().unwrap();
        // Neighbor midpoint bounds meet only if there is no intervening
        // unselected own kill/teamkill. Never bridge missing/legacy bounds.
        let lower = prev.single_bounds.unwrap().start;
        let upper = c.single_bounds.unwrap().end;
        prev.single_bounds = Some(crate::demo::SingleBounds { start: lower, end: upper });
        prev.end = prev.end.max(c.end);
        prev.kill_ticks.append(&mut c.kill_ticks);
        prev.kill_ticks.sort_unstable(); prev.kill_ticks.dedup();
        prev.raw_ticks.append(&mut c.raw_ticks);
        prev.victims.append(&mut c.victims);
        prev.hs_ticks.append(&mut c.hs_ticks);
        prev.hs_ticks.sort_unstable(); prev.hs_ticks.dedup();
        prev.shot_ticks.append(&mut c.shot_ticks);
        prev.shot_ticks.sort_unstable(); prev.shot_ticks.dedup();
        prev.kills += c.kills;
        prev.hs += c.hs;
        prev.score = prev.score.saturating_add(c.score);
        prev.frag_score = None; // composite has no newly measured score
        for tag in c.tags { if !prev.tags.contains(&tag) { prev.tags.push(tag); } }
        prev.ends_round |= c.ends_round;
        if let Some(spans) = c.defuse_spans {
            let mine = prev.defuse_spans.get_or_insert_with(Vec::new);
            mine.extend(spans);
            mine.sort_by_key(|s| (s.start,s.end));
            mine.dedup();
        }
        prev.respawn = None;
    }
    out
}

fn apply_recording_padding(c: &mut Clip, cs: &ClipSettings) {
    if c.kind == "single" {
        let (before, after) = if cs.trim { (cs.pad.before, cs.pad.after) } else { (4.5, 5.0) };
        c.set_single_padding(before, after);
    } else if cs.trim {
        c.start = (c.start + ((1.5 - cs.pad.before) * TICK).round() as i64).max(0);
        c.end += ((cs.pad.after - 2.0) * TICK).round() as i64;
    } else {
        c.start = (c.start - 192).max(0);
        c.end += 192;
    }
}

fn group_matches_id(g: &Clip, id: &crate::demo::KillId, cover_spans: Option<bool>) -> bool {
    // IDs include the round; physical coverage is on the demo's absolute
    // timeline. Long padding can reach another round, but a removed cut-gaps
    // segment covers nothing.
    (g.round == id.round && (g.kill_ticks.contains(&id.tick) || g.raw_ticks.contains(&id.tick)))
        || cover_spans.is_some_and(|cut| {
            split_parts(g, 0, cut).iter().any(|part| (part.c.start..part.c.end).contains(&id.tick))
        })
}

/// Effective physical group coverage for the same demo/player. UI logical
/// checkbox membership should use demo::covered_single_ids instead.
pub fn group_covers_kill(group: &Clip, id: &crate::demo::KillId, cs: &ClipSettings) -> bool {
    if group.kind == "single" { return false; }
    let mut group = group.clone();
    apply_recording_padding(&mut group, cs);
    group_matches_id(&group, id, Some(cs.cut_gaps))
}

fn normalize_picks(player: &str, clips: Vec<Clip>, cover_spans: Option<bool>) -> Vec<Clip> {
    let mut grouped = Vec::new();
    let mut singles = Vec::new();
    for c in clips.into_iter().filter(|c| c.steamid == player) {
        if c.kind == "single" { singles.push(c); } else { grouped.push(c); }
    }
    if singles.is_empty() { return grouped; }
    singles.sort_by_key(|c| c.single_id());
    let mut seen: BTreeSet<crate::demo::KillId> = BTreeSet::new();
    let mut manual: Vec<Clip> = Vec::new();
    for mut c in singles {
        let ids: Vec<_> = c.single_ids().into_iter().filter(|id| {
            !grouped.iter().any(|g| group_matches_id(g, id, cover_spans))
                && seen.insert((*id).clone())
        }).collect();
        let Some(id) = ids.first() else { continue };
        c.raw_ticks = ids.iter().map(|k| k.tick).collect();
        c.kill_ticks = c.raw_ticks.clone();
        c.kill_ticks.sort_unstable();
        c.kill_ticks.dedup();
        c.victims = ids.iter().map(|k| k.victim.clone()).collect();
        c.kills = ids.len() as u32;
        c.hs = c.hs.min(c.kills);
        if let Some(prev) = manual.last_mut().filter(|p| p.round == c.round && p.kill_ticks.first() == Some(&id.tick)) {
            // Every KillId here is new, even when the incoming clip is already
            // a merged collateral loaded from a saved reel.
            prev.victims.append(&mut c.victims);
            prev.raw_ticks.append(&mut c.raw_ticks);
            prev.kills += c.kills;
            prev.frag_score = None; // combined collateral is not a new measured score
            prev.hs += c.hs;
            prev.hs_ticks.append(&mut c.hs_ticks);
            prev.hs_ticks.sort_unstable();
            prev.hs_ticks.dedup();
            prev.ends_round |= c.ends_round;
            prev.shot_ticks.append(&mut c.shot_ticks);
            prev.shot_ticks.sort_unstable();
            prev.shot_ticks.dedup();
            continue;
        }
        manual.push(c);
    }
    grouped.extend(manual);
    grouped.sort_by_key(|c| (c.round, c.start));
    grouped
}

/// Identity of one logical basket item, independent of padding or clip times.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ClipOrderKey {
    pub demo: String,
    pub pov: String,
    pub round: u32,
    pub events: Vec<(i64, String)>,
}

impl ClipOrderKey {
    pub fn new(path: &str, stamp: Option<&crate::demo::DemoStamp>, c: &Clip) -> Self {
        let path = stamp.map(|s| s.canonical.to_string_lossy().into_owned()).unwrap_or_else(|| path.into());
        let path = path.replace('\\', "/");
        let path = if let Some(unc) = path.strip_prefix("//?/UNC/").or_else(||path.strip_prefix("//?/unc/")) {
            format!("//{unc}")
        } else { path.strip_prefix("//?/").unwrap_or(&path).to_string() };
        // The application is Windows-only; aliases and case differences in a
        // persisted reel should not create multiple order identities.
        let demo = path.to_lowercase();
        let ticks = if c.raw_ticks.is_empty() { &c.kill_ticks } else { &c.raw_ticks };
        let mut events: Vec<_> = ticks.iter().enumerate().map(|(i,&t)|
            (t, c.victims.get(i).cloned().unwrap_or_default())).collect();
        events.sort_unstable(); events.dedup();
        Self { demo, pov:c.steamid.clone(), round:c.round, events }
    }
    /// Exact match first, then inherit the order of the earliest represented
    /// impact if a settings change combines/splits individual frags.
    pub fn rank(&self, order: &[Self]) -> usize {
        if let Some(i)=order.iter().position(|k|k==self) {return i;}
        order.iter().position(|k| k.demo==self.demo && k.pov==self.pov && k.round==self.round &&
            self.events.iter().any(|(t,v)|k.events.iter().any(|(u,w)| t==u && (v==w || v.is_empty() || w.is_empty()))))
            .unwrap_or(usize::MAX)
    }
}

/// Duration of a normalized basket clip before optional camera/replay effects.
/// The recording planner uses these exact same split intervals (including R7
/// defuse cuts and enabled long-gap removal).
pub fn basket_duration_seconds(c:&Clip, settings:&ClipSettings)->f64 {
    split_parts(c,0,settings.cut_gaps).iter()
        .map(|p| p.c.end.saturating_sub(p.c.start).max(0) as f64 / TICK).sum()
}

#[derive(Clone)]
pub struct Input {
    /// the first one is usually the open demo, then the other demos of the reel
    pub sources: Vec<Source>,
    /// User basket order across demos/POVs. Empty preserves historical chronology.
    pub clip_order: Vec<ClipOrderKey>,
    pub clip: ClipSettings,
    pub hlae: String,
    pub cs2: String,
    pub out: String,
    pub start_key: String,
    /// working hardware encoder, if one was found
    pub gpu: Option<String>,
}

/// A piece of a moment: copy of the clip with fields for render.rs
#[derive(Clone)]
struct Part {
    c: Clip,
    group: Option<u32>,
    part: usize,
    parts: usize,
}

/// Remove dead defuse footage before the first or after the last selected kill.
fn trim_defuse_edges(c: &mut Clip) {
    let Some(spans) = &c.defuse_spans else { return };
    let Some(first) = c.kill_ticks.iter().chain(&c.raw_ticks).copied().min() else { return };
    let last = c.kill_ticks.iter().chain(&c.raw_ticks).copied().max().unwrap_or(first);
    for span in spans {
        if span.end <= first && span.end > c.start {
            c.start = c.start.max(span.end);
        }
        if span.start > last && span.start < c.end {
            c.end = c.end.min(span.start);
        }
    }
}

/// A selected frag always retains a small impact window even when a delayed
/// projectile or inconsistent demo reports it during a defuse attempt.
fn defuse_cuts(c: &Clip) -> Vec<(i64,i64)> {
    let mut cuts = Vec::new();
    let mut kills = c.kill_ticks.clone();
    kills.extend(&c.raw_ticks);
    kills.sort_unstable();
    kills.dedup();
    for span in c.defuse_spans.iter().flatten() {
        let mut start = span.start.max(c.start);
        let end = span.end.min(c.end);
        if end <= start { continue; }
        for &kill in &kills {
            if kill < span.start || kill >= span.end { continue; }
            let keep_start = kill.saturating_sub(16);
            let keep_end = kill.saturating_add(17);
            if start < keep_start.min(end) { cuts.push((start,keep_start.min(end))); }
            start = start.max(keep_end);
            if start >= end { break; }
        }
        if start < end { cuts.push((start,end)); }
    }
    cuts
}

/// Both ordinary distant-kill dead time (if enabled) and confirmed defuse
/// intervals are removed at the source. Split pieces share their output group.
fn split_parts(c: &Clip, group: u32, cut_gaps: bool) -> Vec<Part> {
    let mut c = c.clone();
    trim_defuse_edges(&mut c);
    let raw = if c.raw_ticks.is_empty() { &c.kill_ticks } else { &c.raw_ticks };
    let mut pairs: Vec<(i64, Option<String>)> = raw.iter().enumerate().map(|(j, t)| (*t, c.victims.get(j).cloned())).collect();
    pairs.sort_by_key(|p| p.0);
    let mut cuts = defuse_cuts(&c);
    if cut_gaps {
        cuts.extend(pairs.windows(2).filter_map(|p| dead_time(p[0].0, p[1].0)));
    }
    cuts = cuts.into_iter().map(|(a,b)| (a.max(c.start),b.min(c.end)))
        .filter(|(a,b)| a < b).collect();
    cuts.sort_unstable();
    let mut merged: Vec<(i64,i64)> = Vec::new();
    for (a,b) in cuts {
        if let Some(last) = merged.last_mut().filter(|last| a <= last.1) { last.1 = last.1.max(b); }
        else { merged.push((a,b)); }
    }
    if merged.is_empty() {
        return vec![Part { c, group: None, part: 0, parts: 1 }];
    }
    let mut bounds = Vec::new();
    let mut s = c.start;
    for (from, to) in merged {
        if s < from { bounds.push((s, from)); }
        s = to;
    }
    if s < c.end { bounds.push((s, c.end)); }
    // Preserve action fragments between two defuse attempts even if they have
    // no selected kill; they're part of the original multi-kill moment.
    let n = bounds.len();
    bounds.into_iter().enumerate().map(|(part, (start,end))| {
        let mine: Vec<&(i64, Option<String>)> = pairs.iter().filter(|p| (start..end).contains(&p.0)).collect();
        let mut k = c.clone();
        k.start = start;
        k.end = end;
        k.kills = mine.len() as u32;
        k.kill_ticks = mine.iter().map(|p| p.0).collect();
        k.raw_ticks = k.kill_ticks.clone();
        k.victims = mine.iter().map(|p| p.1.clone().unwrap_or_default()).collect();
        k.hs_ticks = c.hs_ticks.iter().copied().filter(|t| (start..end).contains(t)).collect();
        k.shot_ticks = c.shot_ticks.iter().copied().filter(|t| (start..end).contains(t)).collect();
        Part { c:k, group:(n>1).then_some(group), part, parts:n }
    }).collect()
}

#[cfg(test)]
fn split_gaps(c: &Clip, group: u32) -> Vec<Part> { split_parts(c, group, true) }

/// Optional camera leads cannot expand back into an excluded defuse span.
fn defuse_lead_floor(c: &Clip) -> i64 {
    c.defuse_spans.iter().flatten().filter(|s| s.start <= c.start)
        .map(|s| s.end.min(c.start)).max().unwrap_or(0)
}

fn overlaps_defuse(c: &Clip, start: i64, end: i64) -> bool {
    c.defuse_spans.iter().flatten().any(|s| s.start < end && s.end > start)
}

// Right after a match people quit, and the clip would end with the player's body standing there without them
fn cut_at_leaving(c: &mut Value, over: Option<u32>, left: Option<u32>) {
    let end = c["end"].as_i64().unwrap_or(0);
    if let Some(over) = over.filter(|&o| (o as i64) < end) {
        c["over"] = json!(over);
        if let Some(l) = left.map(|l| l as i64 - 8).filter(|&l| l < end) {
            c["end"] = json!(l.max(over as i64 + 8).min(end));
        }
    }
}

fn account_id(steamid: &str) -> u64 {
    steamid.parse::<u64>().map_or(0, |v| v.saturating_sub(STEAM64_BASE))
}

/// Edit pack: every finished video starts with a camera flight, so its first clip starts early enough for one before
/// the first kill. The path itself is made in start(), "start" is where the clip goes back to when there's none.
fn room_for_flights(clips: &mut [Value], src: &[usize], merged: bool) {
    use crate::flyin::{CALM, LEAST, TICKS};
    for i in 0..clips.len() {
        let same = i > 0 && !clips[i]["group"].is_null() && clips[i]["group"] == clips[i - 1]["group"];
        if i > 0 && (merged || same) {
            continue;
        }
        let Some(kill) = clips[i]["killTicks"].as_array().and_then(|k| k.iter().filter_map(Value::as_i64).min()) else { continue };
        let start = clips[i]["start"].as_i64().unwrap_or(0);
        // the recording of the clip before it has to be over by then
        let free = if i > 0 && src[i] == src[i - 1] { clips[i - 1]["end"].as_i64().unwrap_or(0) + 192 } else { 256 };
        // A single kill's camera lead-in cannot widen into another kill or
        // before the round's playable start.
        let free = free.max(clips[i]["singleBoundStart"].as_i64().unwrap_or(0))
            .max(clips[i]["defuseLeadFloor"].as_i64().unwrap_or(0));
        let from = start.min((kill - CALM - TICKS).max(free));
        let to = (from + TICKS).min(kill - CALM);
        if to - from >= LEAST {
            clips[i]["start"] = json!(from);
            clips[i]["flyReq"] = json!({ "to": to, "start": start });
        }
    }
}

    /// Job clips as render::Clip JSON plus the source index of each
fn clips(inp: &Input) -> Result<(Vec<Value>, Vec<usize>), String> {
    let cs = &inp.clip;
    let multi = inp.sources.iter().map(|s| s.demo.as_str()).collect::<BTreeSet<_>>().len() > 1;
    let mut out = Vec::new();
    let mut src = Vec::new();
    let mut ranks = Vec::new();
    let mut gi = 0u32;
    for (si, so) in inp.sources.iter().enumerate() {
        let slot_of = |id: &str| so.roster.iter().find(|m| m.id == id).map(|m| m.slot);
        let vo = so.voice(&cs.voice);
        for c in normalize_selected_clips_for_render(&so.player, so.clips.clone(), cs) {
            let rank=ClipOrderKey::new(&so.demo,so.source_stamps.first(),&c).rank(&inp.clip_order);
            let parts = split_parts(&c, gi, cs.cut_gaps);
            gi += 1;
            for pt in parts {
                let c = &pt.c;
                let hits: Vec<Value> = so
                    .hurts
                    .iter()
                    .filter(|h| h.steamid == c.steamid && c.victims.contains(&h.victim) && h.tick >= c.start && h.tick <= c.end)
                    .map(|h| json!({ "tick": h.tick, "dmg": h.dmg, "head": h.head }))
                    .collect();
                let mut j = json!({
                    "accountId": account_id(&c.steamid),
                    "name": c.name,
                    "round": c.round,
                    "start": c.start,
                    "end": c.end,
                    "slot": so.slot,
                    "killTicks": c.kill_ticks,
                    "hits": hits,
                    "hsTicks": c.hs_ticks,
                    "shotTicks": c.shot_ticks,
                    "endsRound": c.ends_round && pt.part + 1 == pt.parts,
                    "defuseLeadFloor": defuse_lead_floor(c),
                });
                // Carry the original source identity through skinned temporary
                // demos and independently reordered pieces. The recorder can
                // register a true frame only from its own verified raw take.
                if let Some(stamp)=so.source_stamps.first().filter(|first|so.source_stamps.iter().all(|s|s==*first)) {
                    if c.steamid==so.player && (1..=10).contains(&so.slot) {
                        let ticks:BTreeSet<_>=c.kill_ticks.iter().chain(&c.raw_ticks).copied()
                            .filter(|t|*t>=c.start && *t<c.end && *t>0).collect();
                        let entry=crate::reel::Entry {demo:so.demo.clone(),
                            source_stamp:Some(stamp.clone()),slot:so.slot,clip:c.clone(),..Default::default()};
                        let requests:Vec<_>=ticks.into_iter()
                            .filter_map(|tick|crate::thumbnail::request_for_tick(&entry,cs,tick)).collect();
                        if !requests.is_empty() {j["thumbRequests"]=json!(requests);}
                    }
                }
                if let Some(bounds) = c.single_bounds {
                    j["singleBoundStart"] = json!(bounds.start);
                }
                if let Some(g) = pt.group {
                    j["group"] = json!(g);
                }
                if multi {
                    j["demo"] = json!(so.demo);
                    j["voice"] = json!([vo.0, vo.1]);
                }
            // "Post-round reaction": after the clip and replays comes the next round's spawn (last piece only)
                if cs.fx.voice_tail && cs.voice != "none" && c.ends_round && pt.part + 1 == pt.parts {
                    if let Some(r) = c.respawn {
                        let from = r + TAIL_DELAY;
                        let mut to = from + cs.tail_secs as i64 * 64;
                        if let Some(n) = c.next_start {
                            to = to.min(n - 8);
                        }
                        if to - from >= 64 {
                            j["tail"] = json!({ "from": from, "to": to });
                        }
                    }
                }
                // edit pack: the moment's last kill once more from a third-person camera (the shot is picked in start())
                if cs.fx.edit_fx && cs.fx.edit_side && pt.part + 1 == pt.parts {
                    let raw = if c.raw_ticks.is_empty() { &c.kill_ticks } else { &c.raw_ticks };
                    if let Some((k, &kill)) = raw.iter().enumerate().max_by_key(|p| *p.1) {
                        if let Some(v) = c.victims.get(k).filter(|v| !v.is_empty()) {
                            let (from,to) = (kill - crate::cinecam::BEFORE,kill + crate::cinecam::AFTER);
                            // The optional wide replay must not reintroduce a removed defuse.
                            if !overlaps_defuse(c,from-64,to) {
                                j["insertReq"] = json!({ "kill": kill, "victim": v });
                            }
                        }
                    }
                }
                // replay through each victim's eyes
                if cs.fx.cam_victim {
                    if let Some(&kill) = c.kill_ticks.last() {
                        let raw = if c.raw_ticks.is_empty() { &c.kill_ticks } else { &c.raw_ticks };
                        let mut order: Vec<(i64, Option<&String>)> = raw.iter().enumerate().map(|(k, t)| (*t, c.victims.get(k))).collect();
                        order.sort_by_key(|o| o.0);
                        let victims: Vec<Value> = order.iter().filter_map(|(t, v)| {
                            let from = (*t - crate::rec::render::REPLAY_LEAD as i64).max(c.start);
                            // The victim may switch to the new POV after death;
                            // omit a replay that would enter a removed defuse.
                            if overlaps_defuse(c,from,*t+48) { return None; }
                            Some(json!({ "kill": t, "slot": slot_of(v.as_ref()?)? }))
                        }).collect();
                        let last = victims.last().and_then(|v| v["slot"].as_u64());
                        j["cine"] = json!({ "kill": kill, "victimSlot": last, "victims": victims, "orbitXml": null, "orbitEnd": null });
                    }
                }
                out.push(j);
                src.push(si);
                ranks.push(rank);
            }
        }
    }
    if out.is_empty() {
        return Err(t!("no clips selected").into());
    }
    if !inp.clip_order.is_empty() {
        let mut ordered:Vec<_>=out.into_iter().zip(src).zip(ranks).collect();
        // Stable sort preserves internal chronology and the adjacency of all
        // split parts within one logical basket card, even when A/B/A demos mix.
        ordered.sort_by_key(|(_,rank)|*rank);
        (out,src)=ordered.into_iter().map(|(part,_)|part).unzip();
    }
    if cs.fx.edit_fx && cs.fx.edit_fly {
        room_for_flights(&mut out, &src, cs.merge.on);
    }
    Ok((out, src))
}

    /// Spawn fly-around: from the start of the "reaction" the camera goes third
    /// person, slow, wide and higher, so the player stays in frame while the voice chat reacts.
    /// data is the cine.cjs measurement: { offset, yaw, pts: [[tick, x, y, z], ...] }
pub fn tail_path(data: &Value, from: i64, to: i64, fov: f64) -> Option<String> {
    let pts: Vec<[f64; 4]> = data["pts"]
        .as_array()?
        .iter()
        .filter_map(|p| {
            let a = p.as_array()?;
            Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?, a.get(3)?.as_f64()?])
        })
        .collect();
    if pts.is_empty() || to - from < 64 {
        return None;
    }
    let yaw = data["yaw"].as_f64().unwrap_or(0.0);
    let offset = data["offset"].as_f64().unwrap_or(0.0);
    let (start, end) = (from as f64, (to - 4) as f64);
    let (a0, a1, r0, dr, h0, dh) = (yaw + 180.0, yaw + 60.0, 110.0, 60.0, 30.0, 30.0);
    let pos = |t: f64| -> [f64; 3] {
        if t <= pts[0][0] {
            return [pts[0][1], pts[0][2], pts[0][3]];
        }
        for w in pts.windows(2) {
            if w[1][0] >= t {
                let span = w[1][0] - w[0][0];
                let f = if span == 0.0 { 0.0 } else { (t - w[0][0]) / span };
                return [1, 2, 3].map(|j| w[0][j] + (w[1][j] - w[0][j]) * f);
            }
        }
        let l = pts[pts.len() - 1];
        [l[1], l[2], l[3]]
    };
    let mut body = String::new();
    let mut t = start;
    loop {
        let tick = t.min(end);
        let x = (tick - start) / (end - start);
        let u = x * x * (3.0 - 2.0 * x);
        let [px, py, pz] = pos(tick);
        let tz = pz + 52.0;
        let a = (a0 + (a1 - a0) * u).to_radians();
        let (r, h) = (r0 + dr * u, h0 + dh * u);
        let (cx, cy, cz) = (px + r * a.cos(), py + r * a.sin(), tz + h);
        let yaw = (py - cy).atan2(px - cx).to_degrees();
        let pitch = (cz - tz).atan2(r).to_degrees();
        let time = offset + tick / TICK;
        body += &format!("<p t=\"{time:.5}\" x=\"{cx:.2}\" y=\"{cy:.2}\" z=\"{cz:.2}\" fov=\"{fov}\" rx=\"0\" ry=\"{pitch:.3}\" rz=\"{yaw:.3}\"/>\n");
        if tick >= end {
            break;
        }
        t += STEP;
    }
    Some(format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<campath>\n<points>\n{body}</points>\n</campath>\n"))
}

/// Launch timestamp: "2026-12-09_15-40-12" (temp folder name and clip prefix)
pub fn stamp() -> String {
    #[cfg(windows)]
    unsafe {
        let mut t: windows_sys::Win32::Foundation::SYSTEMTIME = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
        return format!("{:04}-{:02}-{:02}_{:02}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
    }
    #[allow(unreachable_code)]
    "render".into()
}

impl Input {
    fn ultra(&self) -> bool {
        self.clip.fx.rtx && self.clip.fx.ultra
    }

    /// Job for render.rs (JSON)
    fn job(&self, demo: &str, hlae: &str, stamp: &str, clips: Vec<Value>) -> Value {
        let cs = &self.clip;
        let fx = &cs.fx;
        let r = cs.res();
        let (_, crf) = crate::clip::bitrate(r.0);
        let crf = if self.ultra() { crf.saturating_sub(2).max(12) } else { crf };
        let (vi, vh) = self.sources.first().map_or((0, 0), |s| s.voice(&cs.voice));
        let px = fx.pixel_parts();
        // User removed music features; even legacy settings may not start
        // a soundtrack or fetch music. Game and voice audio are unchanged.
        json!({
            "demo": demo, "hlae": hlae, "cs2": self.cs2, "out": self.out,
            "clips": clips,
            "fps": cs.fps, "blur": cs.blur, "blurSamples": cs.blur_samples, "blurShort": cs.blur_short,
            "fov": cs.fov, "width": r.3, "height": r.4, "crf": crf,
            "vmFov": cs.vm.fov, "vmX": cs.vm.x, "vmY": cs.vm.y, "vmZ": cs.vm.z,
            "voiceIndices": vi, "voiceIndicesHigh": vh,
            "replayVoice": fx.replay_voice, "replayMark": fx.replay_mark,
            "gpuEncoder": if cs.use_gpu { self.gpu.clone() } else { None },
            "slowmo": fx.slowmo, "damage": fx.damage, "xray": fx.xray, "hideDemoUi": fx.hide_demo_ui, "potato": fx.potato,
            "hud": fx.hud_mode(), "keys": fx.keys, "loadCfg": fx.load_cfg,
            "pixel": { "weapons": px.weapons, "hud": px.hud, "sounds": px.sounds },
            "stamp": stamp, "music": Value::Null, "reuseLast": false,
            "killFlash": fx.kill_flash, "flashColor": fx.flash_color, "hsZoom": fx.hs_zoom,
            "editFx": fx.edit_fx,
            "editParts": { "hit": fx.edit_hit, "bars": fx.edit_bars, "color": fx.edit_color },
            "startKey": self.start_key,
            "stretch": cs.stretch && cs.aspect == "4:3",
            "merge": cs.merge.on, "keepParts": cs.merge.keep,
            "partsDir": null,
            "reshade": fx.rtx, "ultra": self.ultra(), "engineQuality": fx.engine_quality,
            "engineGraphics": fx.active_engine_graphics(),
            "reshadeCustom": fx.reshade_custom,
            "reshadePreset": fx.reshade_preset,
            "reshadeCustomPath": fx.reshade_custom_path,
        })
    }

    /// What from the selection doesn't make it into the recording yet (those effects have no renderer here yet)
    pub fn missing(_cs: &ClipSettings) -> Vec<&'static str> {
        Vec::new()
    }
}

/// Pre-render problem: error blocks the render, warn asks first
#[derive(Debug, Clone)]
pub struct Issue {
    pub error: bool,
    pub text: String,
}

fn fill(t: &str, args: &[Value]) -> String {
    let mut s = t.to_string();
    for (i, a) in args.iter().enumerate() {
        s = s.replace(&format!("{{{i}}}"), a.as_str().unwrap_or_default());
    }
    s
}

/// Validate every selected source before any recording preparation. Old reel
/// entries have no fingerprint but still require a readable file.
fn validate_sources(inp: &Input) -> Result<(), String> {
    for s in inp.sources.iter().filter(|s| !s.clips.is_empty()) {
        let path = &s.demo;
        let current = crate::demo::source_stamp(path)
            .filter(|_| std::fs::File::open(path).is_ok())
            .ok_or_else(|| t!("Cannot read selected demo: {path}", path))?;
        if s.source_stamps.iter().any(|stamp| stamp != &current) {
            return Err(t!("Selected demo changed: {path}. Open it again before recording.", path));
        }
    }
    Ok(())
}

fn validate_custom_look(inp:&Input)->Result<(),String> {
    let f=&inp.clip.fx;
    crate::rec::reshade::validate_selection(f.rtx,f.ultra,f.reshade_custom,&f.reshade_preset,&f.reshade_custom_path)?;
    if f.reshade_custom {
        for source in inp.sources.iter().filter(|s|!s.clips.is_empty()) {
            crate::rec::reshade::validate_local_demo(&source.demo)?;
        }
    }
    Ok(())
}

/// Old reel entries have no R7 metadata. Refresh once from the unchanged
/// source on explicit render/preflight, not on the UI's per-frame estimates.
fn refresh_legacy_defuses(inp: &mut Input) -> Result<(), String> {
    for s in &mut inp.sources {
        if !s.clips.iter().any(|c| c.defuse_spans.is_none()) { continue; }
        let p = crate::demo::parse_defuse_refresh(&s.demo)?;
        let spans = p.clips.iter().chain(p.single_kills.iter().map(|k| &k.clip))
            .find(|c| c.steamid == s.player).and_then(|c| c.defuse_spans.clone()).unwrap_or_default();
        for c in &mut s.clips {
            if c.defuse_spans.is_some() { continue; }
            if c.kind != "single" {
                if let Some(new) = p.clips.iter().find(|nc| nc.steamid == c.steamid && nc.round == c.round
                    && nc.kill_ticks == c.kill_ticks) {
                    c.start = new.start;
                    c.end = new.end;
                }
            }
            c.defuse_spans = Some(spans.clone());
        }
        s.clips.retain(|c| !c.kill_ticks.is_empty() || !c.raw_ticks.is_empty());
    }
    Ok(())
}

/// System check (preflight.rs): disk space, paths, driver, battery
pub fn check(inp: &Input) -> Result<Vec<Issue>, String> {
    if crate::thumbnail_capture::busy() { return Err(t!("Wait until kill frame generation finishes.").into()); }
    // New recording only; fail before asking to close a running game or proceeding.
    crate::rec::render::validate_demo_cfg(&inp.cs2, inp.clip.fx.load_cfg)?;
    validate_sources(inp)?;
    validate_custom_look(inp)?;
    let mut refreshed = inp.clone();
    refresh_legacy_defuses(&mut refreshed)?;
    let inp = &refreshed;
    let (clips, _) = clips(inp)?;
    let cs = &inp.clip;
    let r = cs.res();
    let ultra = inp.ultra();
    let rec_fps = cs.fps * cs.rec_mult();
    let mult = if cs.fx.cam_victim { 1.6 } else { 1.0 };
    let len = |c: &Value| (c["end"].as_f64().unwrap_or(0.0) - c["start"].as_f64().unwrap_or(0.0)) / TICK;
    let secs: f64 = clips.iter().map(len).sum::<f64>() * mult;
    let max_clip = clips.iter().map(len).fold(0.0, f64::max) * mult;
    let plan = json!({
        "out": inp.out, "cs2": inp.cs2, "hlae": inp.hlae, "demo": inp.sources.first().map(|s| s.demo.clone()).unwrap_or_default(),
        "width": if ultra { r.3 * 2 } else { r.3 }, "height": if ultra { r.4 * 2 } else { r.4 },
        "ultra": ultra, "recFps": rec_fps, "seconds": secs, "maxClipSeconds": max_clip,
        "gpu": cs.use_gpu && inp.gpu.is_some(), "skins": inp.sources.iter().any(|s| !s.skins.is_empty()),
    });
    let plan = serde_json::from_value(plan).map_err(|e| e.to_string())?;
    let issues = crate::rec::preflight::preflight(plan);
    let v = serde_json::to_value(issues).map_err(|e| e.to_string())?;
    Ok(v.as_array()
        .map(|a| {
            a.iter()
                .map(|i| Issue {
                    error: i["level"] == "error",
                    text: fill(i["text"].as_str().unwrap_or_default(), i["args"].as_array().map(Vec::as_slice).unwrap_or(&[])),
                })
                .collect()
        })
        .unwrap_or_default())
}

/// Headless diagnostic through the same job planner as real recording.
pub fn defuse_plan_check(p: &Parsed) -> Result<Value,String> {
    let mut groups=0usize;
    let mut frags=0usize;
    let mut overlaps=0usize;
    let mut protected=0usize;
    let mut removed=0i64;
    let mut spans=BTreeSet::new();
    let mut cut_cases=Vec::new();
    for player in &p.players {
        let all: Vec<_> = p.clips.iter().filter(|c| c.steamid == player.id)
            .chain(p.single_kills.iter().filter(|k| k.clip.steamid == player.id).map(|k| &k.clip)).cloned().collect();
        for c in all {
            if c.kill_ticks.is_empty() { return Err("Defuse-only recording candidate".into()); }
            let Some(ds) = &c.defuse_spans else { return Err("Missing R7 defuse metadata".into()); };
            for d in ds { spans.insert((player.id.clone(),d.start,d.end)); }
            for cut_gaps in [false,true] {
                let mut cs=ClipSettings::default();
                cs.cut_gaps=cut_gaps;
                cs.trim=false;
                cs.fx.edit_fx=false;
                cs.fx.cam_victim=false;
                cs.fx.voice_tail=false;
                cs.merge.on=false;
                let mut inp=Input{clip_order:vec![],sources:vec![Source::of_clips(p,&player.id,vec![c.clone()],Choice::default())?],
                    clip:cs.clone(),hlae:"".into(),cs2:"".into(),out:"".into(),start_key:"f10".into(),gpu:None};
                let (actual,_)=clips(&inp)?;
                if videos(&inp)?.len()!=1 { return Err("Defuse split changed logical output count".into()); }
                inp.clip.merge.on=true;
                if videos(&inp)?.len()!=1 { return Err("Merged defuse split changed output count".into()); }
                let expected:BTreeSet<_>=c.kill_ticks.iter().copied().collect();
                let seen:BTreeSet<_>=actual.iter().flat_map(|x| x["killTicks"].as_array().into_iter()
                    .flatten().filter_map(Value::as_i64)).collect();
                if expected != seen { return Err(format!("Selected frags lost in round {}",c.round)); }
                for j in &actual {
                    let start=j["start"].as_i64().unwrap_or(0);
                    let end=j["end"].as_i64().unwrap_or(0);
                    if start>=end { return Err("Invalid recording range".into()); }
                    for d in ds {
                        let lo=start.max(d.start);
                        let hi=end.min(d.end);
                        if hi>lo {
                            // Only a selected impact actually occurring during
                            // the defuse may survive inside its short guard.
                            let mut guard=vec![];
                            for &kill in &expected {
                                if (d.start..d.end).contains(&kill) {
                                    guard.push((kill-16,kill+17));
                                }
                            }
                            if (lo..hi).any(|t| !guard.iter().any(|&(a,b)| (a..b).contains(&t))) { overlaps+=1; }
                            else { protected+=1; }
                        }
                    }
                }
                if !cut_gaps {
                    let mut raw=c.clone();raw.defuse_spans=Some(vec![]);
                    apply_recording_padding(&mut raw,&cs);
                    let total:i64=actual.iter().map(|j|j["end"].as_i64().unwrap_or(0)-j["start"].as_i64().unwrap_or(0)).sum();
                    let cut=(raw.end-raw.start-total).max(0);
                    removed+=cut;
                    if cut>0 && cut_cases.len()<40 {
                        let relevant:Vec<_>=ds.iter().filter(|d| d.start<raw.end && d.end>raw.start).collect();
                        cut_cases.push(json!({"round":c.round,"kind":c.kind,"killTicks":expected,
                            "sourceRange":[raw.start,raw.end],"defuseSpans":relevant,
                            "recordingRanges":actual.iter().map(|j|json!([j["start"],j["end"]])).collect::<Vec<_>>(),
                            "removedTicks":cut}));
                    }
                }
                groups+=1;frags+=seen.len();
            }
        }
    }
    if overlaps != 0 { return Err(format!("{overlaps} unprotected defuse overlaps")); }
    Ok(json!({"ok":true,"uniqueDefuseSpans":spans.len(),"checkedPlans":groups,
        "retainedFragChecks":frags,"protectedImpactOverlaps":protected,
        "unprotectedDefuseOverlaps":overlaps,"removedPaddingTicks":removed,
        "defuseOnlyBadgeCount":p.defuse_badges.len(),"cutCases":cut_cases}))
}

/// Finished videos as the picked moments and settings make them now, nothing is started
pub fn videos(inp: &Input) -> Result<Vec<crate::rec::render::Video>, String> {
    let (mut clips, _) = clips(inp)?;
    for c in &mut clips {
        // whether the third-person shot fits is only known at the render, usually it does
        if let Some(kill) = c["insertReq"]["kill"].as_i64() {
            c["inserts"] = json!([{ "kill": kill, "from": kill - crate::cinecam::BEFORE, "to": kill + crate::cinecam::AFTER, "xml": "" }]);
        }
    }
    let demo = inp.sources.first().map(|s| s.demo.clone()).unwrap_or_default();
    let job = serde_json::from_value(inp.job(&demo, &inp.hlae, "", clips)).map_err(|e| t!("render job: {e}", e))?;
    Ok(crate::rec::render::videos(&job))
}

pub fn cs2_running() -> bool {
    crate::rec::render::process_running("cs2.exe")
}

/// Prepare and start: HLAE for the current CS2, ffmpeg, ReShade, close CS2, repaint the demo, start
/// recording. Returns once recording is running; after that render.rs reports progress through sink.
/// stage is what's going on right now (for the status line).
pub fn start(mut inp: Input, sink: Sink, stage: &dyn Fn(String), stop: &AtomicBool) -> Result<(), String> {
    if crate::thumbnail_capture::busy() { return Err(t!("Wait until kill frame generation finishes.").into()); }
    let stopped = || if stop.load(Ordering::SeqCst) { Err(t!("render stopped").to_string()) } else { Ok(()) };
    // Fail early, before external tools, closing a game, or preparing a recording.
    crate::rec::render::validate_demo_cfg(&inp.cs2, inp.clip.fx.load_cfg)?;
    validate_sources(&inp)?;
    validate_custom_look(&inp)?;
    refresh_legacy_defuses(&mut inp)?;
    let (mut clips, src) = clips(&inp)?;
    let operation=crate::thumbnail_capture::operation_guard()?;
    stage(t!("checking HLAE...").into());
    let hlae = crate::rec::hlae::ensure_hlae(sink.clone(), inp.hlae.clone()).unwrap_or_else(|_| inp.hlae.clone());
    stopped()?;
    stage("ffmpeg...".into());
    crate::rec::ffmpeg::ensure_ffmpeg(sink.clone(), hlae.clone())?;
    stopped()?;
    stopped()?;
    if inp.clip.fx.rtx {
        stage(t!("preparing ReShade...").into());
        crate::rec::reshade::ensure_reshade(sink.clone())?;
        stopped()?;
    }
    stage(t!("closing CS2...").into());
    crate::rec::render::close_cs2()?;
    let stamp = stamp();
    let work = PathBuf::from(&inp.out).join(".clipforge_tmp").join(&stamp);
    let (n, src) = (clips.len(), &src);
    let mine = move |si: usize| (0..n).filter(move |&i| src[i] == si);
    let range = |c: &Value| [c["start"].as_i64().unwrap_or(0), c["end"].as_i64().unwrap_or(0)];

    // spawn fly-around: the player's position during the "reaction" comes from their demo
    let tails: Vec<usize> = (0..clips.len()).filter(|&i| clips[i]["tail"].is_object()).collect();
    if !tails.is_empty() {
        stage(t!("spawn fly-around...").into());
        for (si, so) in inp.sources.iter().enumerate() {
            let idx: Vec<usize> = tails.iter().copied().filter(|&i| src[i] == si).collect();
            if idx.is_empty() {
                continue;
            }
            stopped()?;
            let froms: Vec<i64> = idx.iter().map(|&i| clips[i]["tail"]["from"].as_i64().unwrap_or(0)).collect();
                // without the measurement the "reaction" stays first person; the recording still works
            let Ok(raw) = crate::rec::render::parse_cine(so.demo.clone(), so.player.clone(), serde_json::to_string(&froms).unwrap_or_default()) else { continue };
            let data: Vec<Value> = serde_json::from_str(&raw).unwrap_or_default();
            for (k, &i) in idx.iter().enumerate() {
                let (from, to) = (clips[i]["tail"]["from"].as_i64().unwrap_or(0), clips[i]["tail"]["to"].as_i64().unwrap_or(0));
                if let Some(xml) = data.get(k).and_then(|d| tail_path(d, from, to, inp.clip.fov as f64)) {
                    clips[i]["tail"]["xml"] = json!(xml);
                }
            }
        }
    }

    let mut meshes: std::collections::HashMap<String, Option<crate::scene3d::MapMesh>> = std::collections::HashMap::new();
    // the flight into the player's head; without a way for it the clip starts where it would without one
    for i in (0..clips.len()).filter(|&i| clips[i]["flyReq"].is_object()).collect::<Vec<_>>() {
        stopped()?;
        stage(t!("camera flight...").into());
        let so = &inp.sources[src[i]];
        let (from, to) = (range(&clips[i])[0], clips[i]["flyReq"]["to"].as_i64().unwrap_or(0));
        let path = (|| {
            let map = crate::archive::demo_map(std::path::Path::new(&so.demo));
            let mesh = meshes.entry(map.clone()).or_insert_with(|| {
                let file = crate::scene3d::map_file(&inp.cs2, &map, &|st| stage(st.to_string())).ok()?;
                crate::scene3d::load_map(&file).ok()
            });
            let data = crate::scene3d::players(&so.demo, (from - crate::flyin::TRAIL).max(0), to + 64, &so.player).ok()?;
            let (lo, hi) = crate::flyin::bounds(&data, &so.player)?;
            let area = crate::cinecam::Area::new(mesh.as_ref()?, lo, hi);
            crate::flyin::plan(&data, &area, &so.player, from, to, inp.clip.fov as f64)
        })();
        match path {
            Some((xml, start)) => {
                clips[i]["start"] = json!(start);
                clips[i]["fly"] = json!({ "to": to, "xml": xml });
            }
            None => clips[i]["start"] = clips[i]["flyReq"]["start"].clone(),
        }
    }

    // edit pack inserts: a camera next to the players at the last kill, checked against the map geometry.
    // Without the map (not exported yet and the export failed) or a fitting shot the clip just has no insert.
    let reqs: Vec<usize> = (0..clips.len()).filter(|&i| clips[i]["insertReq"].is_object()).collect();
    if !reqs.is_empty() {
        for (n_ins, &i) in reqs.iter().enumerate() {
            stopped()?;
            stage(t!("third-person shots {i}/{n}...", i = n_ins + 1, n = reqs.len()));
            let so = &inp.sources[src[i]];
            let map = crate::archive::demo_map(std::path::Path::new(&so.demo));
            let mesh = meshes.entry(map.clone()).or_insert_with(|| {
                let file = crate::scene3d::map_file(&inp.cs2, &map, &|st| stage(st.to_string())).ok()?;
                crate::scene3d::load_map(&file).ok()
            });
            let Some(mesh) = mesh.as_ref() else { continue };
            let kill = clips[i]["insertReq"]["kill"].as_i64().unwrap_or(0);
            let victim = clips[i]["insertReq"]["victim"].as_str().unwrap_or("").to_string();
            let Ok(data) = crate::scene3d::players(&so.demo, kill - 128, kill + 128, &so.player) else { continue };
            let Some((lo, hi)) = crate::cinecam::bounds(&data, &[&so.player, &victim], kill) else { continue };
            let area = crate::cinecam::Area::new(mesh, lo, hi);
            if let Some((xml, _)) = crate::cinecam::plan(&data, &area, kill, &so.player, &victim, n_ins) {
                let (from, to) = (kill - crate::cinecam::BEFORE, kill + crate::cinecam::AFTER);
                clips[i]["inserts"] = json!([{ "kill": kill, "from": from, "to": to, "xml": xml }]);
            }
        }
    }

    // skins: every "demo + player" pair plays from its own repainted copy, the original stays untouched
    let multi = clips.iter().any(|c| c["demo"].is_string());
    let mut demo = inp.sources.first().map(|s| s.demo.clone()).unwrap_or_default();
    // clips of the match's last round: the copy of the demo comes without the end of match screen (skins.rs)
    let last_round = |si: usize| inp.sources[si].clips.iter().any(|c| c.steamid == inp.sources[si].player && c.next_start.is_none());
    // one demo has one copy, even with several players in it
    let no_end = |si: usize| if multi { last_round(si) } else { (0..inp.sources.len()).any(last_round) };
    let mut painted: Vec<usize> = (0..inp.sources.len()).filter(|&si| !inp.sources[si].skins.is_empty() || (multi && last_round(si))).collect();
    if painted.is_empty() && !inp.sources.is_empty() && no_end(0) { painted.push(0); }
    for (k, &si) in painted.iter().enumerate() {
        stopped()?;
        let so = &inp.sources[si];
        stage(if so.skins.is_empty() { t!("preparing demo...").into() } else if painted.len() > 1 { t!("repainting demo {k}/{n}...", k = k + 1, n = painted.len()) } else { t!("repainting demo...").into() });
        let dst = work.join(if multi { format!("skins_{k}.dem") } else { "skins.dem".into() });
        let dst = dst.to_string_lossy().into_owned();
        let ranges = mine(si).map(|i| range(&clips[i])).map(|r| (r[0].max(0) as u32, r[1].max(0) as u32)).collect();
        let plan = (!so.skins.is_empty()).then(|| so.skins.plan());
        // replays of a clip that ends its round start right from the round's end
        let seeks = clips.iter().enumerate().filter(|(i, c)| (!multi || src[*i] == si) && c["endsRound"] == true)
            .filter_map(|(_, c)| c["cine"]["victims"][0]["kill"].as_u64()).map(|k| k as u32 - crate::rec::render::REPLAY_LEAD).collect();
        let r = crate::skins::rewrite_demo(so.demo.clone(), dst.clone(), crate::skins::Rewrite { steamid: so.player.clone(), ranges, plan, no_end: no_end(si), seeks, ..Default::default() })?;
        for i in mine(si).collect::<Vec<_>>() {
            cut_at_leaving(&mut clips[i], r.over, r.left);
        }
        if multi {
            for i in mine(si).collect::<Vec<_>>() {
                clips[i]["demo"] = json!(dst);
            }
        } else {
            demo = dst;
        }
    }
    if multi {
        demo = clips[0]["demo"].as_str().unwrap_or(&demo).to_string();
    }
    stopped()?;

    // ClipForge HUD and keys: frames for every clip in hud_N next to the recording
    let panels = inp.clip.fx.hud_mode() == "match";
    if panels || inp.clip.fx.keys {
        stage(t!("preparing HUD...").into());
        let mode = [panels.then_some("hud"), inp.clip.fx.keys.then_some("keys")].into_iter().flatten().collect::<Vec<_>>().join(",");
        let mut states = vec![Value::Null; clips.len()];
        for (si, so) in inp.sources.iter().enumerate() {
            let idx: Vec<usize> = mine(si).collect();
            if idx.is_empty() {
                continue;
            }
            let ranges: Vec<[i64; 2]> = idx.iter().map(|&i| range(&clips[i])).collect();
            let raw = crate::rec::render::parse_hud(so.demo.clone(), so.player.clone(), serde_json::to_string(&ranges).unwrap_or_default(), Some(mode.clone()))?;
            let got: Vec<Value> = serde_json::from_str(&raw).map_err(|e| format!("HUD: {e}"))?;
            for (k, i) in idx.into_iter().enumerate() {
                states[i] = got.get(k).cloned().unwrap_or(Value::Null);
            }
        }
        let r = inp.clip.res();
        for (i, c) in clips.iter().enumerate() {
            stopped()?;
            stage(t!("preparing HUD: clip {i} of {n}", i = i + 1, n = clips.len()));
            let [s, e] = range(c);
            let end = (e - s) as f64 / TICK;
            crate::hud::render_frames(&states[i], s, r.3, r.4, &work.join(format!("hud_{i}")), Some(end), panels, &|| stop.load(Ordering::SeqCst))?;
        }
    }
    stage(String::new());
    let job = inp.job(&demo, &hlae, &stamp, clips);
    let job = serde_json::from_value(job).map_err(|e| t!("render job: {e}", e))?;
    crate::rec::render::start_render_with_guard(sink, job, operation)
}

pub fn cancel() {
    crate::rec::render::cancel_render();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_cfg_setting_reaches_job_and_missing_file_fails_before_preparing() {
        let mut inp = Input {
            clip_order:vec![],
            sources: vec![], clip: ClipSettings::default(), hlae: "h".into(),
            cs2: std::env::temp_dir().join(format!("fraglight_missing_cfg_{}_{}", std::process::id(),
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()))
                .join("game/bin/win64/cs2.exe").to_string_lossy().into_owned(),
            out: "o".into(), start_key: "f10".into(), gpu: None,
        };
        assert_eq!(inp.job("test.dem","h","",vec![])["loadCfg"], false);
        inp.clip.fx.load_cfg = true;
        assert_eq!(inp.job("test.dem","h","",vec![])["loadCfg"], true);
        assert!(check(&inp).unwrap_err().contains("demo.cfg"));
        let err = start(inp, std::sync::Arc::new(|_| panic!("No tools should start")),
            &|_| panic!("No work should start"), &AtomicBool::new(false)).unwrap_err();
        assert!(err.contains("demo.cfg"), "{err}");
    }

    #[test]
    fn video_quality_reaches_render_job_with_custom_resolution() {
        use crate::rec::video_quality::EngineQuality;
        let mut c = ClipSettings { aspect: "4:3".into(), res_id: "2560x1920".into(),
            custom_res_id: Some("2560x1920".into()), ..Default::default() };
        c.fx.engine_quality = EngineQuality::Maximum;
        c.fx.rtx = true;
        let inp = Input { clip_order:vec![], sources: vec![], clip: c, hlae: "h".into(), cs2: "c".into(),
            out: "o".into(), start_key: "f10".into(), gpu: None };
        let job = inp.job("test.dem", "h", "", vec![]);
        assert_eq!(job["engineQuality"], "maximum");
        assert_eq!(job["reshade"], true);
        assert_eq!(job["width"], 2560);
        assert_eq!(job["height"], 1920);
        assert!(job["engineGraphics"].is_null());
        let _: crate::rec::render::Job = serde_json::from_value(job).expect("renderer reads the engine preset");
        let mut inp=inp;
        inp.clip.fx.select_engine_quality(EngineQuality::Custom);
        inp.clip.fx.engine_graphics.as_mut().unwrap().antialias=8;
        let custom=inp.job("test.dem","h","",vec![]);
        assert_eq!(custom["engineQuality"],"custom");
        assert_eq!(custom["engineGraphics"]["antialias"],8);
        assert_eq!(custom["width"],2560);
        assert_eq!(custom["height"],1920);
        let _:crate::rec::render::Job=serde_json::from_value(custom).unwrap();
    }

    #[test]
    fn legacy_music_settings_never_reach_new_recording_job() {
        let mut cs=ClipSettings::default();
        cs.fx.pixel=true;cs.fx.pixel_track=2;cs.fx.pixel_sounds=true;
        cs.fx.edit_fx=true;cs.fx.edit_words=true;
        let inp=Input{clip_order:vec![],sources:vec![],clip:cs,hlae:"".into(),cs2:"".into(),out:"".into(),start_key:"f10".into(),gpu:None};
        let j=inp.job("fixture.dem","","",vec![]);
        assert!(j["music"].is_null() && j["track"].is_null());
        assert_eq!(j["pixel"]["sounds"],true);
    }

    #[test]
    fn custom_resolution_reaches_render_job() {
        let c = ClipSettings { aspect:"4:3".into(), res_id:"2560x1920".into(), custom_res_id:Some("2560x1920".into()),
            stretch:true, ..Default::default() };
        let mut inp = Input { clip_order:vec![], sources:vec![],clip:c,hlae:"h".into(),cs2:"c".into(),out:"o".into(),start_key:"f10".into(),gpu:None };
        let value = inp.job("test.dem","h","",vec![]);
        assert_eq!(value["width"],2560);
        assert_eq!(value["height"],1920);
        assert_eq!(value["stretch"],true);
        let _: crate::rec::render::Job = serde_json::from_value(value).expect("renderer reads custom job");
        inp.clip.stretch=false;
        assert_eq!(inp.job("test.dem","h","",vec![])["stretch"],false);
        inp.clip.aspect="custom".into();
        inp.clip.res_id="2000x1300".into();
        inp.clip.stretch=true;
        let x=inp.job("test.dem","h","",vec![]);
        assert_eq!(x["width"],2000);
        assert_eq!(x["height"],1300);
        assert_eq!(x["stretch"],false);
    }

    #[test]
    fn clip_ends_before_the_player_leaves() {
        let clip = |over, left| {
            let mut c = json!({ "start": 1000, "end": 1448 });
            cut_at_leaving(&mut c, over, left);
            (c["end"].as_i64().unwrap(), c["over"].as_i64())
        };
        assert_eq!(clip(Some(1320), Some(1438)), (1430, Some(1320)));
        assert_eq!(clip(Some(1320), None), (1448, Some(1320)));
        assert_eq!(clip(Some(1320), Some(9000)), (1448, Some(1320)));
        assert_eq!(clip(Some(1320), Some(1321)), (1328, Some(1320)));
        // the match ended after the clip, or this isn't the last round
        assert_eq!(clip(Some(5000), Some(5100)), (1448, None));
        assert_eq!(clip(None, None), (1448, None));
    }

    #[test]
    fn combine_individual_frags_only_consecutive_selected_bounds() {
        use crate::demo::SingleBounds;
        let mk = |tick, lo, hi, victim: &str| Clip {
            steamid: "1".into(),round: 3,kind: "single".into(),kills:1,
            start: tick-96,end: tick+128,kill_ticks: vec![tick],raw_ticks: vec![tick],
            victims: vec![victim.into()],shot_ticks: vec![tick,hi-1],
            single_bounds: Some(SingleBounds {start:lo,end:Some(hi)}),..Default::default()
        };
        let a = mk(1000,900,1100,"2");
        let b = mk(1200,1100,1300,"3");
        let c = mk(1400,1300,1500,"4");
        let mut settings = ClipSettings::default();
        settings.trim = true;
        settings.pad.before = 0.1;
        settings.pad.after = 0.1;
        settings.cut_gaps = false;
        assert!(!settings.combine_individual_frags);
        assert_eq!(normalize_selected_clips_for_render("1",vec![a.clone(),b.clone(),c.clone()],&settings).len(),3);
        let merge_before = settings.merge;
        settings.combine_individual_frags = true;
        let selected = normalize_selected_clips_for_render("1",vec![a.clone(),b.clone(),c.clone()],&settings);
        assert_eq!(selected.len(),1);
        let one = &selected[0];
        assert_eq!(one.kill_ticks,vec![1000,1200,1400]);
        assert_eq!(one.victims,vec!["2","3","4"]);
        assert_eq!(one.single_ids().len(),3);
        assert_eq!(one.single_bounds,Some(SingleBounds{start:900,end:Some(1500)}));
        assert!(one.shot_ticks.contains(&1099)); // retained in the included selected interval
        assert_eq!(settings.merge,merge_before);
        assert_eq!(one.start,994);
        assert_eq!(one.end,1406);

        settings.pad.before = 30.0;
        settings.pad.after = 30.0;
        let remaining = normalize_selected_clips_for_render("1",vec![a.clone(),c.clone()],&settings);
        assert_eq!(remaining.len(),2); // skipped B cannot leak into a combined clip
        assert!(remaining.iter().all(|c| !c.kill_ticks.contains(&1200)));
        assert!(remaining[0].end < remaining[1].start);
        let another_round = Clip { round:4,..b.clone() };
        assert_eq!(normalize_selected_clips_for_render("1",vec![a.clone(),another_round],&settings).len(),2);
        let legacy = Clip { single_bounds:None,..b.clone() };
        assert_eq!(normalize_selected_clips_for_render("1",vec![a.clone(),legacy],&settings).len(),2);
        let collateral = Clip { victims:vec!["5".into()],..a.clone() };
        let chosen = normalize_selected_clips_for_render("1",vec![a,collateral,b],&settings);
        assert_eq!(chosen.len(),1);
        assert_eq!(chosen[0].kill_ticks,vec![1000,1200]);
        assert_eq!(chosen[0].single_ids().len(),3);
    }

    #[test]
    fn combine_individual_frags_respects_existing_cut_gaps_and_grouping() {
        use crate::demo::SingleBounds;
        let mk = |tick,lo,hi,victim: &str| Clip {
            steamid:"1".into(),round:1,kind:"single".into(),kills:1,start:tick-96,end:tick+128,
            kill_ticks:vec![tick],raw_ticks:vec![tick],victims:vec![victim.into()],
            single_bounds:Some(SingleBounds{start:lo,end:Some(hi)}),..Default::default()
        };
        let a=mk(1000,900,5500,"2");let b=mk(10000,5500,10200,"3");
        let mut cs=ClipSettings::default();cs.combine_individual_frags=true;cs.cut_gaps=true;
        let combined=normalize_selected_clips_for_render("1",vec![a.clone(),b.clone()],&cs);
        assert_eq!(combined.len(),1);
        let parts=split_gaps(&combined[0],42);
        assert_eq!(parts.len(),2);
        assert!(parts.iter().all(|p| p.group == Some(42)));
        // Actual render-job path: the two takes still belong to ONE output clip,
        // even with the user's separate global montage merge disabled.
        cs.merge.on = false;
        let inp=Input { clip_order:vec![], sources:vec![Source {demo:"fixture.dem".into(),player:"1".into(),slot:1,
            clips:vec![a.clone(),b.clone()],..Default::default()}],clip:cs.clone(),hlae:"h".into(),
            cs2:"c".into(),out:"o".into(),start_key:"f10".into(),gpu:None };
        let (render,_)=clips(&inp).unwrap();
        assert_eq!(render.len(),2);
        assert_eq!(render[0]["group"],render[1]["group"]);
        for (r,t) in render.iter().zip([1000,10000]) {
            assert_eq!(r["killTicks"],json!([t]));
            assert!(r["start"].as_i64().unwrap() <= t && r["end"].as_i64().unwrap() > t);
        }
        assert_eq!(videos(&inp).unwrap().len(),1);
        assert!(!inp.clip.merge.on);
        let group=Clip {kind:"multi".into(),single_bounds:None,..a.clone()};
        assert_eq!(normalize_selected_clips_for_render("1",vec![group,b],&cs).len(),2);
        let old: ClipSettings=serde_json::from_str("{}").unwrap();
        assert!(!old.combine_individual_frags);
    }

    #[test]
    fn parse_cache_all_selected_source_preflight_checks_second_demo() {
        let dir = std::env::temp_dir().join(format!("fraglight_all_sources_{}_{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&dir).unwrap();
        let a = dir.join("a.dem"); let b = dir.join("b.dem");
        std::fs::write(&a,b"first").unwrap();std::fs::write(&b,b"second").unwrap();
        let source = |p:&std::path::Path| {
            let path=p.to_string_lossy().into_owned();
            Source {demo:path.clone(),player:"1".into(),slot:1,
                source_stamps:crate::demo::source_stamp(&path).into_iter().collect(),
                clips:vec![Clip {steamid:"1".into(),start:1,end:3,kill_ticks:vec![2],..Default::default()}],
                ..Default::default()}
        };
        let mut inp=Input { clip_order:vec![], sources:vec![source(&a),source(&b)],clip:ClipSettings::default(),
            hlae:"h".into(),cs2:"c".into(),out:"o".into(),start_key:"f10".into(),gpu:None };
        assert!(validate_sources(&inp).is_ok());
        std::fs::write(&b,b"changed second").unwrap();
        assert!(validate_sources(&inp).unwrap_err().contains("b.dem"));
        inp.sources[1].source_stamps.clear(); // old saved reel still checks readability
        assert!(validate_sources(&inp).is_ok());
        std::fs::remove_file(&b).unwrap();
        assert!(check(&inp).unwrap_err().contains("b.dem"));
        let err=start(inp,std::sync::Arc::new(|_| panic!("No tools should start")),
            &|_| panic!("No work should start"),&AtomicBool::new(false)).unwrap_err();
        assert!(err.contains("b.dem"));
        std::fs::remove_file(a).unwrap();std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn individual_kills_deduplicate_cross_round_padding_but_not_removed_gap() {
        use crate::demo::SingleBounds;
        let group = Clip { steamid: "1".into(), round: 1, kind: "multi".into(),
            start: 904, end: 1178, kill_ticks: vec![1000,1050], raw_ticks: vec![1000,1050],
            victims: vec!["2".into(),"3".into()], next_start: Some(1200), ..Clip::default() };
        let single = Clip { steamid: "1".into(), round: 2, kind: "single".into(),
            start: 1204, end: 1428, kill_ticks: vec![1300], raw_ticks: vec![1300],
            victims: vec!["4".into()], kills: 1,
            single_bounds: Some(SingleBounds { start: 1200, end: Some(1500) }), ..Clip::default() };
        let mut cs = ClipSettings::default();
        cs.trim = true;
        cs.pad.before = 1.5;
        cs.pad.after = 2.0;
        cs.cut_gaps = false;
        let raw = vec![group.clone(),single.clone()];
        assert_eq!(normalize_selected_clips("1",raw.clone()).len(),2);
        assert_eq!(normalize_selected_clips_for_render("1",raw.clone(),&cs).len(),2);
        assert!(!group_covers_kill(&group,&single.single_id().unwrap(),&cs));
        cs.pad.after = 10.0;
        assert!(group_covers_kill(&group,&single.single_id().unwrap(),&cs));
        let expanded = normalize_selected_clips_for_render("1",raw.clone(),&cs);
        assert_eq!(expanded.len(),1);
        assert_eq!(expanded[0].end, normalize_selected_clips_for_render("1",vec![group.clone()],&cs)[0].end);
        cs.cut_gaps = true;
        assert_eq!(normalize_selected_clips_for_render("1",raw,&cs).len(),1);

        // A selected kill in a time interval which the grouped clip will
        // remove must survive instead of being mistaken for visible footage.
        let group = Clip { end: 10128, kill_ticks: vec![1000,10000], raw_ticks: vec![1000,10000],
            ..group };
        let single = Clip { round: 1, start: 4904, end: 5128, kill_ticks: vec![5000],
            raw_ticks: vec![5000], single_bounds: Some(SingleBounds { start: 4000, end: Some(6000) }),
            ..single };
        assert_eq!(normalize_selected_clips_for_render("1",vec![group.clone(),single.clone()],&cs).len(),2);
        cs.cut_gaps = false;
        assert_eq!(normalize_selected_clips_for_render("1",vec![group,single],&cs).len(),1);
    }

    #[test]
    fn individual_kills_render_exact_picks_and_deduplicate() {
        use crate::demo::{Player, SingleBounds};
        let mk = |tick, victim: &str| Clip {
            steamid: "1".into(), round: 3, kind: "single".into(), kills: 1,
            start: tick-20, end: tick+20, kill_ticks: vec![tick], raw_ticks: vec![tick],
            victims: vec![victim.into()], single_bounds: Some(SingleBounds { start: 100, end: Some(200) }),
            ..Clip::default()
        };
        let a = mk(150,"2");
        let b = mk(150,"3");
        let c = mk(175,"4");
        let other = Clip { steamid: "9".into(), ..mk(180,"5") };
        let group = Clip { steamid: "1".into(), round: 3, kind: "multi".into(),
            start: 170, end: 190, kills: 2, kill_ticks: vec![175,185], ..Clip::default() };
        let p = Parsed { path: "fixture.dem".into(),
            players: vec![Player { id: "1".into(), slot: Some(4), ..Player::default() }],
            ..Parsed::default() };
        let src = Source::of_clips(&p, "1", vec![a.clone(),a,b,c,other,group], Choice::default()).unwrap();
        assert_eq!(src.clips.len(),2);
        assert_eq!(src.clips[0].kill_ticks,vec![150]);
        assert_eq!(src.clips[0].victims,vec!["2","3"]);
        assert_eq!(src.clips[0].kills,2);
        assert_eq!(src.clips[0].single_ids().len(),2);
        assert_eq!(normalize_selected_clips("1",src.clips.clone())[0].victims,vec!["2","3"]);
        let mut settings = ClipSettings::default();
        settings.trim = true;
        // The group starts at 170 with default padding; keep the adjacent
        // selected collateral at 150 only until expanded group padding covers it.
        let mut wide = settings.clone();
        wide.pad.before = 30.0;
        wide.pad.after = 30.0;
        assert_eq!(normalize_selected_clips_for_render("1",src.clips.clone(),&wide).len(),1);
        settings.pad.before = 1.5;
        settings.pad.after = 2.0;
        let inp = Input { clip_order:vec![], sources: vec![src], clip: settings, hlae: "h".into(),
            cs2: "c".into(), out: "o".into(), start_key: "f10".into(), gpu: None };
        let (render,_) = clips(&inp).unwrap();
        assert_eq!(render.len(),2);
        assert_eq!(render[0]["killTicks"],json!([150]));
        assert_eq!(render[0]["start"],100);
        assert_eq!(render[0]["end"],200);
        assert_eq!(render[0]["slot"],4);
        let _: crate::rec::render::Job = serde_json::from_value(inp.job("fixture.dem","h","",render)).unwrap();
    }

    #[test]
    fn job_parses_in_render() {
        use crate::demo::{Hurt, Member, Player};
        let mut cs = ClipSettings::default();
        cs.voice = "team".into();
        cs.fx.voice_tail = true;
        cs.fx.hud = "match".into();
        cs.fx.pixel = true;
        let c = Clip {
            steamid: "76561198000000001".into(),
            name: "me".into(),
            round: 3,
            kills: 2,
            start: 64 * 100,
            end: 64 * 140,
            kill_ticks: vec![64 * 102, 64 * 135],
            victims: vec!["2".into(), "3".into()],
            ends_round: true,
            respawn: Some(64 * 160),
            next_start: Some(64 * 175),
            ..Clip::default()
        };
        let parsed = Parsed {
            path: "x.dem".into(),
            players: vec![Player { id: c.steamid.clone(), slot: Some(4), ..Player::default() }],
            roster: vec![
                Member { id: c.steamid.clone(), team: 2, slot: 4, ..Member::default() },
                Member { id: "2".into(), team: 3, slot: 6, ..Member::default() },
                Member { id: "3".into(), team: 3, slot: 7, ..Member::default() },
            ],
            hurts: vec![Hurt { steamid: c.steamid.clone(), victim: "2".into(), tick: 64 * 101, dmg: 27, head: false }],
            clips: vec![c],
            ..Parsed::default()
        };
        let src = Source::of(&parsed, "76561198000000001", &[3].into(), Choice::default()).unwrap();
        let inp = Input {
            clip_order:vec![],
            sources: vec![src],
            clip: cs,
            hlae: "h".into(),
            cs2: "c".into(),
            out: "o".into(),
            start_key: "f10".into(),
            gpu: Some("h264_amf".into()),
        };
        let (cl, _) = clips(&inp).unwrap();
        // gaps between kills are cut: two pieces of one group
        assert_eq!(cl.len(), 2);
        assert_eq!(cl[0]["hits"].as_array().unwrap().len(), 1);
        assert_eq!(cl[1]["cine"]["victimSlot"], 7);
        assert!(cl[1]["tail"].is_object() && cl[0]["tail"].is_null());
        assert_eq!(inp.sources[0].voice("team"), (1 << 3, 0));
        let j = inp.job("x.dem", "h", "s", cl);
        // the pixel HUD needs the game's full one under it
        assert_eq!((&j["hud"], &j["pixel"]["hud"]), (&json!("full"), &json!(true)));
        let _: crate::rec::render::Job = serde_json::from_value(j).expect("render.rs reads the job");
    }

    #[test]
    fn reel_two_demos() {
        use crate::demo::Member;
        let c = |sid: &str, round| Clip { steamid: sid.into(), round, start: 6400, end: 7000, kill_ticks: vec![6500], victims: vec!["v".into()], ..Clip::default() };
        let roster = |sid: &str, slot| vec![Member { id: sid.into(), team: 2, slot, ..Member::default() }, Member { id: "v".into(), team: 3, slot: 9, ..Member::default() }];
        let e = |demo: &str, sid: &str, slot, round| crate::reel::Entry { demo: demo.into(), slot, roster: roster(sid, slot), clip: c(sid, round), ..Default::default() };
        let list = vec![e("a.dem", "1", 2, 5), e("b.dem", "2", 3, 1), e("a.dem", "1", 2, 3)];
        let sources = Source::from_reel(&list);
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[0].clips.iter().map(|c| c.round).collect::<Vec<_>>(), vec![3, 5]);
        let mut cs = ClipSettings::default();
        cs.voice = "team".into();
        let inp = Input { clip_order:vec![], sources, clip: cs, hlae: "h".into(), cs2: "c".into(), out: "o".into(), start_key: "f10".into(), gpu: None };
        let (cl, src) = clips(&inp).unwrap();
        assert_eq!(src, vec![0, 0, 1]);
        assert_eq!(cl[2]["demo"], "b.dem");
        assert_eq!(cl[2]["slot"], 3);
        assert_eq!(cl[2]["voice"], json!([1 << 2, 0]));
        let _: crate::rec::render::Job = serde_json::from_value(inp.job("a.dem", "h", "s", cl)).expect("render.rs reads the job");
    }

    #[test]
    fn tail_orbits_player() {
        let d = json!({ "offset": 10.0, "yaw": 90.0, "pts": [[0, 0.0, 0.0, 0.0], [640, 64.0, 0.0, 0.0]] });
        let xml = tail_path(&d, 0, 320, 90.0).unwrap();
        assert!(xml.starts_with("<?xml") && xml.contains("<campath>"));
        // the first point is behind the player (yaw+180), time shifted by offset
        assert!(xml.contains(r#"<p t="10.00000" x="-0.00" y="-110.00""#), "{xml}");
        assert!(tail_path(&d, 0, 40, 90.0).is_none());
    }

    #[test]
    fn defuses_are_removed_with_gap_cut_disabled_and_output_group_preserved() {
        use crate::demo::DefuseSpan;
        let c=Clip{steamid:"1".into(),round:1,kind:"multi".into(),start:904,end:2128,
            kills:2,kill_ticks:vec![1000,2000],raw_ticks:vec![1000,2000],victims:vec!["a".into(),"b".into()],
            defuse_spans:Some(vec![DefuseSpan{start:1100,end:1740},DefuseSpan{start:2050,end:2370}]),
            ..Default::default()};
        let mut cs=ClipSettings::default();cs.trim=true;cs.cut_gaps=false;cs.merge.on=false;
        cs.pad.before=1.5;cs.pad.after=2.0;
        let inp=Input{clip_order:vec![],sources:vec![Source{demo:"fixture.dem".into(),player:"1".into(),slot:1,clips:vec![c],..Default::default()}],
            clip:cs,hlae:"".into(),cs2:"".into(),out:"".into(),start_key:"f10".into(),gpu:None};
        let (r,_)=clips(&inp).unwrap();
        assert_eq!(r.len(),2);
        assert_eq!(r[0]["end"],1100);
        assert_eq!(r[1]["start"],1740);
        assert_eq!(r[1]["end"],2050);
        assert_eq!(r[0]["killTicks"],json!([1000]));
        assert_eq!(r[1]["killTicks"],json!([2000]));
        assert!(r[0]["group"].is_number() && r[0]["group"]==r[1]["group"]);
        assert_eq!(videos(&inp).unwrap().len(),1);
    }

    #[test]
    fn defuse_cut_keeps_delayed_frag_inside_and_trims_both_edges() {
        use crate::demo::DefuseSpan;
        let c=Clip{start:800,end:2400,kill_ticks:vec![1000,1600,2000],raw_ticks:vec![1000,1600,2000],
            victims:vec!["a".into(),"b".into(),"c".into()],
            defuse_spans:Some(vec![DefuseSpan{start:750,end:950},DefuseSpan{start:1200,end:1800},
                DefuseSpan{start:2050,end:2690}]),..Default::default()};
        let r=split_parts(&c,9,false);
        assert_eq!(r.iter().map(|p|(p.c.start,p.c.end)).collect::<Vec<_>>(),vec![(950,1200),(1584,1617),(1800,2050)]);
        assert_eq!(r.iter().flat_map(|p|p.c.kill_ticks.clone()).collect::<Vec<_>>(),c.kill_ticks);
        assert!(r.iter().all(|p|p.group==Some(9)));
        assert_eq!(defuse_lead_floor(&r[0].c),950);
    }

    #[test]
    fn defuse_solo_wide_padding_and_optional_camera_do_not_extend() {
        use crate::demo::{DefuseSpan,SingleBounds};
        let c=Clip{steamid:"1".into(),round:1,kind:"single".into(),start:904,end:1128,kills:1,
            kill_ticks:vec![1000],raw_ticks:vec![1000],victims:vec!["a".into()],
            single_bounds:Some(SingleBounds{start:0,end:None}),
            defuse_spans:Some(vec![DefuseSpan{start:500,end:950},DefuseSpan{start:1040,end:1680}]),
            ..Default::default()};
        let mut cs=ClipSettings::default();cs.trim=true;cs.pad.before=30.0;cs.pad.after=30.0;
        cs.fx.edit_fx=true;cs.fx.edit_fly=true;cs.fx.edit_side=true;
        let inp=Input{clip_order:vec![],sources:vec![Source{demo:"fixture.dem".into(),player:"1".into(),slot:1,clips:vec![c],..Default::default()}],
            clip:cs,hlae:"".into(),cs2:"".into(),out:"".into(),start_key:"f10".into(),gpu:None};
        let (r,_)=clips(&inp).unwrap();
        assert_eq!((r[0]["start"].as_i64(),r[0]["end"].as_i64()),(Some(950),Some(1040)));
        assert!(r[0]["flyReq"].is_null());
        assert!(r[0]["insertReq"].is_null());
    }

    #[test]
    fn basket_order_controls_actual_render_across_demos_and_backward_rounds() {
        let c=|p:&str, round:u32, ticks:Vec<i64>| Clip {
            steamid:p.into(),round,kind:"multi".into(),kills:ticks.len() as u32,
            start:ticks[0]-96,end:*ticks.last().unwrap()+128,
            victims:ticks.iter().map(|t|format!("v{t}")).collect(),
            raw_ticks:ticks.clone(),kill_ticks:ticks,defuse_spans:Some(vec![]),..Default::default()
        };
        let mut a1=c("1",1,vec![1000,2200]);
        a1.defuse_spans=Some(vec![crate::demo::DefuseSpan{start:1400,end:1800}]);
        let a3=c("1",3,vec![5000]);
        let b2=c("2",2,vec![3000]);
        let mut cs=ClipSettings::default();
        cs.trim=true;cs.pad.before=1.5;cs.pad.after=2.;cs.cut_gaps=false;
        cs.fx.edit_fx=false;cs.fx.cam_victim=false;cs.fx.voice_tail=false;cs.merge.on=false;
        let sources=vec![
            Source{demo:"A.dem".into(),player:"1".into(),slot:1,clips:vec![a1.clone(),a3.clone()],..Default::default()},
            Source{demo:"B.dem".into(),player:"2".into(),slot:2,clips:vec![b2.clone()],..Default::default()},
        ];
        let order=vec![ClipOrderKey::new("a.DEM",None,&a3),ClipOrderKey::new("b.dem",None,&b2),
            ClipOrderKey::new("a.dem",None,&a1)];
        let mut inp=Input{clip_order:order,sources,clip:cs.clone(),hlae:"".into(),cs2:"".into(),
            out:"".into(),start_key:"f10".into(),gpu:None};
        let (r,src)=clips(&inp).unwrap();
        assert_eq!(src,vec![0,1,0,0]);
        assert_eq!(r.iter().map(|j|j["round"].as_u64().unwrap()).collect::<Vec<_>>(),vec![3,2,1,1]);
        assert_eq!(r[2]["group"],r[3]["group"]);
        assert!(!r[2]["group"].is_null());
        assert_eq!(r[2]["end"],1400);
        assert_eq!(r[3]["start"],1800);
        let normalized=normalize_selected_clips_for_render("1",vec![a1],&cs);
        let actual=(2..4).map(|i|(r[i]["end"].as_i64().unwrap()-r[i]["start"].as_i64().unwrap())as f64/TICK).sum::<f64>();
        assert!((basket_duration_seconds(&normalized[0],&cs)-actual).abs()<1e-8);
        let videos=videos(&inp).unwrap();
        assert_eq!(videos.iter().map(|v|v.rounds[0]).collect::<Vec<_>>(),vec![3,2,1]);
        inp.clip_order.clear();
        let before=clips(&inp).unwrap().0;
        assert_eq!(before[0]["round"],1); // historical order when no explicit basket
    }

    #[test]
    fn thumbnail_requests_follow_actual_parts_and_original_provenance() {
        let c=Clip{steamid:"p".into(),round:1,kind:"multi".into(),kills:2,start:900,end:2300,
            kill_ticks:vec![1000,2200],raw_ticks:vec![1000,2200],victims:vec!["a".into(),"b".into()],
            defuse_spans:Some(vec![crate::demo::DefuseSpan{start:1400,end:1800}]),..Default::default()};
        let stamp=crate::demo::DemoStamp{canonical:PathBuf::from("ORIGINAL.dem"),size:123,
            modified:std::time::UNIX_EPOCH,created:None};
        let mut cs=ClipSettings::default();cs.trim=true;cs.pad.before=1.5;cs.pad.after=2.;cs.cut_gaps=false;
        cs.fx.edit_fx=false;cs.fx.cam_victim=false;cs.fx.voice_tail=false;
        let mut inp=Input{clip_order:vec![],sources:vec![Source{demo:"original.dem".into(),player:"p".into(),
            source_stamps:vec![stamp.clone()],slot:4,clips:vec![c],..Default::default()}],clip:cs,
            hlae:"".into(),cs2:"".into(),out:"".into(),start_key:"f10".into(),gpu:None};
        let (r,_)=clips(&inp).unwrap();
        assert_eq!(r.len(),2);
        for (i,tick) in [1000,2200].into_iter().enumerate() {
            let reqs:Vec<crate::thumbnail::Request>=serde_json::from_value(r[i]["thumbRequests"].clone()).unwrap();
            assert_eq!(reqs.len(),1);
            let req=&reqs[0];
            assert_eq!((&req.demo,&req.player,req.slot,req.tick),(&"original.dem".to_string(),&"p".to_string(),4,tick));
            assert_eq!(req.stamp,stamp);
        }
        inp.sources[0].source_stamps.clear();
        assert!(clips(&inp).unwrap().0.iter().all(|j|j["thumbRequests"].is_null()));
    }

    #[test]
    fn basket_order_identity_stable_across_padding_collateral_and_combination() {
        let a=Clip{steamid:"p".into(),round:3,kind:"single".into(),kill_ticks:vec![100],
            raw_ticks:vec![100],victims:vec!["v1".into()],..Default::default()};
        let mut b=Clip{kill_ticks:vec![200],raw_ticks:vec![200],victims:vec!["v2".into()],..a.clone()};
        let stamp=crate::demo::DemoStamp{canonical:PathBuf::from(r"\\?\C:\Users\Demo.dem"),size:1,
            modified:std::time::UNIX_EPOCH,created:None};
        let key_a=ClipOrderKey::new("alias",Some(&stamp),&a);
        let key_b=ClipOrderKey::new(r"c:\users\demo.dem",None,&b);
        assert_eq!(key_a.demo,key_b.demo);
        let old=vec![key_b.clone(),key_a.clone()];
        b.start=5;b.end=1000;
        assert_eq!(ClipOrderKey::new("alias",Some(&stamp),&b),key_b);
        let combined=Clip{raw_ticks:vec![200,100,100],kill_ticks:vec![100,200],
            victims:vec!["v2".into(),"v1".into(),"v3".into()],..a.clone()};
        let key=ClipOrderKey::new("alias",Some(&stamp),&combined);
        assert_eq!(key.rank(&old),0);
        assert_eq!(ClipOrderKey::new("different.dem",None,&combined).rank(&old),usize::MAX);
        assert_eq!(serde_json::from_str::<ClipOrderKey>(&serde_json::to_string(&key).unwrap()).unwrap(),key);
    }

    #[test]
    fn gaps_split_far_kills() {
        let c = Clip { start: 0, end: 64 * 40, kill_ticks: vec![64 * 2, 64 * 30], victims: vec!["a".into(), "b".into()], ..Clip::default() };
        let parts = split_gaps(&c, 0);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].c.end, 64 * 5);
        assert_eq!(parts[1].c.start, 64 * 25);
        assert_eq!(parts[1].c.victims, vec!["b".to_string()]);
    }
}

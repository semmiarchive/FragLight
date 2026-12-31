//! Frag Score R8: deterministic, offline, evidence-backed editorial heuristic.
//! No actual video frames or aiming intent are inferred. Missing evidence is
//! excluded from the weighted mean and independently reduces coverage.
use super::{Clip, TICKRATE, arr, int, sid, wname};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StrictEligibility { Eligible, Ineligible, Unknown }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FragScore {
    pub overall: f32,
    pub cleanliness: Option<f32>,
    pub mechanics: Option<f32>,
    pub difficulty: Option<f32>,
    pub spectacle: Option<f32>,
    pub pace: Option<f32>,
    pub context: Option<f32>,
    /// Weighted observed evidence as a percentage (not a probability).
    pub coverage: u8,
    /// Maximum within any observed bounded engagement, not whole-round misses.
    pub max_confirmed_misses: Option<u32>,
    pub strict: StrictEligibility,
    pub reasons: Vec<String>,
}

const WEIGHTS: [f32; 6] = [25., 20., 15., 15., 20., 5.];
fn tenth(x: f32) -> f32 { (x.clamp(1., 10.) * 10.).round() / 10. }
fn numeric(v: &Value) -> Option<f32> {
    let n = v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))?;
    (n.is_finite() && n >= 0. && n <= f32::MAX as f64).then_some(n as f32)
}
fn flag(v: &Value) -> Option<bool> {
    v.as_bool().or_else(|| match v.as_i64() {
        Some(0) => Some(false), Some(1) => Some(true), _ => match v.as_str() {
            Some("0" | "false") => Some(false), Some("1" | "true") => Some(true), _ => None,
        }
    })
}
fn sniper(w: &str) -> bool { matches!(w, "awp" | "ssg08" | "scar20" | "g3sg1") }
fn shotgun(w: &str) -> bool { matches!(w, "nova" | "xm1014" | "mag7" | "sawedoff") }
fn weapon_nonfirearm(w: &str) -> bool {
    w.contains("knife") || w.contains("bayonet") || matches!(w, "taser" | "hegrenade" | "inferno" | "molotov" | "incgrenade")
}

#[derive(Default)]
struct PerKill {
    aspects: [Option<f32>; 4],
    misses: Option<u32>,
    view: Option<(i64,f32,f32)>,
    coverage: [f32;4],
    reasons: BTreeSet<&'static str>,
}

fn event_score(d: &Value) -> PerKill {
    let mut out = PerKill::default();
    let w = wname(&d["weapon"]);
    let evidence = &d["fraglight_score"];
    let engagement = &evidence["engagement"];
    let v = &evidence["view"];
    if let (Some(t),Some(yaw),Some(pitch))=(v["tick"].as_i64(),v["yaw"].as_f64(),v["pitch"].as_f64()) {
        if t>=0 && yaw.is_finite() && pitch.is_finite() && pitch.abs()<=180. && yaw.abs()<=720. {
            out.view=Some((t,yaw as f32,pitch as f32));
        }
    }
    if let (Some(shots), Some(hits), Some(misses)) = (
        engagement["shots"].as_u64(), engagement["hits"].as_u64(), engagement["misses"].as_u64()
    ) {
        if shots > 0 && hits > 0 && hits <= shots && misses <= shots &&
            hits.checked_add(misses) == Some(shots) && shots <= 1000 {
            let misses = misses as u32;
            out.misses = Some(misses);
            let one = d["fraglight_highlight"]["oneShotOneKill"].as_bool() == Some(true);
            // 100% hit ratio is excellent; slight penalty for a long spray
            // even if bullets landed. Weapon normalization: more hits needed
            // for pistols/SMGs does not equal worse aim.
            let expected = if sniper(&w) || shotgun(&w) { 1. } else { 4. };
            let surplus = (hits as f32 - expected).max(0.);
            let mut quality = 9. - 6. * misses as f32 / shots as f32
                - (surplus * 0.25).min(1.5) - (misses.saturating_sub(1) as f32 * 0.45).min(2.5);
            if one && misses == 0 { quality = 10.; out.reasons.insert("one-shot kill"); }
            if misses == 0 { out.reasons.insert("clean engagement"); }
            if misses > 0 { out.reasons.insert("confirmed misses"); }
            out.aspects[0] = Some(quality.clamp(1., 10.));
            out.coverage[0]=1.;
        }
    }

    // Only the pre-lethal direction samples support this criterion. Speed
    // and angle are one observation, not two independent bonuses.
    let motion = &evidence["motion"];
    if motion["detected"].as_bool() == Some(false) {
        out.aspects[1] = Some(5.);
        out.coverage[1]=1.;
    } else if motion["detected"].as_bool() == Some(true) {
        if let (Some(angle), Some(peak)) = (numeric(&motion["angle"]), numeric(&motion["peak"])) {
            if angle >= 25. && peak >= 350. {
                out.aspects[1] = Some((7.7 + 1.45 * ((angle - 25.) / 65.).clamp(0., 1.)
                    + 0.85 * ((peak - 350.) / 900.).clamp(0., 1.)).min(10.));
                out.reasons.insert("flick");
                out.coverage[1]=1.;
            }
        }
    }

    // Difficulty uses only event-backed conditions distinct from the flick,
    // the actual shooting accuracy and the impact flags below. Distance is
    // normalized by weapon range; no motion state is guessed.
    let mut difficult = Vec::new();
    let death_air=flag(&d["attackerinair"]);
    let shot_air=flag(&evidence["airborne"]);
    let air=if death_air==Some(true) || shot_air==Some(true) { Some(true) } else { death_air.or(shot_air) };
    if let Some(air) = air {
        difficult.push(if air { 8.5f32 } else { 5. });
        if air { out.reasons.insert("airborne"); }
    }
    if sniper(&w) {
        if let Some(no_scope) = flag(&d["noscope"]) {
            difficult.push(if no_scope { 8.8 } else { 5. });
            if no_scope { out.reasons.insert("no-scope"); }
        }
    }
    if !w.is_empty() && !weapon_nonfirearm(&w) {
        if let Some(distance) = numeric(&d["distance"]).filter(|&x| x > 0.) {
            let threshold = if sniper(&w) { 50. } else if shotgun(&w) { 15. } else { 30. };
            let relative = distance / threshold;
            difficult.push((5. + 2.5 * (relative - 0.7).max(0.)).min(9.));
            if relative >= 1.5 { out.reasons.insert("long distance"); }
        }
    }
    if w.contains("knife") || w.contains("bayonet") || w == "taser" {
        difficult.push(8.5);
        out.reasons.insert("knife or taser");
    }
    if let Some(best) = difficult.iter().copied().reduce(f32::max) {
        // Several distinct challenges help a little; a pile of metadata
        // cannot force a perfect rating.
        let extra = difficult.iter().filter(|&&v| v >= 7.5).count().saturating_sub(1) as f32 * 0.4;
        out.aspects[2] = Some((best + extra).min(10.));
        let possible=if sniper(&w) {3.} else if w.is_empty() || weapon_nonfirearm(&w) {1.} else {2.};
        out.coverage[2]=(difficult.len() as f32 / possible).min(1.);
    }

    // Visual impact proxy: no double-awarding clean kills or flicks.
    let mut impact = Vec::new();
    let mut known=0f32;
    if let Some(hs) = flag(&d["headshot"]).filter(|_| !weapon_nonfirearm(&w)) {
        known+=1.;
        // Center-mass sniper kills are expected and do not imply bad style.
        impact.push(if hs { 8.7 } else if sniper(&w) { 6.4 } else { 4.8 });
        if hs { out.reasons.insert("headshot"); }
    }
    for (field, label, value) in [("thrusmoke", "through smoke", 8.1f32), ("attackerblind", "while blind", 8.5)] {
        if let Some(b) = flag(&d[field]) {
            known+=1.;
            if b { impact.push(value); out.reasons.insert(label); }
            else if impact.is_empty() { impact.push(5.); }
        }
    }
    if let Some(penetrated) = numeric(&d["penetrated"]) {
        known+=1.;
        if penetrated > 0. { impact.push(8.7); out.reasons.insert("wallbang"); }
        else if impact.is_empty() { impact.push(5.); }
    }
    if let Some(best) = impact.iter().copied().reduce(f32::max) {
        let extra = impact.iter().filter(|&&v| v >= 8.).count().saturating_sub(1) as f32 * 0.45;
        out.aspects[3] = Some((best + extra).min(10.));
        out.coverage[3]=(known/if weapon_nonfirearm(&w) {3.} else {4.}).min(1.);
    }
    out
}

/// Map identical event identities to one observation. Duplicate or malformed
/// raw event keys are ambiguous rather than double-weighted.
type EventKey = (String, u32, i64, String);
pub(super) struct ScoreIndex<'a> {
    by_id: BTreeMap<EventKey, Option<&'a Value>>,
    rounds: BTreeSet<u32>,
    defuses: BTreeMap<String, Vec<(i64, i64)>>,
}
impl<'a> ScoreIndex<'a> {
    pub(super) fn new(raw: &'a Value) -> Self {
        let mut by_id = BTreeMap::new();
        for d in arr(&raw["events"]) {
            let attacker = sid(&d["attacker_steamid"]);
            let mut victim = sid(&d["user_steamid"]);
            let Some(r) = d["total_rounds_played"].as_u64().and_then(|n| u32::try_from(n).ok()).and_then(|n| n.checked_add(1)) else { continue };
            let t = int(&d["tick"]);
            if victim.is_empty() || victim == "0" {
                let name = d["user_name"].as_str().unwrap_or("");
                let entity = sid(&d["user_userid"]);
                if name.is_empty() && entity.is_empty() { continue; }
                victim = format!("bot:{entity}:{name}");
            }
            if attacker.is_empty() || attacker == "0" || attacker == victim || t <= 0 { continue; }
            by_id.entry((attacker, r, t, victim)).and_modify(|v| *v = None).or_insert(Some(d));
        }
        let rounds = arr(&raw["rounds"]).iter().filter_map(|r| {
            let num = u32::try_from(r["round"].as_u64()?).ok()?;
            // Require known nonempty round roster to make context evidence valid.
            (!arr(&r["players"]).is_empty()).then_some(num)
        }).collect();
        let mut defuses: BTreeMap<String,Vec<(i64,i64)>> = BTreeMap::new();
        for s in arr(&raw["defuseSpans"]) {
            let id = sid(&s["id"]);
            if let (Some(a), Some(b)) = (s["start"].as_i64(), s["end"].as_i64()) {
                if !id.is_empty() && a >= 0 && b > a {
                    defuses.entry(id).or_default().push((a,b));
                }
            }
        }
        for spans in defuses.values_mut() {
            spans.sort_unstable();
            let mut merged: Vec<(i64,i64)> = Vec::new();
            for &(a,b) in spans.iter() {
                if let Some(last) = merged.last_mut().filter(|last| a <= last.1) { last.1 = last.1.max(b); }
                else { merged.push((a,b)); }
            }
            *spans = merged;
        }
        Self { by_id, rounds, defuses }
    }
    fn elapsed(&self, id: &str, a: i64, b: i64) -> f32 {
        if b <= a { return 0.; }
        let span = b.saturating_sub(a);
        let removed = self.defuses.get(id).into_iter().flatten().map(|&(s,e)| {
            b.min(e).saturating_sub(a.max(s)).max(0)
        }).fold(0i64, i64::saturating_add);
        (span.saturating_sub(removed).max(0) as f64 / TICKRATE) as f32
    }
    pub(super) fn score(&self, c: &Clip) -> Option<FragScore> {
        let ticks = if c.raw_ticks.is_empty() { &c.kill_ticks } else { &c.raw_ticks };
        if ticks.is_empty() || c.kills == 0 { return None; }
        let mut picks = BTreeSet::new();
        let mut per = Vec::new();
        for (i,&tick) in ticks.iter().enumerate() {
            let victim = c.victims.get(i).cloned().unwrap_or_default();
            if !picks.insert((tick,victim.clone())) { continue; }
            let key = (c.steamid.clone(), c.round,tick,victim);
            per.push((tick, key.3.clone(), self.by_id.get(&key).copied().flatten().map(event_score).unwrap_or_default()));
        }
        per.sort_by(|a,b| (&a.0,&a.1).cmp(&(&b.0,&b.1)));
        for i in 1..per.len() {
            if per[i-1].1==per[i].1 {continue;}
            if let (Some((a,ay,ap)),Some((b,by,bp)))=(per[i-1].2.view,per[i].2.view) {
                let elapsed=(b-a) as f32/TICKRATE as f32;
                if !(0.08..=0.8).contains(&elapsed) {continue;}
                let (p,q)=(ap.to_radians(),bp.to_radians());
                let delta=(by-ay).to_radians();
                let angle=(p.sin()*q.sin()+p.cos()*q.cos()*delta.cos()).clamp(-1.,1.).acos().to_degrees();
                let velocity=angle/elapsed;
                if angle>=20. && velocity>=90. {
                    // Net direction change between two different lethal shots.
                    // It need not be a continuous flick: award conservatively,
                    // and take max rather than add to the existing angle score.
                    let quality=6.8+1.6*((angle-20.)/70.).clamp(0.,1.)+0.6*((velocity-90.)/450.).clamp(0.,1.);
                    let k=&mut per[i].2;
                    if quality>k.aspects[1].unwrap_or(0.) {
                        k.aspects[1]=Some(quality); k.reasons.insert("target switch");
                        k.coverage[1]=k.coverage[1].max(0.7);
                    }
                }
            }
        }
        let total = per.len().max(c.kills as usize);
        if total == 0 { return None; }
        let mut scores = [None;6];
        let mut observed = [0f32;6];
        let mut reasons = BTreeSet::new();
        let max_misses = per.iter().filter_map(|s| s.2.misses).max();
        let strict = if max_misses.is_some_and(|n| n > 1) { StrictEligibility::Ineligible }
            else if per.iter().filter(|s| s.2.misses.is_some()).count() == total { StrictEligibility::Eligible }
            else { StrictEligibility::Unknown };
        for s in &per { reasons.extend(s.2.reasons.iter().copied()); }
        for a in 0..4 {
            let seen = per.iter().filter_map(|s| s.2.aspects[a]).collect::<Vec<_>>();
            if !seen.is_empty() {
                let avg = seen.iter().sum::<f32>() / seen.len() as f32;
                let best = seen.iter().copied().fold(0.,f32::max);
                // No kill-count multiplier. A flawless solo can outrank an ace.
                scores[a] = Some(0.7 * avg + 0.3 * best);
                observed[a] = per.iter().map(|s| s.2.coverage[a]).sum::<f32>() / total as f32;
            }
        }
        let mut timing = ticks.clone();
        timing.sort_unstable();
        timing.dedup();
        let first = *timing.first()?;
        let last = *timing.last()?;
        if c.start <= first && c.end >= last && first > 0 {
            let lead = self.elapsed(&c.steamid,c.start,first);
            let tail = self.elapsed(&c.steamid,last,c.end);
            // Don't reward unnecessarily tight clips with no visual context;
            // nor penalize reasonable lead/tail simply for a solo frag.
            let edge_loss = ((lead-2.).max(0.)+(tail-2.5).max(0.))*0.8
                + (0.50-lead).max(0.)*2. + (0.35-tail).max(0.)*2.;
            let mut pace = 9.3 - edge_loss;
            if timing.len() > 1 {
                let gaps: Vec<f32> = timing.windows(2).map(|w| self.elapsed(&c.steamid,w[0],w[1])).collect();
                let avg = gaps.iter().sum::<f32>() / gaps.len() as f32;
                let worst = gaps.iter().copied().fold(0.,f32::max);
                // Density normalized per distinct kill interval. A 3K with
                // two long search intervals is not "fast" for having 3 kills.
                let rating = |g:f32| (9.5 - (g-0.8).max(0.)*1.35).clamp(1.,9.5);
                pace = 0.6*rating(avg)+0.4*rating(worst)-edge_loss;
                if worst >= 5. { reasons.insert("long gaps"); }
            }
            if pace >= 8. { reasons.insert("compact clip"); }
            scores[4] = Some(pace.clamp(1.,10.));
            observed[4] = 1.;
        }
        if self.rounds.contains(&c.round) {
            let mut context: f32 = 5.;
            if c.ends_round { context = 7.; reasons.insert("round-ending kill"); }
            if c.clutch > 0 {
                context = context.max((7.2 + c.clutch.min(5) as f32 * 0.5).min(10.));
                reasons.insert("clutch");
            }
            scores[5] = Some(context);
            observed[5] = 1.;
        }
        let weight = observed.iter().zip(WEIGHTS).map(|(x,w)| x*w).sum::<f32>();
        if weight <= 0. { return None; }
        let sum = scores.iter().zip(observed).zip(WEIGHTS).map(|((v,o),w)| v.unwrap_or(0.)*o*w).sum::<f32>();
        Some(FragScore {
            overall: tenth(sum/weight), cleanliness: scores[0].map(tenth), mechanics:scores[1].map(tenth),
            difficulty:scores[2].map(tenth),spectacle:scores[3].map(tenth),pace:scores[4].map(tenth),context:scores[5].map(tenth),
            coverage: weight.round().clamp(0.,100.) as u8,max_confirmed_misses:max_misses,strict,
            reasons: reasons.into_iter().map(str::to_string).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn d(t:i64,victim:&str,misses:u32) -> Value {
        json!({"tick":t,"total_rounds_played":0,"attacker_steamid":"1","user_steamid":victim,
            "weapon":"ak47","headshot":true,"attackerinair":false,"penetrated":0,"thrusmoke":false,
            "attackerblind":false,"distance":18.,
            "fraglight_highlight":{"oneShotOneKill":misses==0},
            "fraglight_score":{"engagement":{"shots":misses+1,"hits":1,"misses":misses},
                "motion":{"detected":true,"angle":65.,"peak":920.},"airborne":false}})
    }
    fn raw(deaths: Vec<Value>) -> Value {
        json!({"events":deaths,"rounds":[{"round":1,"start":1,"players":[{"id":"1"}]}]})
    }
    fn clip(ticks:&[i64],victims:&[&str]) -> Clip {
        Clip { steamid:"1".into(),round:1,start:ticks[0]-96,end:ticks[ticks.len()-1]+128,
            kills:ticks.len() as u32,raw_ticks:ticks.to_vec(),kill_ticks:ticks.to_vec(),
            victims:victims.iter().map(|x|x.to_string()).collect(),..Clip::default() }
    }
    #[test]
    fn deterministic_weights_and_strict_eligibility() {
        let r=raw(vec![d(200,"2",0),d(280,"3",2)]);
        let idx=ScoreIndex::new(&r);
        let c=clip(&[200],&["2"]);
        let s=idx.score(&c).unwrap();
        assert_eq!(s.coverage,100);
        assert_eq!(s.strict,StrictEligibility::Eligible);
        assert_eq!(s.max_confirmed_misses,Some(0));
        assert_eq!(s.cleanliness,Some(10.));
        assert_eq!(idx.score(&c),Some(s.clone()));
        let sum=s.cleanliness.unwrap()*0.25+s.mechanics.unwrap()*0.20
            +s.difficulty.unwrap()*0.15+s.spectacle.unwrap()*0.15+s.pace.unwrap()*0.20+s.context.unwrap()*0.05;
        // Individual display components round; overall uses unrounded values.
        assert!((s.overall-sum).abs()<=0.11);
        let bad=idx.score(&clip(&[280],&["3"])).unwrap();
        assert_eq!(bad.strict,StrictEligibility::Ineligible);
        assert!(bad.overall<s.overall);
        let pair=idx.score(&clip(&[200,280],&["2","3"])).unwrap();
        assert_eq!(pair.strict,StrictEligibility::Ineligible);
        assert_eq!(pair.max_confirmed_misses,Some(2));
        assert!(pair.cleanliness.unwrap()<s.cleanliness.unwrap());
        assert!(pair.overall < s.overall);
        let packed=serde_json::to_value(&s).unwrap();
        assert_eq!(packed["strict"],"eligible");
        assert_eq!(serde_json::from_value::<FragScore>(packed).unwrap(),s);
    }
    #[test]
    fn missing_is_not_zero_or_pass_and_partial_coverage_declines() {
        let mut unknown=d(280,"3",0);
        unknown.as_object_mut().unwrap().remove("fraglight_score");
        unknown.as_object_mut().unwrap().remove("fraglight_highlight");
        unknown.as_object_mut().unwrap().remove("headshot");
        let r=raw(vec![d(200,"2",0),unknown]);
        let idx=ScoreIndex::new(&r);
        let only=idx.score(&clip(&[280],&["3"])).unwrap();
        assert_eq!(only.strict,StrictEligibility::Unknown);
        assert_eq!(only.max_confirmed_misses,None);
        assert!(only.coverage<65);
        assert_eq!(only.cleanliness,None);
        let pair=idx.score(&clip(&[200,280],&["2","3"])).unwrap();
        assert_eq!(pair.strict,StrictEligibility::Unknown);
        assert!(pair.coverage<100);
        let mut dup=d(200,"2",0); dup["headshot"]=json!(false);
        let r2=raw(vec![d(200,"2",0),dup]);
        let ambiguous=ScoreIndex::new(&r2).score(&clip(&[200],&["2"])).unwrap();
        assert_eq!(ambiguous.strict,StrictEligibility::Unknown);
        assert!(ambiguous.coverage<=25);
    }
    #[test]
    fn pace_is_normalized_and_ignores_only_own_confirmed_defuse_interval() {
        let events=vec![d(200,"2",0),d(840,"3",0)];
        let r=raw(events.clone());
        let c=clip(&[200,840],&["2","3"]);
        let slow=ScoreIndex::new(&r).score(&c).unwrap();
        assert!(slow.pace.unwrap()<4.);
        let mut r=raw(events);
        r["defuseSpans"]=json!([{"id":"9","start":210,"end":830}]);
        assert_eq!(ScoreIndex::new(&r).score(&c).unwrap().pace,slow.pace);
        r["defuseSpans"]=json!([{"id":"1","start":210,"end":500},{"id":"1","start":450,"end":830}]);
        let short=ScoreIndex::new(&r).score(&c).unwrap();
        assert!(short.pace.unwrap()>8.);
        let no_kill=Clip::default();
        assert_eq!(ScoreIndex::new(&r).score(&no_kill),None);
    }
    #[test]
    fn observed_fast_target_change_does_not_stack_with_flick() {
        let mut a=d(200,"2",0);
        a["fraglight_score"]["motion"]=json!({"detected":false});
        a["fraglight_score"]["view"]=json!({"tick":200,"yaw":179.,"pitch":0.});
        let mut b=d(216,"3",0);
        b["fraglight_score"]["motion"]=json!({"detected":false});
        b["fraglight_score"]["view"]=json!({"tick":216,"yaw":-130.,"pitch":0.});
        let normal=raw(vec![a.clone(),b.clone()]);
        let c=clip(&[200,216],&["2","3"]);
        let score=ScoreIndex::new(&normal).score(&c).unwrap();
        assert!(score.mechanics.unwrap()>5.);
        assert!(score.reasons.contains(&"target switch".into()));
        b["fraglight_score"]["motion"]=json!({"detected":true,"angle":100.,"peak":1500.});
        let with_flick=raw(vec![a,b]);
        let flick=ScoreIndex::new(&with_flick).score(&c).unwrap();
        assert!(!flick.reasons.contains(&"target switch".into()));
        assert!(flick.mechanics.unwrap()<=10.);
    }
    #[test]
    fn integrates_group_and_individual_scores_without_legacy_score_change() {
        let mut raw=raw(vec![d(200,"2",0),d(280,"3",2)]);
        raw["rounds"][0]["players"]=json!([{"id":"1","team":2},{"id":"2","team":3},{"id":"3","team":3}]);
        raw["events"][0]["attacker_team_num"]=json!(2);
        raw["events"][1]["attacker_team_num"]=json!(2);
        raw["events"][0]["user_team_num"]=json!(3);
        raw["events"][1]["user_team_num"]=json!(3);
        let parsed=super::super::from_raw("fixture", &raw,1.5,2.);
        assert_eq!(parsed.single_kills.len(),2);
        assert!(parsed.single_kills.iter().all(|k|k.clip.frag_score.is_some()));
        assert_eq!(parsed.clips.len(),1);
        assert_eq!(parsed.clips[0].frag_score.as_ref().unwrap().strict,StrictEligibility::Ineligible);
        // Existing points remain independent from new aesthetics.
        let legacy=super::super::build_moments(&raw,1.5,2.);
        assert_eq!(parsed.clips[0].score,legacy[0].score);
    }
}

// A reel built from several demos: moments picked in a demo that was later switched away from are
// rendered together with the current ones, in one video and one CS2 session (render.rs moves on to
// the next demo by itself). So each moment stores everything the render needs without its demo
// loaded: player slot, roster (victims for replays, voice mask) and hits. Saved to data_dir/reel.json.
use crate::demo::{Clip, Hurt, Member, Parsed};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const TICK: i64 = 64;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub demo: String,
    /// Optional for older saved reels. Never infer this from a changed file.
    pub source_stamp: Option<crate::demo::DemoStamp>,
    /// Effective basket rows with incompatible raw provenance cannot supply a frame.
    #[serde(default)]
    pub frame_identity_uncertain: bool,
    pub title: String,
    pub map: String,
    pub player: String,
    /// Real weapons associated with the selected kill events (empty on legacy entries).
    pub weapons: Vec<String>,
    pub slot: u32,
    pub roster: Vec<Member>,
    pub hurts: Vec<Hurt>,
    pub clip: Clip,
    pub added_at: u64,
}

fn file() -> PathBuf {
    crate::util::data_dir().join("reel.json")
}

pub fn load() -> Vec<Entry> {
    std::fs::read_to_string(file())
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<Entry>>(&s).ok())
        .map(|v| v.into_iter().filter(|e| !e.demo.is_empty()).collect())
        .unwrap_or_default()
}

pub fn save(list: &[Entry]) -> Result<(), String> {
    let p = file();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    std::fs::write(p, serde_json::to_string(list).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Compact render-ready candidates for the selected POV of a bulk-loaded
/// demo. Keep these after the heavyweight parsed editor is evicted, so
/// Best All can form the actual reel without another parser invocation.
/// This function does not modify existing choices or save anything.
pub fn best_entries(p: &Parsed, player: &str, title: &str, map: &str) -> Vec<Entry> {
    let rounds = crate::demo::best_rounds(p, player);
    let mut clips: Vec<_> = p.clips.iter().filter(|c| c.steamid == player && rounds.contains(&c.round)).collect();
    clips.sort_by_key(|c| (c.round, c.start));
    clips.into_iter().filter_map(|clip| entry(p,clip,title,map)).collect()
}

/// A moment of the open demo, with everything the render needs once the demo is closed.
pub fn entry(p: &Parsed, clip: &Clip, title: &str, map: &str) -> Option<Entry> {
    let slot = p.players.iter().find(|x| x.id == clip.steamid).and_then(|x| x.slot).filter(|s| (1..=10).contains(s))?;
        // some slack: the trim setting may widen the clip a little
    let (lo, hi) = if let (Some(b), Some(id)) = (clip.single_bounds, clip.single_id()) {
        (b.start.max(id.tick - 30 * TICK), b.end.unwrap_or(id.tick + 30 * TICK).min(id.tick + 30 * TICK))
    } else { (clip.start - 10 * TICK, clip.end + 10 * TICK) };
    let ids = if clip.kind=="single" {clip.single_ids()} else {crate::demo::covered_single_ids(p,clip)};
    let mut weapons: Vec<String> = p.single_kills.iter().filter(|k| k.clip.steamid==clip.steamid && ids.contains(&k.id) && !k.weapon.is_empty())
        .map(|k|k.weapon.trim_start_matches("weapon_").to_string()).collect();
    weapons.sort(); weapons.dedup();
    Some(Entry {
        demo: p.path.clone(),
        source_stamp: p.source_stamp.clone(),
        frame_identity_uncertain: false,
        title: title.to_string(),
        map: map.to_string(),
        player: p.players.iter().find(|x| x.id == clip.steamid).map(|x| x.name.clone()).unwrap_or_else(|| clip.name.clone()),
        weapons,
        slot,
        roster: p.roster.iter().filter(|m| m.slot > 0).cloned().collect(),
        hurts: p.hurts.iter().filter(|h| h.steamid == clip.steamid && clip.victims.contains(&h.victim) && h.tick >= lo && h.tick <= hi).cloned().collect(),
        clip: clip.clone(),
        added_at: now(),
    })
}



#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::{DemoStamp, Player};

    #[test]
    fn archive_bulk_best_entries_match_existing_best_and_preserve_manual_picks() {
        let group = |sid: &str, round: u32, kind: &str, score: u32| Clip {
            steamid:sid.into(),round,kind:kind.into(),score,start:round as i64*1000,
            end:round as i64*1000+300,kill_ticks:vec![round as i64*1000+100],
            raw_ticks:vec![round as i64*1000+100],victims:vec!["v".into()],kills:1,
            ..Default::default()
        };
        let stamp=DemoStamp {canonical:PathBuf::from("fixture.dem"),size:64,
            modified:std::time::UNIX_EPOCH,created:None};
        let p=Parsed {path:"fixture.dem".into(),source_stamp:Some(stamp.clone()),players:vec![
                Player{id:"1".into(),name:"Own POV".into(),slot:Some(4),..Default::default()},
                Player{id:"9".into(),name:"Other POV".into(),slot:Some(7),..Default::default()},
            ],clips:vec![group("1",3,"multi",45),group("1",1,"ace",2),
                group("1",2,"clutch",3),group("1",4,"multi",44),group("9",5,"multi",99)],
            ..Default::default()};
        assert_eq!(crate::demo::best_rounds(&p,"1").into_iter().collect::<Vec<_>>(),vec![1,2,3]);
        let best=best_entries(&p,"1","Archive title","de_test");
        assert_eq!(best.iter().map(|e|e.clip.round).collect::<Vec<_>>(),vec![1,2,3]);
        assert!(best.iter().all(|e| e.slot==4 && e.player=="Own POV"
            && e.title=="Archive title" && e.map=="de_test" && e.source_stamp.as_ref()==Some(&stamp)));
        let others=best_entries(&p,"9","Other","de_test");
        assert_eq!(others.len(),1);
        assert_eq!(others[0].slot,7);
        let manual=Clip {kind:"single".into(), ..group("1",4,"single",1)};
        let duplicate=Clip {kind:"single".into(), ..group("1",1,"single",1)};
        let mut picks=vec![manual,duplicate];
        picks.extend(best.iter().map(|e|e.clip.clone()));
        let effective=crate::job::normalize_selected_clips("1",picks);
        assert_eq!(effective.len(),4);
        assert!(effective.iter().any(|c|c.round==4 && c.kind=="single"));
        assert_eq!(effective.iter().filter(|c|c.round==1).count(),1);
        assert_eq!(p.clips.len(),5);
    }
}


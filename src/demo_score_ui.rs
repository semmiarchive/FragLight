//! Frag Score presentation and compact per-POV candidates for the global ranking.
use super::*;
use iced::widget::column;
use clipforge_core::demo::{FragScore, StrictEligibility};

const PAGE_LEN: usize = 20;
const PROVISIONAL: u8 = 65;
const HV_RANK: u32 = 200_000;
const HV_DETAILS: u32 = 210_000;
const HV_SOLO_DETAILS: u32 = 220_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ScoreMin(pub u8);
impl std::fmt::Display for ScoreMin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0 == 0 { f.write_str(t!("Any rating")) }
        else { write!(f, "≥ {}.0/10", self.0) }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Scope {
    #[default]
    All,
    Solo,
    Group,
}
impl std::fmt::Display for Scope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::All => t!("Groups and frags"),
            Self::Solo => t!("Individual frags"),
            Self::Group => t!("Grouped moments"),
        })
    }
}
impl Scope {
    fn shows(self, c: &Clip) -> bool {
        self == Self::All || (self == Self::Solo) == (c.kind == "single")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScoreKey {
    demo: String,
    round: u32,
    start: i64,
    single: Option<KillId>,
}
impl ScoreKey {
    pub(super) fn new(path: &str, c: &Clip) -> Self {
        Self { demo: normalized_demo_path(path), round: c.round, start: c.start, single: c.single_id() }
    }
}

#[derive(Clone, Debug)]
pub(super) struct RankedCandidate {
    pub(super) entry: reel::Entry,
    ids: BTreeSet<KillId>,
}
impl RankedCandidate {
    fn clip(&self) -> &Clip { &self.entry.clip }
}

pub(super) fn candidates(p: &Parsed, player: &str, title: &str, map: &str) -> Vec<RankedCandidate> {
    let groups = p.clips.iter().filter(|c| c.steamid == player).map(|c| {
        (c, demo::covered_single_ids(p, c).into_iter().collect::<BTreeSet<_>>())
    });
    let solos = p.single_kills.iter().filter(|k| k.clip.steamid == player)
        .map(|k| (&k.clip, BTreeSet::from([k.id.clone()])));
    groups.chain(solos).filter_map(|(clip, ids)| {
        reel::entry(p, clip, title, map).map(|entry| RankedCandidate { entry, ids })
    }).collect()
}

fn valid_score(c: &Clip) -> Option<&FragScore> {
    c.frag_score.as_ref().filter(|s| s.overall.is_finite() && (1.0..=10.0).contains(&s.overall))
}
pub(super) fn shown_score(c: &Clip, min: ScoreMin) -> bool {
    min.0 == 0 || valid_score(c).is_some_and(|s| s.overall >= f32::from(min.0))
}
pub(super) fn strict_ok(c: &Clip, strict: bool) -> bool {
    !strict || valid_score(c).is_some_and(|s| s.strict == StrictEligibility::Eligible)
}
fn auto_ranked(c: &Clip, min: ScoreMin, strict: bool) -> bool {
    valid_score(c).is_some_and(|s| s.coverage >= PROVISIONAL && s.overall >= f32::from(if min.0 == 0 { 8 } else { min.0 })) && strict_ok(c, strict)
}

fn rank_class(c: &Clip) -> u8 {
    valid_score(c).map_or(0, |s| if s.coverage >= PROVISIONAL { 2 } else { 1 })
}
pub(super) fn rank_cmp(a: &Clip, b: &Clip) -> std::cmp::Ordering {
    rank_class(b).cmp(&rank_class(a))
        .then_with(|| valid_score(b).map_or(0.0, |s| s.overall).total_cmp(&valid_score(a).map_or(0.0, |s| s.overall)))
        .then_with(|| valid_score(b).map_or(0, |s| s.coverage).cmp(&valid_score(a).map_or(0, |s| s.coverage)))
        .then_with(|| if rank_class(a)==0 && rank_class(b)==0 { b.score.cmp(&a.score) } else { std::cmp::Ordering::Equal })
        .then_with(|| a.round.cmp(&b.round))
        .then_with(|| a.start.cmp(&b.start))
        .then_with(|| a.single_id().cmp(&b.single_id()))
}

// A ranked candidate may be grouped or solo. Match exact events including
// collateral victims (one recording tick), preserve the user's partial picks,
// and don't promote a solo into a lower-ranked grouped clip.
pub(super) fn add_ranked(
    choice: &mut EditorChoice, best: &LoadedBest, min: ScoreMin, strict: bool, scope: Scope,
) -> (Vec<reel::Entry>, usize) {
    if choice.player != best.player { return (Vec::new(), 0); }
    let mut ranked: Vec<_> = best.ranked.iter()
        .filter(|r| scope.shows(r.clip()) && auto_ranked(r.clip(), min, strict)).collect();
    ranked.sort_by(|a,b| rank_cmp(a.clip(),b.clip()));
    let mut result = Vec::new();
    let mut kept = 0;
    for r in ranked {
        let c = r.clip();
        if let Some(id) = c.single_id() {
            if choice.individual.picked.iter().any(|k| k.round == id.round && k.tick == id.tick)
                || (choice.picked.contains(&id.round) && best.covered.get(&id.round)
                    .is_some_and(|ids| ids.iter().any(|k| k.tick == id.tick))) { continue; }
            // Same-tick peers cannot be cut apart. Keep them together, never
            // bypass an unknown/failed strict check through a sibling.
            let peers: Vec<_> = best.ranked.iter().filter(|candidate|
                candidate.clip().single_id().is_some_and(|other| other.round == id.round && other.tick == id.tick)).collect();
            if peers.iter().any(|peer| !strict_ok(peer.clip(), strict)) { kept += 1; continue; }
            for peer in peers {
                for peer_id in &peer.ids { choice.individual.picked.insert(peer_id.clone()); }
                result.push(peer.entry.clone());
            }
        } else {
            if choice.picked.contains(&c.round) { continue; }
            let partial = choice.individual.picked.iter().any(|k|
                r.ids.iter().any(|id| id.round == k.round && id.tick == k.tick));
            if partial { kept += 1; continue; }
            choice.picked.insert(c.round);
            choice.group_signatures.insert(c.round, (c.kill_ticks.clone(), c.victims.clone()));
            result.push(r.entry.clone());
        }
    }
    if !result.is_empty() {
        choice.group_picks_explicit = true;
        choice.touched = true;
    }
    (result, kept)
}

pub(super) fn ranked_list(d: &DemoUi) -> Vec<&RankedCandidate> {
    let mut all: Vec<_> = d.ordered_paths().into_iter()
        .filter_map(|p| d.loaded_best.get(&d.key(&p)))
        .flat_map(|best| best.ranked.iter())
        .filter(|r| d.score_scope.shows(r.clip()) && shown_score(r.clip(), d.score_min))
        .collect();
    all.sort_by(|a,b| rank_cmp(a.clip(),b.clip())
        .then_with(|| d.order_rank(&a.entry.demo).cmp(&d.order_rank(&b.entry.demo))));
    all
}

fn picked_state(d: &DemoUi, candidate: &RankedCandidate) -> GroupPick {
    let path=&candidate.entry.demo;
    let key=d.key(path);
    let Some(best)=d.loaded_best.get(&key) else {return GroupPick::None};
    let (groups,individual)=if d.current_path().is_some_and(|p|d.key(p)==key) {
        (&d.picked,&d.individual)
    } else if let Some(editor)=d.cache.iter().find(|e|e.key==key && e.matches(Some(&best.stamp))) {
        (&editor.choice.picked,&editor.choice.individual)
    } else if let Some((_,choice))=d.remembered_choices.get(&key).filter(|(stamp,_)|stamp==&best.stamp) {
        (&choice.picked,&choice.individual)
    } else {return GroupPick::None};
    let c=candidate.clip();
    if c.kind!="single" && groups.contains(&c.round) {return GroupPick::Full;}
    let selected=candidate.ids.iter().filter(|id|
        individual.picked.iter().any(|k|k.round==id.round && k.tick==id.tick) ||
        (groups.contains(&id.round) && best.covered.get(&id.round).is_some_and(|ids|ids.contains(id)))).count();
    if selected==0 {GroupPick::None} else if selected==candidate.ids.len() {GroupPick::Full} else {GroupPick::Partial}
}

fn score_label(c: &Clip) -> String {
    valid_score(c).map_or("—/10".into(), |s| format!("{}{:.1}/10", if s.coverage<PROVISIONAL {"~"} else {""}, s.overall))
}
fn score_color(c: &Clip) -> Color {
    valid_score(c).map_or(col(DIM), |s| {
        if s.coverage < PROVISIONAL { col(DIM) }
        else if s.overall >= 9.0 { col(ACC) }
        else if s.overall >= 8.0 { col(TEAL) }
        else if s.overall >= 6.0 { col(TEXT) }
        else { col(DIM) }
    })
}
pub(super) fn score_badge<'a>(c: &Clip) -> Element<'a, Msg> {
    let color = score_color(c);
    container(text(score_label(c)).font(MONO_B).size(12.5).color(color))
        .padding([3,6]).style(move |_| container::Style {
            background: Some(Background::Color(fade(color, 0.06))),
            border: Border {color:fade(color,0.35),width:1.0,radius:5.0.into()}, ..Default::default()
        }).into()
}
pub(super) fn score_fraction(c: &Clip) -> f32 {
    valid_score(c).map_or(0.0, |s| (s.overall / 10.0).clamp(0.0,1.0))
}
fn confidence(s: &FragScore) -> &'static str {
    if s.coverage >= 85 { t!("High confidence") }
    else if s.coverage >= PROVISIONAL { t!("Medium confidence") }
    else { t!("Provisional rating") }
}
fn strict_label(s: &FragScore) -> &'static str {
    match s.strict {
        StrictEligibility::Eligible => t!("Strict: eligible"),
        StrictEligibility::Ineligible => t!("Strict: too many misses"),
        StrictEligibility::Unknown => t!("Strict: insufficient data"),
    }
}

pub(super) fn score_breakdown<'a>(c: &Clip) -> Element<'a, Msg> {
    let Some(s) = valid_score(c) else {
        return text(t!("Rating unavailable: demo evidence is missing.")).size(11).color(col(DIM)).into();
    };
    let rows = [
        (t!("Cleanliness"), 25, s.cleanliness),
        (t!("Mechanics"), 20, s.mechanics),
        (t!("Difficulty"), 15, s.difficulty),
        (t!("Spectacle"), 15, s.spectacle),
        (t!("Pace"), 20, s.pace),
        (t!("Context"), 5, s.context),
    ];
    let mut body = column![text(format!("{} · {}%", confidence(s), s.coverage))
        .font(MONO_B).size(11).color(score_color(c))].spacing(5);
    for (label, weight, rating) in rows {
        let rating = rating.filter(|v| v.is_finite() && (1.0..=10.0).contains(v));
        let frac = rating.map_or(0.0, |v| v / 10.0);
        let color = if rating.is_some() { col(ACC) } else { col(LINE) };
        let meter = container(row![
            container(Space::new()).width(Length::FillPortion((frac*1000.0) as u16 + 1)).height(4).style(move |_| crate::bg(color)),
            Space::new().width(Length::FillPortion(((1.0-frac)*1000.0) as u16 + 1)),
        ]).height(4).width(Length::Fill).style(|_| crate::bg(col(LINE)));
        body = body.push(row![
            text(format!("{label} {weight}%")).size(10.5).color(col(DIM)).width(118),
            meter,
            text(rating.map_or("—".into(), |v|format!("{v:.1}"))).font(MONO).size(10.5).color(col(TEXT)).width(31),
        ].spacing(5).align_y(iced::Alignment::Center));
    }
    body = body.push(text(strict_label(s)).size(11).color(if s.strict == StrictEligibility::Ineligible {col(RED)} else {col(DIM)}));
    if let Some(n) = s.max_confirmed_misses {
        body = body.push(text(t!("Max confirmed misses: {n}",n)).size(11).color(col(DIM)));
    }
    if !s.reasons.is_empty() {
        let reasons = s.reasons.iter().map(|r| clipforge_core::i18n::tr_any(r)).collect::<Vec<_>>().join(" · ");
        body = body.push(text(reasons).size(11).color(col(DIM)));
    }
    container(body).padding([7,6]).width(Length::Fill).style(|_| container::Style {
        background: Some(Background::Color(white(0.035))), border: Border {radius: 6.0.into(), ..Default::default()}, ..Default::default()
    }).into()
}

impl App {
    pub(super) fn score_details_btn<'a>(&self, c: &Clip, path: &str, index: u32, individual: bool) -> Element<'a,Msg> {
        let key = ScoreKey::new(path,c);
        let opened = self.demo.score_expanded.as_ref() == Some(&key);
        self.chip_btn(H::Dm(if individual { HV_SOLO_DETAILS + index } else { HV_DETAILS + index }),
            if opened {t!("Hide rating")} else {t!("Rating details")},Msg::Demo(DMsg::ScoreDetails(key)))
    }

    pub(super) fn score_controls(&self) -> Element<'_,Msg> {
        let d = &self.demo;
        row![
            text(t!("Frag Score")).font(UI_M).size(13.5).color(col(TEXT)),
            pick_list(vec![ScoreMin(0),ScoreMin(5),ScoreMin(6),ScoreMin(7),ScoreMin(8),ScoreMin(9)],
                Some(d.score_min), |min|Msg::Demo(DMsg::ScoreMinimum(min))).width(155).padding([7,10]),
            checkbox(d.score_strict).label(t!("Strict montage")).size(18)
                .on_toggle(|strict|Msg::Demo(DMsg::ScoreStrict(strict))),
        ].spacing(8).align_y(iced::Alignment::Center).into()
    }

    pub(super) fn global_score_card(&self) -> Element<'_,Msg> {
        let d = &self.demo;
        let mut body = column![row![
            self.chip_btn(H::Dm(HV_RANK), if d.score_global {t!("Hide global ranking")} else {t!("Rank all loaded demos")},
                Msg::Demo(DMsg::ScoreGlobal(!d.score_global))),
            space::horizontal(),
            text(t!("Frag Score")).font(MONO_B).size(12).color(col(ACC)),
        ].spacing(8).align_y(iced::Alignment::Center)].spacing(8);
        if d.score_global {
            let entries = ranked_list(d);
            let page_count = entries.len().div_ceil(PAGE_LEN).max(1);
            let page = d.score_page.min(page_count - 1);
            let can_add = !entries.is_empty() && !d.bulk.busy() && d.opening.is_none() && !self.rend.busy_for_selection();
            let min = if d.score_min.0 == 0 {8} else {d.score_min.0};
            body = body.push(self.score_controls()).push(row![
                pick_list(vec![Scope::All,Scope::Solo,Scope::Group],Some(d.score_scope),|scope|Msg::Demo(DMsg::ScoreScope(scope))).width(190).padding([7,10]),
                self.chip_btn(H::Dm(HV_RANK+1),t!("Add ranked moments"),
                    if can_add { Msg::Demo(DMsg::AddRankedLoaded) } else { Msg::Nop }),
                text(t!("Auto: ≥{min}/10",min)).font(MONO).size(12).color(col(DIM)),
            ].spacing(8).align_y(iced::Alignment::Center));
            body = body.push(text(t!("Scores estimate highlight quality from demo events. Ratings below 65% evidence are provisional; strict automatic selection requires confirmed ≤1 miss. Filters never erase manual picks.")).size(11.5).color(col(DIM)));
            body = body.push(text(t!("Auto selection follows score order, prevents overlapping kills and keeps existing manual picks. Recording keeps the reel order.")).size(11.5).color(col(DIM)));
            if entries.is_empty() { body=body.push(text(t!("No rated moments match the filter.")).size(13).color(col(DIM))); }
            for (i,candidate) in entries.iter().skip(page*PAGE_LEN).take(PAGE_LEN).enumerate() {
                let e = &candidate.entry;
                let c = candidate.clip();
                let key = ScoreKey::new(&e.demo,c);
                let state=picked_state(d,candidate);
                let mut line = column![row![
                    text(format!("{:02}", page*PAGE_LEN+i+1)).font(MONO).size(12).color(col(DIM)).width(34),
                    score_badge(c),
                    column![
                        text(format!("{} · {}",e.title,e.player)).font(UI_M).size(12.5).color(col(TEXT)),
                        text(format!("R{:02} · {} · {} K",c.round,demo_tick_time(c.start),c.kills)).font(MONO).size(11).color(col(DIM)),
                    ].spacing(3).width(Length::Fill),
                    column![
                        text(if c.kind == "single" {t!("Solo")} else {t!("Grouped moment")}).size(11.5).color(col(DIM)),
                        text(match state {GroupPick::Full=>t!("Selected"), GroupPick::Partial=>t!("Some frags selected"), GroupPick::None=>""}).size(10.5).color(col(ACC)),
                    ].spacing(3),
                    self.chip_btn(H::Dm(HV_RANK+20+i as u32*2),t!("Rating details"), Msg::Demo(DMsg::ScoreDetails(key.clone()))),
                    self.chip_btn(H::Dm(HV_RANK+21+i as u32*2),t!("Open demo"), Msg::Demo(DMsg::Open(e.demo.clone()))),
                ].spacing(8).align_y(iced::Alignment::Center)].spacing(5);
                if d.score_expanded.as_ref() == Some(&key) { line=line.push(score_breakdown(c)); }
                body=body.push(container(line).padding([7,9]).width(Length::Fill).style(|_|container::Style{
                    background:Some(Background::Color(white(0.025))), border:Border{color:col(LINE),width:1.,radius:7.0.into()}, ..Default::default()
                }));
            }
            if page_count > 1 {
                body=body.push(row![
                    self.chip_btn(H::Dm(HV_RANK+2),t!("Previous page"),if page>0 {Msg::Demo(DMsg::ScorePage(page-1))} else {Msg::Nop}),
                    text(format!("{} / {}",page+1,page_count)).font(MONO).size(12).color(col(DIM)),
                    self.chip_btn(H::Dm(HV_RANK+3),t!("Next page"),if page+1<page_count {Msg::Demo(DMsg::ScorePage(page+1))} else {Msg::Nop}),
                ].spacing(8).align_y(iced::Alignment::Center));
            }
        }
        self.card(t!("Frag Score ranking"), t!("All loaded demos").to_string(), body, Length::Fill)
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::PathBuf,time::{Duration,UNIX_EPOCH}};
    fn rating(overall:f32,coverage:u8,strict:StrictEligibility)->FragScore {
        FragScore {
            overall,coverage,strict,cleanliness:Some(overall),mechanics:Some(overall),
            difficulty:Some(overall),spectacle:Some(overall),pace:Some(overall),context:Some(overall),
            max_confirmed_misses:match strict {StrictEligibility::Eligible=>Some(1),StrictEligibility::Ineligible=>Some(2),StrictEligibility::Unknown=>None},
            reasons:vec![],
        }
    }
    fn scored(player:&str,round:u32,ticks:&[i64],victims:&[&str],overall:f32,coverage:u8,strict:StrictEligibility,group:bool)->Clip {
        Clip {steamid:player.into(),round,kills:ticks.len() as u32,kind:(if group {"multi"}else{"single"}).into(),
            start:ticks[0]-20,end:ticks[ticks.len()-1]+20,kill_ticks:ticks.to_vec(),raw_ticks:ticks.to_vec(),
            victims:victims.iter().map(|x|x.to_string()).collect(),score:if group {90}else{2},
            frag_score:Some(rating(overall,coverage,strict)), ..Default::default()}
    }
    fn solo(c:Clip)->KillMoment {
        KillMoment {id:c.single_id().unwrap(),victim_name:"victim".into(),weapon:"ak47".into(),clip:c}
    }
    fn stamp(path:&str,v:u64)->DemoStamp{
        DemoStamp {canonical:PathBuf::from(path),size:v+1000,modified:UNIX_EPOCH+Duration::from_secs(v),created:None}
    }
    fn model(path:&str,v:u64,quality:f32)->demo::ArchiveLoaded {
        let stamp=stamp(path,v);
        let mut clips=vec![];
        let mut singles=vec![];
        for p in ["me","other"] {
            let q=if p=="me"{quality}else{10.0};
            clips.push(scored(p,1,&[100,200],&["a","b"],q-1.,100,StrictEligibility::Eligible,true));
            singles.push(solo(scored(p,1,&[100],&["a"],q,100,StrictEligibility::Eligible,false)));
            singles.push(solo(scored(p,1,&[200],&["b"],q-2.,100,StrictEligibility::Eligible,false)));
            clips.push(scored(p,2,&[400,500],&["c","d"],q,100,StrictEligibility::Ineligible,true));
            singles.push(solo(scored(p,2,&[400],&["c"],q,100,StrictEligibility::Unknown,false)));
            singles.push(solo(scored(p,2,&[500],&["d"],q,60,StrictEligibility::Eligible,false)));
        }
        let parsed=Parsed {path:path.into(),size:stamp.size,max_round:2,source_stamp:Some(stamp.clone()),clips,single_kills:singles,
            players:vec![
                demo::Player{id:"me".into(),name:"Me".into(),slot:Some(1),kills:4},
                demo::Player{id:"other".into(),name:"Other".into(),slot:Some(2),kills:4},
            ],..Default::default()};
        demo::ArchiveLoaded{parsed,stamp,info:None}
    }
    fn item(path:&str)->archive::Demo{
        archive::Demo{path:path.into(),file:file_name(path).into(),title:String::new(),size:1000,clips:None,info:None,added_at:0,opened_at:0}
    }

    #[test]
    fn ranking_requires_evidence_and_has_no_multikill_bonus() {
        let solo=scored("me",1,&[120],&["a"],9.,95,StrictEligibility::Eligible,false);
        let group=scored("me",1,&[120,180],&["a","b"],8.,95,StrictEligibility::Eligible,true);
        let provisional=scored("me",1,&[120],&["a"],10.,50,StrictEligibility::Eligible,false);
        let unknown=Clip{frag_score:None,..solo.clone()};
        assert!(rank_cmp(&solo,&group).is_lt());
        assert!(rank_cmp(&group,&provisional).is_lt());
        assert!(rank_cmp(&provisional,&unknown).is_lt());
        assert!(!shown_score(&unknown,ScoreMin(8)));
        assert!(shown_score(&unknown,ScoreMin(0)));
        assert!(!auto_ranked(&provisional,ScoreMin(8),false));
        assert!(!strict_ok(&unknown,true));
        assert!(strict_ok(&unknown,false));
    }
    #[test]
    fn global_ranking_filters_every_demo_by_its_selected_pov_and_score() {
        let mut d=DemoUi::with_reel(vec![],true);
        let a="C:/rank-a.dem"; let b="C:/rank-b.dem";
        d.install_archive_loaded(&item(a),model(a,1,7.5),&["me".into()]).unwrap();
        d.install_archive_loaded(&item(b),model(b,2,9.5),&["me".into()]).unwrap();
        d.score_min=ScoreMin(8);
        d.score_scope=Scope::Solo;
        let entries=ranked_list(&d);
        assert!(entries.iter().all(|r|r.entry.demo==b && r.entry.clip.steamid=="me" && r.entry.clip.kind=="single"));
        assert_eq!(entries.len(),3);
        d.player=Some("other".into());
        d.refresh_active_best("A","");
        let entries=ranked_list(&d);
        assert!(entries.iter().any(|r|r.entry.demo==a && r.entry.clip.steamid=="other"));
        assert!(!entries.iter().any(|r|r.entry.demo==a && r.entry.clip.steamid=="me"));
        assert_eq!(entries[0].entry.demo,a);
    }
    #[test]
    fn score_auto_selection_adds_solos_without_duplicating_groups_or_strict_failures() {
        let mut d=DemoUi::with_reel(vec![],true);
        let a="C:/rank-a.dem";
        d.install_archive_loaded(&item(a),model(a,1,9.5),&["me".into()]).unwrap();
        d.score_min=ScoreMin(8);
        d.score_strict=true;
        let key=d.key(a);
        assert_eq!(d.apply_bulk_ranked(&key,&stamp(a,1)).unwrap().0,1);
        assert!(d.picked.is_empty());
        assert_eq!(d.individual.picked.len(),1);
        assert_eq!(d.individual.picked.iter().next().unwrap().tick,100);
        assert_eq!(d.apply_bulk_ranked(&key,&stamp(a,1)).unwrap().0,0);
        // Keep already selected manual score-ineligible frag.
        let manual=d.parsed.as_ref().unwrap().single_kills.iter().find(|k|k.clip.steamid=="me" && k.id.tick==400).unwrap().id.clone();
        d.individual.picked.insert(manual.clone());
        assert_eq!(d.apply_bulk_ranked(&key,&stamp(a,1)).unwrap().0,0);
        assert!(d.individual.picked.contains(&manual));
    }
    #[test]
    fn ranking_survives_heavy_cache_eviction_and_adds_physical_reel_once() {
        let mut d=DemoUi::with_reel(vec![],true);
        for n in 0..12u64 {
            let path=format!("C:/rank{n}.dem");
            d.install_archive_loaded(&item(&path),model(&path,n+1,9.5),&["me".into()]).unwrap();
        }
        let path="C:/rank1.dem";
        let key=d.key(path);
        assert!(d.remembered_choices.contains_key(&key));
        assert!(d.cache.len()<=8);
        d.score_strict=true;
        d.score_min=ScoreMin(8);
        assert!(ranked_list(&d).iter().any(|r|r.entry.demo==path));
        assert_eq!(d.apply_bulk_ranked(&key,&stamp(path,2)).unwrap().0,1);
        assert_eq!(d.apply_bulk_ranked(&key,&stamp(path,2)).unwrap().0,0);
        assert_eq!(d.reel.iter().filter(|e|e.demo==path).count(),1);
        assert!(d.apply_bulk_ranked(&key,&stamp(path,3)).is_none());
    }
    #[test]
    fn legacy_best_strict_filter_does_not_change_manual_selection() {
        let mut d=DemoUi::with_reel(vec![],true);
        let a="C:/rank-a.dem";
        d.install_archive_loaded(&item(a),model(a,1,9.5),&["me".into()]).unwrap();
        assert_eq!(d.best(),BTreeSet::from([1,2]));
        d.picked.insert(2); // manually selected before changing strict mode
        d.score_strict=true;
        assert_eq!(d.best(),BTreeSet::from([1]));
        assert!(d.picked.contains(&2));
    }
}


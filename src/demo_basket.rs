//! Persistent basket of the actual normalized render clips. The raw editor
//! picks remain authoritative; order and thumbnails never replace selection.
use super::*;
use iced::widget::column;
use clipforge_core::{thumbnail, thumbnail_capture};
use clipforge_core::job::ClipOrderKey;
use iced::widget::image;
use std::collections::HashSet;
use std::sync::{Arc,atomic::{AtomicBool,Ordering}};
use std::path::PathBuf;

const PAGE: usize=12;
const HV_BASKET: u32=310_000;

#[derive(Default)]
pub(super) struct BasketUi {
    order: Vec<ClipOrderKey>,
    empty_choices: Vec<(DemoStamp,String)>,
    rows: Vec<reel::Entry>,
    pub(super) page: usize,
    images: HashMap<String, thumbnail::Status>,
    pending: HashSet<String>,
    generate: Option<Arc<AtomicBool>>,
    generating_keys: HashSet<String>,
    note: Option<String>,
    pending_edit: Option<(String,ClipOrderKey,bool)>,
    pub(super) focus_round: Option<u32>,
}
impl BasketUi {
    pub(super) fn load()->Self {
        let order=std::fs::read_to_string(order_file()).ok()
            .and_then(|s|serde_json::from_str(&s).ok()).unwrap_or_default();
        let empty_choices=std::fs::read_to_string(empty_file()).ok()
            .and_then(|s|serde_json::from_str(&s).ok()).unwrap_or_default();
        Self{order,empty_choices,..Self::default()}
    }
    pub(super) fn busy(&self)->bool { self.generate.is_some() }
    pub(super) fn empty_pov(&self,p:&Parsed)->Option<String>{
        let stamp=p.source_stamp.as_ref()?;
        self.empty_choices.iter().find(|(old,id)|old==stamp&&p.players.iter().any(|pl|pl.id==*id))
            .map(|(_,id)|id.clone())
    }
    fn remember_empty(&mut self,stamp:&DemoStamp,pov:&str,empty:bool){
        let same=self.empty_choices.iter().any(|(old,id)|old==stamp&&id==pov);
        let contains=self.empty_choices.iter().any(|(old,_)|old.canonical==stamp.canonical);
        if (empty&&same)||(!empty&&!contains){return;}
        self.empty_choices.retain(|(old,_)|old.canonical!=stamp.canonical);
        if empty{self.empty_choices.push((stamp.clone(),pov.to_string()));}
        let path=empty_file();
        if let Some(dir)=path.parent(){let _=std::fs::create_dir_all(dir);}
        if let Ok(s)=serde_json::to_string(&self.empty_choices){let _=std::fs::write(path,s);}
    }
    fn save_order(&self) {
        let path=order_file();
        if let Some(dir)=path.parent(){let _=std::fs::create_dir_all(dir);}
        if let Ok(s)=serde_json::to_string(&self.order){let _=std::fs::write(path,s);}
    }
}
fn order_file()->PathBuf {clipforge_core::util::data_dir().join("basket-order-r9.json")}
fn empty_file()->PathBuf {clipforge_core::util::data_dir().join("basket-empty-r9.json")}

fn key(e:&reel::Entry)->ClipOrderKey {
    ClipOrderKey::new(&e.demo,e.source_stamp.as_ref(),&e.clip)
}
fn order_rows(rows:&mut [reel::Entry], order:&[ClipOrderKey]) {
    rows.sort_by_key(|e|key(e).rank(order));
}
fn raw_for_target(raw:&[reel::Entry],target:&reel::Entry,settings:&ClipSettings)->(BTreeSet<u32>,BTreeSet<(u32,i64)>) {
    let k=key(target);
    let same_source=|e:&reel::Entry| {
        let other=key(e);
        other.demo==k.demo && other.pov==k.pov
    };
    let same=|e:&reel::Entry| same_source(e)&&e.clip.round==k.round;
    let mut groups=BTreeSet::new();
    let mut ticks=BTreeSet::new();
    if target.clip.kind=="single" {
        for id in target.clip.single_ids(){ticks.insert((id.round,id.tick));}
    } else {
        for group in raw.iter().filter(|e|same(e)&&e.clip.kind!="single"&&key(e)==k) {
            groups.insert(group.clip.round);
            for e in raw.iter().filter(|e|same_source(e)&&e.clip.kind=="single") {
                for id in e.clip.single_ids() {
                    if job::group_covers_kill(&group.clip,&id,settings) || k.events.iter().any(|(tick,_)|*tick==id.tick) {
                        ticks.insert((id.round,id.tick));
                    }
                }
            }
        }
        // Clip padding changes only bounds, not events. Older source keys may
        // have missing victims, but the selected grouped round is unique.
        if groups.is_empty() && raw.iter().any(|e|same(e)&&e.clip.kind!="single") {
            groups.insert(k.round);
            for (tick,_) in &k.events {ticks.insert((k.round,*tick));}
        }
    }
    (groups,ticks)
}

impl DemoUi {
    /// The persisted R6 reel historically held only inactive selections. R9
    /// writes the complete raw selection including the active editor while
    /// keeping the existing internal representation and exact IDs.
    pub(super) fn raw_basket_entries(&self)->Vec<reel::Entry> {
        let mut entries=self.other_reel_entries();
        if let Some(p)=self.parsed.as_ref().filter(|_|self.opening.is_none()) {
            let path=&p.path;
            let info=self.loaded_best.get(&self.key(path))
                .and_then(|best|best.ranked.first().map(|r|&r.entry));
            let title=info.map(|e|e.title.as_str()).filter(|s|!s.is_empty()).unwrap_or_else(||file_name(path));
            let map=self.info.as_ref().and_then(|i|i["map"].as_str())
                .or_else(||info.map(|e|e.map.as_str())).unwrap_or("");
            entries.extend(self.raw_mine().into_iter().filter_map(|clip|reel::entry(p,clip,title,map)));
        }
        entries.sort_by_key(|e|self.order_rank(&e.demo));
        entries
    }
    pub(super) fn persist_raw_basket(&self) {let _=reel::save(&self.raw_basket_entries());}

    pub(crate) fn basket_order(&self)->Vec<ClipOrderKey>{self.basket.order.clone()}

    fn remove_basket_clip(&mut self, target_key:&ClipOrderKey, settings:&ClipSettings)->bool {
        // Resolve the current normalized row by stable key, not by a stale
        // index. Remove hidden raw selections that would otherwise reappear.
        let raw=self.raw_basket_entries();
        let effective=effective_reel_entries(raw.clone(),settings);
        let Some(target)=effective.iter().find(|e|key(e)==*target_key) else{return false};
        let (groups,ticks)=raw_for_target(&raw,target,settings);
        if groups.is_empty()&&ticks.is_empty(){return false;}
        let path=self.key(&target.demo);
        let active=self.current_path().is_some_and(|p|self.key(p)==path)&&self.player.as_ref()==Some(&target.clip.steamid);
        let remove_choice=|choice:&mut EditorChoice| {
            if choice.player.as_ref()!=Some(&target.clip.steamid){return;}
            choice.picked.retain(|r|!groups.contains(r));
            choice.group_signatures.retain(|r,_|!groups.contains(r));
            choice.individual.picked.retain(|id|!ticks.contains(&(id.round,id.tick)));
            choice.group_picks_explicit=true;
            choice.touched=true;
        };
        if active {
            let mut choice=self.snapshot();
            remove_choice(&mut choice);
            self.install_choice(choice);
        }
        for editor in &mut self.cache {if editor.key==path{remove_choice(&mut editor.choice);}}
        if let Some((_,choice))=self.remembered_choices.get_mut(&path){remove_choice(choice);}
        let aliases=&self.aliases;
        self.reel.retain(|e|{
            let lexical=normalized_demo_path(&e.demo);
            if aliases.get(&lexical).unwrap_or(&lexical)!=&path||e.clip.steamid!=target.clip.steamid{return true;}
            if e.clip.kind!="single"{!groups.contains(&e.clip.round)}
            else{!e.clip.single_ids().iter().any(|id|ticks.contains(&(id.round,id.tick)))}
        });
        true
    }

    fn move_basket_clip(&mut self,target:&ClipOrderKey,delta:i32,settings:&ClipSettings)->bool {
        let mut rows=effective_reel_entries(self.raw_basket_entries(),settings);
        order_rows(&mut rows,&self.basket.order);
        let Some(i)=rows.iter().position(|e|key(e)==*target) else{return false};
        let j=i as i64+i64::from(delta);
        if j<0||j>=rows.len() as i64{return false;}
        rows.swap(i,j as usize);
        self.basket.order=rows.iter().map(key).collect();
        true
    }
}

impl App {
    /// Recompute only on relevant update messages, never on every GUI frame.
    /// Thumbnail reads are asynchronous and only exact requests are cached.
    pub(crate) fn basket_sync(&mut self,persist:bool,force:bool)->Task<Msg>{
        if self.demo.opening.is_none() {
            if persist {
                let empty=self.demo.raw_mine().is_empty();
                if !empty {self.demo.touched=true;}
                if let (Some(stamp),Some(player))=(self.demo.stamp.clone(),self.demo.player.clone()){
                    if self.demo.group_picks_explicit||self.demo.touched||!empty {
                        self.demo.basket.remember_empty(&stamp,&player,empty);
                    }
                }
            }
            if let Some((path,k,single))=self.demo.basket.pending_edit.clone() {
                if self.demo.current_path().is_some_and(|p|self.demo.key(p)==self.demo.key(&path)){
                    self.demo.basket.pending_edit=None;
                    if self.demo.player.as_ref()==Some(&k.pov){
                        self.demo.individual.active=single;
                        self.demo.individual.round=if single{Some(k.round)}else{None};
                        self.demo.filter=[true;4];
                        self.demo.categories=[false;3];
                        self.demo.score_min=ScoreMin(0);
                        self.demo.basket.focus_round=Some(k.round);
                    }else{
                        self.demo.basket.note=Some(t!("The saved POV is no longer selected; choose that player to edit.").into());
                    }
                } else if self.demo.error.is_some() {
                    self.demo.basket.pending_edit=None;
                }
            }
        }
        let mut rows=effective_reel_entries(self.demo.raw_basket_entries(),&self.clip);
        order_rows(&mut rows,&self.demo.basket.order);
        // Keep old order while a source is in flight; a stale callback cannot
        // discard it. Otherwise reconcile surviving exact event identities.
        if self.demo.opening.is_none() {
            let keys=rows.iter().map(key).collect::<Vec<_>>();
            if keys!=self.demo.basket.order {
                self.demo.basket.order=keys;
                if persist{self.demo.basket.save_order();}
            } else if persist {self.demo.basket.save_order();}
        }
        self.demo.basket.rows=rows;
        let pages=self.demo.basket.rows.len().div_ceil(PAGE).max(1);
        self.demo.basket.page=self.demo.basket.page.min(pages-1);
        if persist{self.demo.persist_raw_basket();}
        self.basket_lookup(force)
    }

    fn basket_lookup(&mut self,force:bool)->Task<Msg>{
        let mut requests=Vec::new();
        let b=&mut self.demo.basket;
        let current:HashSet<_>=b.rows.iter().filter_map(|e|thumbnail::request_for(e,&self.clip)).map(|r|r.key()).collect();
        b.images.retain(|k,_|current.contains(k));
        b.pending.retain(|k|current.contains(k));
        for entry in &b.rows{
            let Some(r)=thumbnail::request_for(entry,&self.clip)else{continue};
            let k=r.key();
            if b.pending.contains(&k)||b.generating_keys.contains(&k){continue;}
            if !force&&b.images.contains_key(&k){continue;}
            if force{b.images.remove(&k);}
            b.pending.insert(k);
            requests.push(r);
        }
        if requests.is_empty(){return Task::none();}
        Task::perform(blocking(move||requests.into_iter().map(|r|{
            let status=thumbnail::lookup(&r);(r.key(),status)
        }).collect()),|results|Msg::Demo(DMsg::BasketLookupDone(results)))
    }

    pub(super) fn basket_lookup_done(&mut self,results:Vec<(String,thumbnail::Status)>){
        let b=&mut self.demo.basket;
        for (k,status) in results{
            if b.pending.remove(&k)&&!b.generating_keys.contains(&k){b.images.insert(k,status);}
        }
    }

    pub(super) fn basket_generate(&mut self)->Task<Msg>{
        if self.rend.busy_for_selection()||self.demo.bulk.busy()||self.demo.opening.is_some()||self.demo.basket.busy(){return Task::none();}
        let b=&mut self.demo.basket;
        let mut unique=HashSet::new();
        let requests=b.rows.iter().filter_map(|e|thumbnail::request_for(e,&self.clip))
            .filter(|r|unique.insert(r.key())&&!matches!(b.images.get(&r.key()),Some(thumbnail::Status::Ready(_))))
            .collect::<Vec<_>>();
        if requests.is_empty(){b.note=Some(t!("No missing frames can be generated.").into());return Task::none();}
        let cancel=Arc::new(AtomicBool::new(false));
        b.generate=Some(cancel.clone());
        b.generating_keys=requests.iter().map(|r|r.key()).collect();
        for k in &b.generating_keys{b.pending.remove(k);}
        b.note=None;
        let cs2=self.settings.paths.cs2.clone();
        let hlae=self.settings.paths.hlae.clone();
        Task::perform(blocking(move||thumbnail_capture::generate(requests,&cs2,&hlae,&cancel)),
            |result|Msg::Demo(DMsg::BasketGenerated(result)))
    }

    pub(super) fn basket_generated(&mut self,results:Vec<(thumbnail::Request,Result<String,String>)>){
        let b=&mut self.demo.basket;
        let canceled=b.generate.take().is_some_and(|c|c.load(Ordering::Relaxed));
        let (mut ready,mut failed)=(0,0);
        let current:HashSet<_>=b.rows.iter().filter_map(|e|thumbnail::request_for(e,&self.clip)).map(|r|r.key()).collect();
        for (r,result) in results{
            let status=match result{
                Ok(path)=>{ready+=1;thumbnail::Status::Ready(path)}
                Err(error)=>{failed+=1;thumbnail::Status::Unavailable(error)}
            };
            if current.contains(&r.key()){b.images.insert(r.key(),status);}
        }
        b.generating_keys.clear();
        b.note=Some(if canceled{t!("Frame generation cancelled. Ready: {ready}, failed: {failed}.",ready,failed)}
            else{t!("Frame generation complete: {ready} ready, {failed} failed.",ready,failed)});
    }

    pub(super) fn basket_cancel_generation(&mut self){
        if let Some(cancel)=&self.demo.basket.generate{cancel.store(true,Ordering::Relaxed);}
    }

    pub(super) fn basket_edit(&mut self,k:ClipOrderKey)->Task<Msg>{
        let Some(row)=self.demo.basket.rows.iter().find(|e|key(e)==k)else{return Task::none()};
        let path=row.demo.clone();
        let single=row.clip.kind=="single";
        self.demo.basket.pending_edit=Some((path.clone(),k,single));
        self.demo.step=0;
        self.demo_open(path)
    }

    pub(super) fn basket_remove(&mut self,k:ClipOrderKey){
        if self.rend.busy_for_selection()||self.demo.bulk.busy()||self.demo.opening.is_some(){return;}
        let entry=self.demo.basket.rows.iter().find(|e|key(e)==k).cloned();
        if self.demo.remove_basket_clip(&k,&self.clip) {
            if let Some(entry)=entry {
                if let Some(stamp)=entry.source_stamp {
                    let still=self.demo.raw_basket_entries().iter().any(|e|{
                        let other=key(e);other.demo==k.demo&&other.pov==k.pov
                    });
                    if !still{self.demo.basket.remember_empty(&stamp,&k.pov,true);}
                }
            }
        }
    }
    pub(super) fn basket_move(&mut self,k:ClipOrderKey,delta:i32){
        if self.rend.busy_for_selection()||self.demo.bulk.busy()||self.demo.opening.is_some(){return;}
        self.demo.move_basket_clip(&k,delta,&self.clip);
    }

    pub(super) fn basket_card(&self)->Element<'_,Msg>{
        let d=&self.demo;
        let b=&d.basket;
        let total=b.rows.len();
        let duration=b.rows.iter().map(|e|job::basket_duration_seconds(&e.clip,&self.clip)).sum::<f64>();
        let sources=b.rows.iter().map(|e|key(e).demo).collect::<BTreeSet<_>>().len();
        let ready=b.rows.iter().filter_map(|e|thumbnail::request_for(e,&self.clip))
            .filter(|r|matches!(b.images.get(&r.key()),Some(thumbnail::Status::Ready(_)))).count();
        let disabled=self.rend.busy_for_selection()||d.bulk.busy()||d.opening.is_some();
        let mut body=column![
            row![
                text(t!("{n} clips · {demos} demos · ~{duration}s",n=total,demos=sources,duration=format!("{duration:.1}"))).font(MONO_B).size(14).color(col(ACC)),
                space::horizontal(),
                text(t!("{ready}/{total} kill frames",ready,total)).font(MONO).size(11).color(col(DIM)),
            ].spacing(8).align_y(iced::Alignment::Center),
            text(t!("Selected moments from all demos. Changes are saved automatically; moving rows changes the recording order.")).size(12).color(col(DIM)),
            row![
                self.chip_btn(H::Dm(HV_BASKET),t!("Refresh frames"),Msg::Demo(DMsg::BasketRefresh)),
                self.chip_btn(H::Dm(HV_BASKET+1),t!("Generate missing kill frames"),
                    if disabled||b.busy(){Msg::Nop}else{Msg::Demo(DMsg::BasketGenerate)}),
                if b.busy(){self.chip_btn(H::Dm(HV_BASKET+2),t!("Cancel"),Msg::Demo(DMsg::BasketCancelGeneration))}
                else{Space::new().into()},
            ].spacing(8).align_y(iced::Alignment::Center),
            text(t!("Generation may launch offline CS2. The image is a verified native-game POV frame near the selected kill, not a preview of the final effects.")).size(11.5).color(col(DIM)),
        ].spacing(9);
        if let Some(note)=&b.note{body=body.push(text(note.clone()).size(11.5).color(col(ACC)));}
        if total==0{
            body=body.push(text(t!("Choose moments in any loaded demo to add them to the basket.")).size(14).color(col(DIM)));
        }
        let pages=total.div_ceil(PAGE).max(1);
        let page=b.page.min(pages-1);
        for (i,e) in b.rows.iter().enumerate().skip(page*PAGE).take(PAGE){
            let c=&e.clip;
            let k=key(e);
            let request=thumbnail::request_for(e,&self.clip);
            let cache_key=request.as_ref().map(|r|r.key());
            let status=cache_key.as_ref().and_then(|k|b.images.get(k));
            let loading=cache_key.as_ref().is_some_and(|k|b.pending.contains(k)||b.generating_keys.contains(k));
            let frame:Element<Msg>=if let Some(thumbnail::Status::Ready(path))=status{
                image(image::Handle::from_path(path.clone())).width(176).height(99).content_fit(iced::ContentFit::Contain).into()
            }else{
                let label=if loading{t!("Loading kill frame…")}
                    else if request.is_none(){t!("No verified kill frame")}
                    else if matches!(status,Some(thumbnail::Status::Stale)){t!("Demo changed; reload")}
                    else if matches!(status,Some(thumbnail::Status::Unavailable(_))){t!("Frame unavailable")}
                    else{t!("Frame not generated")};
                container(text(label).size(11).color(col(DIM))).center(176).height(99)
                    .style(|_|container::Style{background:Some(Background::Color(col(0x191922))),
                        border:Border{color:col(LINE),width:1.,radius:6.0.into()},..Default::default()}).into()
            };
            let weapons=if e.weapons.is_empty(){t!("Weapon unknown").to_string()}else{e.weapons.join(" / ")};
            let title=if e.map.is_empty(){e.title.clone()}else{format!("{} · {}",home::map_name(&e.map),e.title)};
            let secs=job::basket_duration_seconds(c,&self.clip);
            let mut detail=column![
                row![text(title).font(UI_M).size(13.5).color(col(TEXT)),space::horizontal(),score_ui::score_badge(c)].spacing(4),
                text(format!("{} · R{:02} · {} K · {}",e.player,c.round,c.kills,weapons)).size(12).color(col(DIM)),
                text(format!("{} · ~{secs:.1}s",demo_tick_time(c.raw_ticks.iter().chain(c.kill_ticks.iter()).copied().max().unwrap_or(c.start)))).font(MONO).size(11).color(col(DIM)),
            ].spacing(4).width(Length::Fill);
            if let Some(thumbnail::Status::Unavailable(error))=status{
                detail=detail.push(text(error.clone()).size(10.5).color(col(RED)));
            }
            if let Some(r)=request.as_ref(){
                if matches!(status,Some(thumbnail::Status::Ready(_))){
                    detail=detail.push(text(t!("Kill tick {tick}",tick=r.tick)).font(MONO).size(10.5).color(col(DIM)));
                }
            }
            let h=HV_BASKET+20+(i%PAGE) as u32*4;
            let buttons=column![
                row![
                    self.chip_btn(H::Dm(h), "↑",if disabled||i==0{Msg::Nop}else{Msg::Demo(DMsg::BasketMove(k.clone(),-1))}),
                    self.chip_btn(H::Dm(h+1),"↓",if disabled||i+1>=total{Msg::Nop}else{Msg::Demo(DMsg::BasketMove(k.clone(),1))}),
                ].spacing(4),
                row![
                    self.chip_btn(H::Dm(h+2),t!("Edit"),if disabled{Msg::Nop}else{Msg::Demo(DMsg::BasketEdit(k.clone()))}),
                    self.chip_btn(H::Dm(h+3),t!("Remove"),if disabled{Msg::Nop}else{Msg::Demo(DMsg::BasketRemove(k))}),
                ].spacing(4),
            ].spacing(5);
            body=body.push(container(row![
                text(format!("{:02}",i+1)).font(MONO_B).size(12).color(col(DIM)).width(32),
                frame,detail,buttons,
            ].spacing(9).align_y(iced::Alignment::Center)).width(Length::Fill).padding([8,10])
                .style(|_|container::Style{background:Some(Background::Color(white(0.025))),
                    border:Border{color:col(LINE),width:1.,radius:10.0.into()},..Default::default()}));
        }
        if pages>1{
            body=body.push(row![
                self.chip_btn(H::Dm(HV_BASKET+3),t!("Previous page"),if page>0{Msg::Demo(DMsg::BasketPage(page-1))}else{Msg::Nop}),
                text(format!("{} / {}",page+1,pages)).font(MONO).size(12).color(col(DIM)),
                self.chip_btn(H::Dm(HV_BASKET+4),t!("Next page"),if page+1<pages{Msg::Demo(DMsg::BasketPage(page+1))}else{Msg::Nop}),
            ].spacing(8).align_y(iced::Alignment::Center));
        }
        self.card(t!("Clip basket"),t!("Saved selection").to_string(),body,Length::Fill)
    }

    pub(super) fn basket_focus_banner(&self)->Option<Element<'_,Msg>>{
        let r=self.demo.basket.focus_round?;
        Some(row![
            text(t!("Editing basket round {r}",r)).font(MONO_B).size(12).color(col(ACC)),
            self.chip_btn(H::Dm(HV_BASKET+5), t!("Show all rounds"),Msg::Demo(DMsg::BasketFocusClear)),
        ].spacing(8).align_y(iced::Alignment::Center).into())
    }
}


/// A read-only diagnostic over actual parsed events, using the same pure
/// basket selection and normalization functions as the visible editor.
pub(crate) fn basket_check(p:&Parsed)->Result<Value,String>{
    let valid=|id:&str|p.players.iter().any(|pl|pl.id==id&&pl.slot.is_some_and(|s|(1..=10).contains(&s)));
    let group=p.clips.iter().find(|c|!c.raw_ticks.is_empty()&&valid(&c.steamid));
    let solo=p.single_kills.iter().find(|k|group.map_or_else(||valid(&k.clip.steamid),
        |g|k.clip.steamid==g.steamid&&k.id.round!=g.round));
    let Some(player)=group.map(|g|g.steamid.clone()).or_else(||solo.map(|k|k.clip.steamid.clone())) else {
        return Ok(serde_json::json!({"selected":0,"skipped":"No renderable frag in demo"}));
    };
    let mut active=DemoUi::with_reel(vec![],true);
    active.remember_path(&p.path,p.source_stamp.as_ref());
    active.parsed=Some(p.clone());
    active.stamp=p.source_stamp.clone();
    active.player=Some(player);
    if let Some(group)=group {active.picked.insert(group.round);}
    if let Some(k)=solo {active.individual.picked.insert(k.id.clone());}
    let settings=ClipSettings::default();
    let raw=active.raw_basket_entries();
    let initial=effective_reel_entries(raw.clone(),&settings);
    if initial.is_empty(){return Err("selection produced no effective basket rows".into());}
    let first=key(&initial[0]);
    active.basket.order=initial.iter().map(key).collect();
    if initial.len()>1{
        if !active.move_basket_clip(&first,1,&settings){return Err("basket move failed".into());}
        let mut reordered=effective_reel_entries(active.raw_basket_entries(),&settings);
        order_rows(&mut reordered,&active.basket.order);
        if key(&reordered[1])!=first{return Err("basket order mismatch".into());}
    }
    if !active.remove_basket_clip(&first,&settings){return Err("active basket removal failed".into());}
    let active_after=effective_reel_entries(active.raw_basket_entries(),&settings);
    if active_after.iter().any(|e|key(e)==first)||active_after.len()>=initial.len(){
        return Err("active removal left the selected clip".into());
    }
    let mut inactive=DemoUi::with_reel(raw,true);
    if !inactive.remove_basket_clip(&first,&settings){return Err("inactive basket removal failed".into());}
    let inactive_after=effective_reel_entries(inactive.raw_basket_entries(),&settings);
    if inactive_after.len()!=active_after.len()||inactive_after.iter().any(|e|key(e)==first){
        return Err("inactive selection diverged from active editor".into());
    }
    let weapons=initial.iter().flat_map(|e|e.weapons.iter().cloned()).collect::<BTreeSet<_>>();
    let requests=initial.iter().filter_map(|e|thumbnail::request_for(e,&settings)).count();
    Ok(serde_json::json!({"selected":initial.len(),"reorderVerified":initial.len()>1,
        "activeAfterRemove":active_after.len(),"inactiveAfterRemove":inactive_after.len(),
        "duration":initial.iter().map(|e|job::basket_duration_seconds(&e.clip,&settings)).sum::<f64>(),
        "weaponLabels":weapons,"frameRequests":requests}))
}

#[cfg(test)]
mod tests{
    use super::*;
    use std::{path::PathBuf,time::UNIX_EPOCH};
    fn st(path:&str)->DemoStamp{
        DemoStamp{canonical:PathBuf::from(path),size:123,modified:UNIX_EPOCH,created:None}
    }
    fn clip(round:u32,ticks:&[i64],victims:&[&str],group:bool)->Clip{
        Clip{steamid:"me".into(),round,kills:ticks.len() as u32,kind:(if group{"multi"}else{"single"}).into(),
            start:ticks[0]-20,end:ticks[ticks.len()-1]+20,kill_ticks:ticks.to_vec(),raw_ticks:ticks.to_vec(),
            victims:victims.iter().map(|v|v.to_string()).collect(),defuse_spans:Some(vec![]),..Default::default()}
    }
    fn km(c:Clip,w:&str)->KillMoment{
        KillMoment{id:c.single_id().unwrap(),clip:c,victim_name:"victim".into(),weapon:w.into()}
    }
    fn model(path:&str)->Parsed{
        let group=clip(1,&[100,200],&["a","b"],true);
        Parsed{path:path.into(),source_stamp:Some(st(path)),size:123,max_round:2,
            players:vec![demo::Player{id:"me".into(),name:"Me".into(),slot:Some(1),kills:3}],
            clips:vec![group],
            single_kills:vec![km(clip(1,&[100],&["a"],false),"ak47"),
                km(clip(1,&[200],&["b"],false),"awp"),
                km(clip(2,&[400],&["c"],false),"deagle")],..Default::default()}
    }
    fn active(path:&str)->DemoUi{
        let p=model(path);
        let mut d=DemoUi::with_reel(vec![],true);
        d.remember_path(path,p.source_stamp.as_ref());
        d.stamp=p.source_stamp.clone();
        d.player=Some("me".into());
        d.picked.insert(1);
        d.individual.picked.insert(p.single_kills[0].id.clone());
        d.individual.picked.insert(p.single_kills[2].id.clone());
        d.parsed=Some(p);d
    }
    #[test]
    fn raw_active_picks_are_persistable_and_effective_cards_dedup(){
        let d=active("C:/a.dem");
        let raw=d.raw_basket_entries();
        assert_eq!(raw.len(),3);
        let rows=effective_reel_entries(raw,&ClipSettings::default());
        assert_eq!(rows.len(),2);
        let group=rows.iter().find(|e|e.clip.kind!="single").unwrap();
        assert_eq!(group.weapons,vec!["ak47","awp"]);
        let solo=rows.iter().find(|e|e.clip.kind=="single").unwrap();
        assert_eq!(solo.weapons,vec!["deagle"]);
    }
    #[test]
    fn removing_group_also_removes_hidden_manual_frag_but_not_disjoint(){
        let mut d=active("C:/a.dem");
        let s=ClipSettings::default();
        let rows=effective_reel_entries(d.raw_basket_entries(),&s);
        let group=key(rows.iter().find(|e|e.clip.kind!="single").unwrap());
        assert!(d.remove_basket_clip(&group,&s));
        assert!(d.picked.is_empty());
        assert_eq!(d.individual.picked.len(),1);
        assert_eq!(d.individual.picked.iter().next().unwrap().round,2);
        assert_eq!(effective_reel_entries(d.raw_basket_entries(),&s).len(),1);
        assert!(!d.remove_basket_clip(&group,&s));
    }
    #[test]
    fn ambiguous_reel_provenance_never_relabels_a_thumbnail() {
        let d=active("C:/stale.dem");
        let mut raw=d.raw_basket_entries();
        raw[1].source_stamp.as_mut().unwrap().size+=1;
        let settings=ClipSettings::default();
        let rows=effective_reel_entries(raw,&settings);
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|e|e.frame_identity_uncertain&&thumbnail::request_for(e,&settings).is_none()));
    }
    #[test]
    fn remove_group_also_removes_physical_hidden_pick_from_adjacent_round() {
        let mut raw=active("C:/a.dem").raw_basket_entries();
        let other=raw.iter_mut().find(|e|e.clip.round==2).unwrap();
        other.clip.kill_ticks=vec![210];other.clip.raw_ticks=vec![210];
        other.clip.start=205;other.clip.end=220;
        let mut settings=ClipSettings::default();
        settings.trim=true;settings.pad.before=1.5;settings.pad.after=2.;settings.cut_gaps=false;
        let rows=effective_reel_entries(raw.clone(),&settings);
        assert_eq!(rows.len(),1);
        let mut d=DemoUi::with_reel(raw,true);
        assert!(d.remove_basket_clip(&key(&rows[0]),&settings));
        assert!(d.raw_basket_entries().is_empty());
    }
    #[test]
    fn remove_inactive_choice_and_raw_reel_stay_synchronized(){
        let a=active("C:/a.dem");
        let raw=a.raw_basket_entries();
        let choice=a.snapshot();
        let mut d=DemoUi::with_reel(raw,true);
        let k=d.key("C:/a.dem");
        d.remembered_choices.insert(k.clone(),(st("C:/a.dem"),choice));
        let s=ClipSettings::default();
        let rows=effective_reel_entries(d.raw_basket_entries(),&s);
        let group=key(rows.iter().find(|e|e.clip.kind!="single").unwrap());
        assert!(d.remove_basket_clip(&group,&s));
        assert_eq!(d.reel.len(),1);
        assert!(d.remembered_choices[&k].1.picked.is_empty());
        assert_eq!(d.remembered_choices[&k].1.individual.picked.len(),1);
    }
    #[test]
    fn basket_moves_across_demo_bounds_and_order_round_trips(){
        let a=active("C:/a.dem").raw_basket_entries();
        let b=active("C:/b.dem").raw_basket_entries();
        let mut d=DemoUi::with_reel(a.into_iter().chain(b).collect(),true);
        let s=ClipSettings::default();
        let rows=effective_reel_entries(d.raw_basket_entries(),&s);
        let first=key(&rows[0]);
        d.basket.order=rows.iter().map(key).collect();
        assert!(d.move_basket_clip(&first,1,&s));
        assert!(d.move_basket_clip(&first,1,&s));
        let mut rows=effective_reel_entries(d.raw_basket_entries(),&s);
        order_rows(&mut rows,&d.basket.order);
        assert_ne!(key(&rows[0]),first);
        assert_eq!(key(&rows[2]),first);
        assert!(rows[1].demo!=first.demo||rows[0].demo!=first.demo);
        let encoded=serde_json::to_string(&d.basket.order).unwrap();
        let decoded:Vec<ClipOrderKey>=serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded,d.basket.order);
        assert_eq!(rows.len(),4);
    }
    #[test]
    fn diagnostic_uses_real_event_fixture_without_game_or_cache_writes(){
        let p=model("C:/diagnostic.dem");
        let check=basket_check(&p).unwrap();
        assert_eq!(check["selected"],2);
        assert_eq!(check["activeAfterRemove"],1);
        assert_eq!(check["inactiveAfterRemove"],1);
        assert_eq!(check["reorderVerified"],true);
        assert_eq!(check["frameRequests"],2);
    }
}


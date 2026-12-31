//! Exact offline kill-frame cache for the Moments basket. No filename or map
//! heuristic can authenticate a frame. Callers must supply the actual recorded
//! identity and timestamp (or observed demo tick) from their own capture job.
use crate::{clip::ClipSettings, demo::{DemoStamp,source_stamp}, reel::Entry};
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use std::{
    fs::{self,OpenOptions},
    io::Write,
    path::{Path,PathBuf},
    process::{Command,Stdio},
    sync::{Mutex,OnceLock,atomic::{AtomicBool,AtomicU64,Ordering}},
    thread,
    time::{Duration,Instant,UNIX_EPOCH},
};

/// Actual native POV without skin substitution or final edit effects. Captured
/// display settings (HUD, aspect, viewmodel) may vary, especially when reusing
/// a trusted original recording; the frame is not a preview of final export FX.
pub const PROFILE:&str="native-camera-verified-r9/png-max640x360/near-kill";
const MAX_WIDTH:u32=640;
const MAX_HEIGHT:u32=360;
const MAX_IMAGE_BYTES:u64=3*1024*1024;
const MAX_DIRECT_FRAME_BYTES:u64=32*1024*1024;
const MAX_META_BYTES:u64=64*1024;
const MAX_CACHE_IMAGES:usize=512;
const MAX_CACHE_BYTES:u64=64*1024*1024;
const MAX_REGISTERED:usize=1024;
const MAX_SEEK_SECS:f64=24.*60.*60.;
static UNIQUE:AtomicU64=AtomicU64::new(1);

#[derive(Clone,Debug,PartialEq,Eq,Hash,Serialize,Deserialize)]
pub struct Request {
    pub demo:String,
    pub stamp:DemoStamp,
    pub player:String,
    pub slot:u32,
    pub tick:i64,
    pub profile:String,
}
impl Request {
    /// Canonical demo fingerprint, POV, exact kill tick and profile. Alias
    /// strings are not hashed, so aliases share the same verified thumbnail.
    pub fn key(&self)->String {
        digest(&serde_json::to_vec(&("R9-kill-thumbnail-v1",&self.stamp,&self.player,self.slot,self.tick,&self.profile))
            .unwrap_or_default())
    }
    fn valid(&self)->bool {
        !self.demo.is_empty() && self.stamp.size>0 && !self.player.is_empty() &&
            self.player!="0" && (1..=10).contains(&self.slot) &&
            (1..=u32::MAX as i64).contains(&self.tick) && self.profile==PROFILE
    }
}
/// Pure: no file reads or game launches while the basket redraws. A missing
/// older source fingerprint is deliberately not retroactively invented.
pub fn request_for(entry:&Entry,settings:&ClipSettings)->Option<Request> {
    let c=&entry.clip;
    let ticks=if c.raw_ticks.is_empty(){&c.kill_ticks}else{&c.raw_ticks};
    let tick=ticks.iter().copied().filter(|&t|t>0).max()?;
    request_for_tick(entry,settings,tick)
}
/// The recording pipeline may register each selected lethal event individually.
pub fn request_for_tick(entry:&Entry,_settings:&ClipSettings,tick:i64)->Option<Request> {
    let c=&entry.clip;
    if entry.frame_identity_uncertain {return None;}
    let ticks=if c.raw_ticks.is_empty(){&c.kill_ticks}else{&c.raw_ticks};
    if c.kills==0 || !ticks.contains(&tick) {return None;}
    let request=Request {demo:entry.demo.clone(),stamp:entry.source_stamp.clone()?,
        player:c.steamid.clone(),slot:entry.slot,tick,profile:PROFILE.into()};
    request.valid().then_some(request)
}

#[derive(Clone,Debug,PartialEq,Eq)]
pub enum Status { Ready(String), Missing, Stale, Unavailable(String) }

#[derive(Clone,Debug,Serialize,Deserialize)]
struct VideoObservation {
    request_key:String,
    video:DemoStamp,
    video_path:PathBuf,
    /// Mapped output timestamp in microseconds, not source-round elapsed time.
    micros:u64,
    /// Independently observed demo tick from the recorded camera trace.
    #[serde(default)]
    observed_tick:Option<i64>,
}
#[derive(Clone,Debug,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case")]
enum Provenance {
    Video { observation:VideoObservation },
    Frame { source:DemoStamp, observed_tick:i64 },
}
impl Provenance {
    fn stamp(&self)->&DemoStamp {
        match self {Self::Video{observation}=>&observation.video,Self::Frame{source,..}=>source}
    }
}
#[derive(Clone,Debug,Serialize,Deserialize)]
struct ImageRecord {
    request_key:String,
    request:Request,
    provenance:Provenance,
    image_name:String,
    bytes:u64,
    sha256:String,
}
fn root()->PathBuf {crate::util::data_dir().join("kill-thumbnails-r9")}
fn digest(b:&[u8])->String {format!("{:x}",Sha256::digest(b))}
fn image_record(root:&Path,key:&str)->PathBuf {root.join(format!("{key}.json"))}
fn video_record(root:&Path,key:&str)->PathBuf {root.join(format!("{key}.video.json"))}
fn is_digest(s:&str)->bool {s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
fn valid_image_name(key:&str,name:&str)->bool {
    name.strip_prefix(key).and_then(|s|s.strip_prefix('-')).and_then(|s|s.strip_suffix(".png")).is_some_and(is_digest)
}
fn read_json<T:serde::de::DeserializeOwned>(p:&Path)->Option<T> {
    let m=fs::metadata(p).ok()?;
    if !m.is_file() || m.len()==0 || m.len()>MAX_META_BYTES {return None;}
    serde_json::from_slice(&fs::read(p).ok()?).ok()
}
fn tmp(root:&Path,suffix:&str)->PathBuf {
    root.join(format!(".tmp-{}-{}-{}",std::process::id(),UNIQUE.fetch_add(1,Ordering::Relaxed),suffix))
}
/// Atomically replace one generated application file; never alter a source.
#[cfg(windows)]
fn replace(from:&Path,to:&Path)->std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW,MOVEFILE_REPLACE_EXISTING,MOVEFILE_WRITE_THROUGH};
    let a:Vec<u16>=from.as_os_str().encode_wide().chain([0]).collect();
    let b:Vec<u16>=to.as_os_str().encode_wide().chain([0]).collect();
    if unsafe{MoveFileExW(a.as_ptr(),b.as_ptr(),MOVEFILE_REPLACE_EXISTING|MOVEFILE_WRITE_THROUGH)}==0 {
        Err(std::io::Error::last_os_error())
    } else {Ok(())}
}
#[cfg(not(windows))]
fn replace(from:&Path,to:&Path)->std::io::Result<()> {fs::rename(from,to)}
fn atomic_write(root:&Path,to:&Path,bytes:&[u8])->Result<(),String> {
    fs::create_dir_all(root).map_err(|e|e.to_string())?;
    let temp=tmp(root,"data.tmp");
    let result=(||->std::io::Result<()> {
        let mut f=OpenOptions::new().write(true).create_new(true).open(&temp)?;
        f.write_all(bytes)?;f.sync_all()?;drop(f);replace(&temp,to)
    })();
    if result.is_err(){let _=fs::remove_file(&temp);}
    result.map_err(|e|e.to_string())
}
fn stamp_path(p:&Path)->Option<DemoStamp> {source_stamp(p.to_str()?)}
fn source_valid(r:&Request)->bool {r.valid()&&source_stamp(&r.demo).as_ref()==Some(&r.stamp)}
fn observation_valid(r:&Request,o:&VideoObservation)->bool {
    o.request_key==r.key()&&o.video.size>0&&o.micros<=((MAX_SEEK_SECS*1e6) as u64)
        &&stamp_path(&o.video_path).as_ref()==Some(&o.video)
}
fn camera_tick_valid(r:&Request,t:Option<i64>)->bool {
    t.is_some_and(|t|(r.tick..=r.tick.saturating_add(8)).contains(&t))
}
fn seconds_to_micros(s:f64)->Result<u64,String> {
    if !s.is_finite()||!(0.0..=MAX_SEEK_SECS).contains(&s){return Err("Invalid frame timestamp".into());}
    Ok((s*1e6).round() as u64)
}
fn observe_video(r:&Request,video:&Path,seconds:f64)->Result<VideoObservation,String> {
    if !source_valid(r){return Err("Demo source changed or has no verified identity".into());}
    let stamp=stamp_path(video).filter(|s|s.size>0).ok_or("Recorded video is missing")?;
    // The video source must be a distinct file, never the demo itself.
    if stamp.canonical==r.stamp.canonical {return Err("Video and demo sources must be distinct".into());}
    Ok(VideoObservation{request_key:r.key(),video:stamp,video_path:video.to_path_buf(),micros:seconds_to_micros(seconds)?,observed_tick:None})
}
fn png_bytes_valid(b:&[u8])->bool {
    // Limit dimensions by inspecting the IHDR before a full decode; reject
    // malformed or oversized cache files rather than displaying arbitrary data.
    if b.len()<24 || b.len() as u64>MAX_IMAGE_BYTES || &b[..8]!=b"\x89PNG\r\n\x1a\n" || &b[12..16]!=b"IHDR" {return false;}
    let w=u32::from_be_bytes(b[16..20].try_into().unwrap());
    let h=u32::from_be_bytes(b[20..24].try_into().unwrap());
    w>0&&h>0&&w<=MAX_WIDTH&&h<=MAX_HEIGHT
}
fn lookup_in(root:&Path,r:&Request)->Status {
    if !r.valid(){return Status::Unavailable("No verified kill-frame identity".into());}
    if !source_valid(r){return Status::Stale;}
    let key=r.key();
    let Some(m)=read_json::<ImageRecord>(&image_record(root,&key)) else{return Status::Missing;};
    if m.request_key!=key||m.request.key()!=key||!valid_image_name(&key,&m.image_name)||
        m.bytes==0||m.bytes>MAX_IMAGE_BYTES||!is_digest(&m.sha256){return Status::Missing;}
    // Durable images from short temporary captures survive removal of their
    // temporary video; a present but changed video/frame invalidates the image.
    let origin=m.provenance.stamp();
    if origin.canonical.exists()&&stamp_path(&origin.canonical).as_ref()!=Some(origin){return Status::Stale;}
    match &m.provenance {
        Provenance::Video{observation} if observation.request_key!=key || !camera_tick_valid(r,observation.observed_tick) ||
            observation.micros>((MAX_SEEK_SECS*1e6) as u64)=>return Status::Missing,
        Provenance::Frame{observed_tick,..} if *observed_tick!=r.tick=>return Status::Missing,
        _=>{}
    }
    let p=root.join(&m.image_name);
    let Some(len)=fs::metadata(&p).ok().filter(|m|m.is_file()).map(|m|m.len()) else{return Status::Missing;};
    if len!=m.bytes{return Status::Missing;}
    let Ok(bytes)=fs::read(&p) else{return Status::Missing;};
    if !png_bytes_valid(&bytes)||digest(&bytes)!=m.sha256{return Status::Missing;}
    Status::Ready(p.to_string_lossy().into_owned())
}
/// This performs small local I/O; call asynchronously, never from view drawing.
pub fn lookup(r:&Request)->Status {lookup_in(&root(),r)}

fn store_image(root:&Path,r:&Request,provenance:Provenance,png:&[u8])->Result<String,String> {
    if !source_valid(r){return Err("Demo source changed during capture".into());}
    if !png_bytes_valid(png)||image::load_from_memory_with_format(png,image::ImageFormat::Png).is_err(){
        return Err("Recorder produced no usable PNG frame".into());
    }
    let key=r.key();
    let sha=digest(png);
    // Name includes the exact authenticated output timestamp/fingerprint and
    // bytes. A new valid extraction never changes an old PNG under a reader.
    let origin_hash=digest(&serde_json::to_vec(&(&provenance,&sha)).map_err(|e|e.to_string())?);
    let name=format!("{key}-{origin_hash}.png");
    let p=root.join(&name);
    let old=read_json::<ImageRecord>(&image_record(root,&key));
    atomic_write(root,&p,png)?;
    let m=ImageRecord{request_key:key.clone(),request:r.clone(),provenance,image_name:name.clone(),bytes:png.len() as u64,sha256:sha};
    let meta=serde_json::to_vec(&m).map_err(|e|e.to_string())?;
    if let Err(e)=atomic_write(root,&image_record(root,&key),&meta) {
        if old.as_ref().is_none_or(|o|o.image_name!=name) {let _=fs::remove_file(&p);}
        return Err(e);
    }
    if let Some(old)=old.filter(|o|o.image_name!=name&&valid_image_name(&key,&o.image_name)){
        let _=fs::remove_file(root.join(old.image_name));
    }
    prune(root,&key);
    Ok(p.to_string_lossy().into_owned())
}

/// Record verified provenance supplied by the recording pipeline. This does
/// not inspect arbitrary video names and does not launch a game or decoder.
pub fn register_video(r:&Request,video:&Path,seconds:f64)->Result<(),String> {
    register_video_in(&root(),r,video,seconds)
}
fn register_video_in(root:&Path,r:&Request,video:&Path,seconds:f64)->Result<(),String>{
    let o=observe_video(r,video,seconds)?;
    let key=r.key();
    atomic_write(root,&video_record(root,&key),&serde_json::to_vec(&o).map_err(|e|e.to_string())?)?;
    prune(root,&key);
    Ok(())
}
/// True only if a current registered output has measured camera-tick proof.
pub fn has_registered(r:&Request)->bool {
    source_valid(r)&&read_json::<VideoObservation>(&video_record(&root(),&r.key()))
        .is_some_and(|o|observation_valid(r,&o)&&camera_tick_valid(r,o.observed_tick))
}

fn lock_extractor(cancel:&AtomicBool)->Result<std::sync::MutexGuard<'static,()>,String> {
    static LOCK:OnceLock<Mutex<()>>=OnceLock::new();
    let l=LOCK.get_or_init(||Mutex::new(()));
    loop {
        if cancel.load(Ordering::Acquire){return Err("Thumbnail generation cancelled".into());}
        match l.try_lock(){
            Ok(g)=>return Ok(g),
            Err(std::sync::TryLockError::Poisoned(e))=>return Ok(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock)=>thread::sleep(Duration::from_millis(40)),
        }
    }
}
fn ffmpeg_frame(ffmpeg:&Path,video:&Path,micros:u64,out:&Path,cancel:&AtomicBool)->Result<(),String>{
    let timestamp=format!("{}.{:06}",micros/1_000_000,micros%1_000_000);
    let mut cmd=Command::new(ffmpeg);
    cmd.args(["-nostdin","-hide_banner","-loglevel","error","-y","-threads","1",
        "-ss",&timestamp,"-accurate_seek","-i"]).arg(video)
        .args(["-map","0:v:0","-an","-sn","-dn","-frames:v","1","-filter_threads","1",
            "-vf","scale=640:360:force_original_aspect_ratio=decrease:force_divisible_by=2",
            "-c:v","png","-threads","1","-f","image2"]).arg(out)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    crate::util::no_window(&mut cmd);
    let mut child=cmd.spawn().map_err(|e|format!("Cannot start thumbnail decoder: {e}"))?;
    let since=Instant::now();
    loop {
        if cancel.load(Ordering::Acquire)||since.elapsed()>Duration::from_secs(60){
            let _=child.kill();let _=child.wait();
            let reason=if cancel.load(Ordering::Acquire){"Thumbnail generation cancelled"}else{"Thumbnail decoder timed out"};
            return Err(reason.into());
        }
        match child.try_wait(){
            Ok(Some(s)) if s.success()=>return Ok(()),
            Ok(Some(_))=>return Err("Decoder could not extract the exact registered frame".into()),
            Ok(None)=>thread::sleep(Duration::from_millis(40)),
            Err(e)=>{let _=child.kill();let _=child.wait();return Err(e.to_string());}
        }
    }
}
fn extract_observation(root:&Path,r:&Request,o:VideoObservation,ffmpeg:&Path,cancel:&AtomicBool)->Result<String,String>{
    let _guard=lock_extractor(cancel)?;
    if !source_valid(r)||!observation_valid(r,&o){return Err("Recorded video or demo changed before extraction".into());}
    if !camera_tick_valid(r,o.observed_tick){return Err("No independently verified camera tick for this recording".into());}
    fs::create_dir_all(root).map_err(|e|e.to_string())?;
    let out=tmp(root,"frame.png");
    let result=(||{
        ffmpeg_frame(ffmpeg,&o.video_path,o.micros,&out,cancel)?;
        if cancel.load(Ordering::Acquire){return Err("Thumbnail generation cancelled".into());}
        if !observation_valid(r,&o){return Err("Recorded video changed during extraction".into());}
        let len=fs::metadata(&out).map_err(|_|"No frame at registered timestamp")?.len();
        if len==0||len>MAX_IMAGE_BYTES{return Err("Invalid thumbnail output size".into());}
        let png=fs::read(&out).map_err(|e|e.to_string())?;
        store_image(root,r,Provenance::Video{observation:o},&png)
    })();
    let _=fs::remove_file(&out);
    result
}
/// Only after comparing actual captured camera time and pose against demo data.
/// Ordinary named MP4 files and scheduled-but-unobserved ticks are insufficient.
pub fn extract_camera_verified(r:&Request,video:&Path,seconds:f64,observed_tick:i64,ffmpeg:&Path,cancel:&AtomicBool)->Result<String,String>{
    if !camera_tick_valid(r,Some(observed_tick)){return Err("Camera frame is outside the verified near-kill window".into());}
    let mut o=observe_video(r,video,seconds)?;
    o.observed_tick=Some(observed_tick);
    extract_observation(&root(),r,o,ffmpeg,cancel)
}
/// Reuse exact provenance from a prior recorded output, or return an explicit
/// miss so the user can request offline capture. No download or game launch.
pub fn extract_registered(r:&Request,hlae:&str,cancel:&AtomicBool)->Result<String,String>{
    if let Status::Ready(p)=lookup(r){return Ok(p);}
    let root=root();
    let o=read_json::<VideoObservation>(&video_record(&root,&r.key())).ok_or("No verified recording for this kill")?;
    let ff=crate::ffmpeg::find(hlae).ok_or("FFmpeg is not installed")?;
    extract_observation(&root,r,o,&ff,cancel)
}

/// Optional direct frame path. The offline recorder must have observed the
/// exact requested demo tick and POV (not a screenshot of arbitrary desktop).
pub fn store_verified_frame(r:&Request,frame:&Path,observed_tick:i64,cancel:&AtomicBool)->Result<String,String>{
    store_verified_frame_in(&root(),r,frame,observed_tick,cancel)
}
fn store_verified_frame_in(root:&Path,r:&Request,frame:&Path,observed_tick:i64,cancel:&AtomicBool)->Result<String,String>{
    let _guard=lock_extractor(cancel)?;
    if observed_tick!=r.tick||!source_valid(r){return Err("Frame does not identify this exact demo kill".into());}
    let stamp=stamp_path(frame).filter(|s|s.size>0&&s.size<=MAX_DIRECT_FRAME_BYTES).ok_or("Captured PNG missing or too large")?;
    if stamp.canonical==r.stamp.canonical {return Err("Frame and demo sources must be distinct".into());}
    let bytes=fs::read(frame).map_err(|e|e.to_string())?;
    if bytes.len() as u64!=stamp.size||stamp_path(frame).as_ref()!=Some(&stamp){return Err("Captured image changed".into());}
    if cancel.load(Ordering::Acquire){return Err("Thumbnail generation cancelled".into());}
    // Bounds protect our local decoder from huge dimensions; standard game
    // captures are well below this cap. Don't write or crop the source.
    if bytes.len()<24||&bytes[..8]!=b"\x89PNG\r\n\x1a\n"||&bytes[12..16]!=b"IHDR"{return Err("Captured frame is not a PNG".into());}
    let w=u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let h=u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    if w==0||h==0||w>8192||h>8192||u64::from(w)*u64::from(h)>32_000_000{return Err("Captured image dimensions unsupported".into());}
    let im=image::load_from_memory_with_format(&bytes,image::ImageFormat::Png).map_err(|e|e.to_string())?;
    let im=if w>MAX_WIDTH||h>MAX_HEIGHT {im.thumbnail(MAX_WIDTH,MAX_HEIGHT)}else{im};
    let mut output=std::io::Cursor::new(Vec::new());
    im.write_to(&mut output,image::ImageFormat::Png).map_err(|e|e.to_string())?;
    if cancel.load(Ordering::Acquire){return Err("Thumbnail generation cancelled".into());}
    store_image(root,r,Provenance::Frame{source:stamp,observed_tick},&output.into_inner())
}

fn prune(root:&Path,keep:&str){
    // Scope deletion to our own stamped cache file types. User videos,
    // demos and unrelated files in the application folder are never touched.
    let Ok(read)=fs::read_dir(root) else{return;};
    let mut images=Vec::new();
    let mut videos=Vec::new();
    let mut possibly_orphaned=Vec::new();
    let mut referenced=std::collections::BTreeSet::new();
    for e in read.flatten(){
        let name=e.file_name().to_string_lossy().into_owned();
        let p=e.path(); if !p.is_file(){continue;}
        let mtime=e.metadata().and_then(|m|m.modified()).unwrap_or(UNIX_EPOCH);
        if name.is_ascii() && name.len()==64+1+64+4 && valid_image_name(&name[..64],&name) &&
            is_digest(&name[..64]) && mtime.elapsed().is_ok_and(|d|d>Duration::from_secs(3600)) {
            possibly_orphaned.push((name.clone(),p.clone()));
        }
        if name.starts_with(".tmp-") && name.is_ascii() &&
            (name.ends_with("-data.tmp")||name.ends_with("-frame.png")) &&
            mtime.elapsed().is_ok_and(|d|d>Duration::from_secs(3600)) {
            let _=fs::remove_file(&p);
            continue;
        }
        if let Some(key)=name.strip_suffix(".video.json").filter(|k|is_digest(k)){
            videos.push((mtime,key.to_string(),p));continue;
        }
        if let Some(key)=name.strip_suffix(".json").filter(|k|is_digest(k)){
            if let Some(m)=read_json::<ImageRecord>(&p).filter(|m|m.request_key==key&&valid_image_name(key,&m.image_name)){
                referenced.insert(m.image_name.clone());
                let image=root.join(&m.image_name);
                let bytes=fs::metadata(&image).map_or(0,|m|m.len());
                images.push((mtime,key.to_string(),p,image,bytes));
            }
        }
    }
    for (name,p) in possibly_orphaned {
        if !referenced.contains(&name) && !name.starts_with(keep) {let _=fs::remove_file(p);}
    }
    images.sort_by_key(|x|x.0);
    videos.sort_by_key(|x|x.0);
    let mut count=images.len();
    let mut bytes=images.iter().map(|x|x.4).fold(0u64,u64::saturating_add);
    for (_,key,record,img,len) in images {
        if count<=MAX_CACHE_IMAGES&&bytes<=MAX_CACHE_BYTES{break;}
        if key==keep{continue;}
        // If a reader already had a path, deleting a cache frame only causes
        // a future cache miss, not source-data loss.
        if fs::remove_file(&record).is_ok(){
            let _=fs::remove_file(&img);count=count.saturating_sub(1);bytes=bytes.saturating_sub(len);
        }
    }
    let mut count=videos.len();
    for (_,key,p) in videos {
        if count<=MAX_REGISTERED{break;}
        if key!=keep&&fs::remove_file(p).is_ok(){count=count.saturating_sub(1);}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::Clip;

    struct Fixture{dir:PathBuf,demo:PathBuf}
    impl Fixture {
        fn new()->Self{
            let dir=std::env::temp_dir().join(format!("fraglight_thumb_fixture_{}_{}",std::process::id(),UNIQUE.fetch_add(1,Ordering::Relaxed)));
            fs::create_dir_all(&dir).unwrap();
            let demo=dir.join("fixture.dem");
            fs::write(&demo,b"fixture identity only").unwrap();
            Self{dir,demo}
        }
        fn cache(&self)->PathBuf{self.dir.join("cache")}
        fn entry(&self)->Entry{
            Entry{demo:self.demo.to_string_lossy().into_owned(),source_stamp:stamp_path(&self.demo),
                slot:2,clip:Clip{steamid:"11".into(),kills:2,kill_ticks:vec![80,120],raw_ticks:vec![80,120],..Clip::default()},
                ..Entry::default()}
        }
        fn request(&self)->Request{request_for(&self.entry(),&ClipSettings::default()).unwrap()}
        fn png(&self)->PathBuf{
            let f=self.dir.join("observed-fixture.png");
            image::RgbaImage::from_pixel(32,18,image::Rgba([120,50,12,255])).save(&f).unwrap();
            f
        }
    }
    impl Drop for Fixture{
        fn drop(&mut self){let _=fs::remove_dir_all(&self.dir);}
    }
    #[test]
    fn exact_request_uses_saved_stamp_and_actual_event_not_edges_or_name(){
        let f=Fixture::new();let c=ClipSettings::default();let mut e=f.entry();
        e.clip.start=1;e.clip.end=999;
        let r=request_for(&e,&c).unwrap();
        assert_eq!(r.tick,120);
        let earlier=request_for_tick(&e,&c,80).unwrap();
        assert_ne!(earlier.key(),r.key());
        assert!(request_for_tick(&e,&c,999).is_none());
        let alias=Request{demo:"some alternate alias".into(),..r.clone()};
        assert_eq!(alias.key(),r.key());
        assert_ne!(Request{player:"22".into(),..r.clone()}.key(),r.key());
        assert_ne!(Request{slot:3,..r.clone()}.key(),r.key());
        assert_ne!(Request{profile:"other-preview-settings".into(),..r.clone()}.key(),r.key());
        e.source_stamp=None;
        assert!(request_for(&e,&c).is_none());
        e.source_stamp=Some(r.stamp.clone());e.clip.kills=0;
        assert!(request_for(&e,&c).is_none());
    }
    #[test]
    fn real_png_cache_is_content_addressed_and_verifies_source(){
        let f=Fixture::new();let r=f.request();let png=f.png();let root=f.cache();
        let cancel=AtomicBool::new(false);
        assert_eq!(lookup_in(&root,&r),Status::Missing);
        assert!(store_verified_frame_in(&root,&r,&png,r.tick-1,&cancel).is_err());
        let ready=store_verified_frame_in(&root,&r,&png,r.tick,&cancel).unwrap();
        assert_eq!(lookup_in(&root,&r),Status::Ready(ready.clone()));
        let other=Request{tick:r.tick-1,..r.clone()};
        assert_eq!(lookup_in(&root,&other),Status::Missing);
        let other=Request{player:"22".into(),..r.clone()};
        assert_eq!(lookup_in(&root,&other),Status::Missing);
        let old=fs::read(&png).unwrap();
        fs::remove_file(&png).unwrap(); // temporary capture cleanup
        assert_eq!(lookup_in(&root,&r),Status::Ready(ready.clone()));
        // A later file reusing the captured frame path is not provenance.
        fs::write(&png,[old,b"changed".to_vec()].concat()).unwrap();
        assert_eq!(lookup_in(&root,&r),Status::Stale);
        fs::write(&f.demo,b"new demo identity").unwrap();
        assert_eq!(lookup_in(&root,&r),Status::Stale);
    }
    #[test]
    fn bad_metadata_and_png_never_become_ready(){
        let f=Fixture::new();let r=f.request();let root=f.cache();let png=f.png();let cancel=AtomicBool::new(false);
        let ready=store_verified_frame_in(&root,&r,&png,r.tick,&cancel).unwrap();
        let path=image_record(&root,&r.key());
        let mut m:ImageRecord=read_json(&path).unwrap();
        m.image_name="..\\fixture.dem".into();
        fs::write(&path,serde_json::to_vec(&m).unwrap()).unwrap();
        assert_eq!(lookup_in(&root,&r),Status::Missing);
        let ready2=store_verified_frame_in(&root,&r,&png,r.tick,&cancel).unwrap();
        assert_eq!(ready,ready2);
        let mut bytes=fs::read(&ready).unwrap();
        let last=bytes.len()-1;bytes[last]^=1;
        fs::write(&ready,bytes).unwrap();
        assert_eq!(lookup_in(&root,&r),Status::Missing);
        cancel.store(true,Ordering::Release);
        assert!(store_verified_frame_in(&root,&r,&png,r.tick,&cancel).is_err());
    }
    #[test]
    fn only_authenticated_video_with_exact_timestamp_can_be_registered(){
        let f=Fixture::new();let r=f.request();let root=f.cache();let video=f.dir.join("same-round-name.mp4");
        fs::write(&video,b"video identity fixture").unwrap();
        assert!(!video_record(&root,&r.key()).exists()); // filename does not establish a match
        assert!(register_video_in(&root,&r,&video,f64::NAN).is_err());
        assert!(register_video_in(&root,&r,&video,-0.001).is_err());
        assert!(register_video_in(&root,&r,&f.demo,0.).is_err());
        register_video_in(&root,&r,&video,1.234567).unwrap();
        let o:VideoObservation=read_json(&video_record(&root,&r.key())).unwrap();
        assert!(observation_valid(&r,&o));assert_eq!(o.micros,1_234_567);
        assert!(!observation_valid(&Request{tick:80,..r.clone()},&o));
        assert_eq!(lookup_in(&root,&r),Status::Missing); // no decoded image yet
        fs::write(&video,b"replacement video with different length").unwrap();
        assert!(!observation_valid(&r,&o));
    }
    #[test]
    fn pruning_is_bounded_and_never_touches_unrelated_files() {
        let f=Fixture::new();let root=f.cache();fs::create_dir(&root).unwrap();
        let r=f.request();
        let unrelated=root.join("user-video.mp4");fs::write(&unrelated,b"unchanged").unwrap();
        let keep=format!("{:064x}",MAX_CACHE_IMAGES);
        for i in 0..=MAX_CACHE_IMAGES {
            let key=format!("{i:064x}");
            let image_name=format!("{key}-{:064x}.png",i+1);
            let image=root.join(&image_name);fs::write(&image,b"fixture").unwrap();
            let m=ImageRecord{request_key:key.clone(),request:r.clone(),
                provenance:Provenance::Frame{source:r.stamp.clone(),observed_tick:r.tick},
                image_name,bytes:7,sha256:format!("{:064x}",i+1)};
            fs::write(image_record(&root,&key),serde_json::to_vec(&m).unwrap()).unwrap();
        }
        for i in 0..=MAX_REGISTERED {
            let key=format!("{i:064x}");
            fs::write(video_record(&root,&key),b"fixture").unwrap();
        }
        prune(&root,&keep);
        let all:Vec<_>=fs::read_dir(&root).unwrap().map(|e|e.unwrap().file_name().to_string_lossy().to_string()).collect();
        assert_eq!(all.iter().filter(|n|n.ends_with(".png")).count(),MAX_CACHE_IMAGES);
        assert_eq!(all.iter().filter(|n|n.ends_with(".json")&&!n.ends_with(".video.json")).count(),MAX_CACHE_IMAGES);
        assert_eq!(all.iter().filter(|n|n.ends_with(".video.json")).count(),MAX_REGISTERED);
        assert!(image_record(&root,&keep).is_file()&&video_record(&root,&keep).is_file());
        assert_eq!(fs::read(unrelated).unwrap(),b"unchanged");
        assert_eq!(fs::read(&f.demo).unwrap(),b"fixture identity only");
    }
    #[test]
    fn exact_output_seek_decodes_expected_color_when_local_ffmpeg_is_supplied(){
        // Set CLIPFORGE_THUMB_TEST_FFMPEG to installed FFmpeg for this optional
        // small real extraction test; no demo/game or external media required.
        let Some(ff)=std::env::var_os("CLIPFORGE_THUMB_TEST_FFMPEG").map(PathBuf::from)else{return;};
        let f=Fixture::new();let r=f.request();let root=f.cache();let video=f.dir.join("fixture.mp4");
        let s=Command::new(&ff).args(["-hide_banner","-loglevel","error","-y","-threads","1",
            "-f","lavfi","-i","color=c=red:s=64x36:r=20:d=0.5",
            "-f","lavfi","-i","color=c=blue:s=64x36:r=20:d=0.5",
            "-filter_complex","[0:v][1:v]concat=n=2:v=1:a=0[v]","-map","[v]",
            "-c:v","libx264","-threads","1","-pix_fmt","yuv420p"]).arg(&video).status().unwrap();
        assert!(s.success());
        let before=stamp_path(&video).unwrap();let cancel=AtomicBool::new(false);
        let mut a=observe_video(&r,&video,0.2).unwrap();
        assert!(extract_observation(&root,&r,a.clone(),&ff,&cancel).is_err());
        a.observed_tick=Some(r.tick+2);
        let p=extract_observation(&root,&r,a,&ff,&cancel).unwrap();
        let px=image::open(&p).unwrap().to_rgb8().get_pixel(15,9).0;
        assert!(px[0]>180&&px[2]<80,"{px:?}");
        let mut b=observe_video(&r,&video,0.8).unwrap();b.observed_tick=Some(r.tick+3);
        let p=extract_observation(&root,&r,b,&ff,&cancel).unwrap();
        let px=image::open(&p).unwrap().to_rgb8().get_pixel(15,9).0;
        assert!(px[2]>180&&px[0]<80,"{px:?}");
        assert_eq!(stamp_path(&video).unwrap(),before);
        assert_eq!(lookup_in(&root,&r),Status::Ready(p));
        let m:ImageRecord=read_json(&image_record(&root,&r.key())).unwrap();
        match m.provenance {Provenance::Video{observation}=>assert_eq!(observation.observed_tick,Some(r.tick+3)),_=>panic!("missing video proof")}
    }
}

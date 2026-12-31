//! Explicit, offline-only kill-frame acquisition. The ordinary recording
//! engine is not used (it owns different cfg files, game state and output).
use crate::thumbnail::{self, Request, Status};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

static CAPTURE: Mutex<()> = Mutex::new(());
static ACTIVE: AtomicBool = AtomicBool::new(false);

// Cross-process R9 guard. Windows closes the handle on crash; unlike a
// sentinel existence test, an old empty file itself never blocks a new job.
// File handles can be transferred into the asynchronous recording worker.
pub(crate) struct OperationGuard { _file:std::fs::File }

fn lock_path()->PathBuf {crate::util::data_dir().join("offline-capture-r9.lock")}

fn open_guard(create:bool)->std::io::Result<std::fs::File>{open_guard_at(&lock_path(),create)}

fn open_guard_at(p:&Path,create:bool)->std::io::Result<std::fs::File>{
    if create {std::fs::create_dir_all(p.parent().ok_or_else(||std::io::Error::other("Missing capture lock directory"))?)?;}
    let mut opts=std::fs::OpenOptions::new();
    opts.read(true).write(true).create(create);
    #[cfg(windows)]
    {use std::os::windows::fs::OpenOptionsExt;opts.share_mode(0);}
    opts.open(p)
}

pub(crate) fn operation_guard()->Result<OperationGuard,String>{
    open_guard(true).map(|file|OperationGuard{_file:file})
        .map_err(|_|"Another offline capture or recording is active; wait until it finishes".into())
}

/// Cross-instance check before preflight. The actual launch obtains and
/// retains the operation guard, so this check is informational, not the lock.
pub fn busy() -> bool {
    if ACTIVE.load(Ordering::Acquire){return true;}
    match open_guard(false){
        Ok(_)=>false,
        Err(e)=>e.kind()!=std::io::ErrorKind::NotFound,
    }
}

struct Active;
impl Active {
    fn new() -> Self {
        ACTIVE.store(true, Ordering::Release);
        Self
    }
}
impl Drop for Active {
    fn drop(&mut self) { ACTIVE.store(false, Ordering::Release); }
}

const FPS: u32 = 64;
const ARM_TICK: u32 = 96;
const MAX_BATCH: usize = 96;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Window { seek: u32, select: u32, start: u32, end: u32, slot: u32, frame: u32 }

fn window(r: &Request) -> Result<Window,String> {
    let tick = u32::try_from(r.tick).ok().filter(|&t| t > 0 && t <= u32::MAX-128)
        .ok_or("Invalid kill tick")?;
    if !(1..=10).contains(&r.slot) { return Err("Invalid demo player slot".into()); }
    let start = tick.saturating_sub(8).max(1);
    let select = start.saturating_sub(4).max(1);
    let seek = start.saturating_sub(128).max(1);
    let end = tick + 8;
    Ok(Window {seek,select,start,end,slot:r.slot,frame:tick-start+1})
}

#[derive(Debug,serde::Deserialize)]
struct CameraProof {player:String,tick:i64,offset:f64,samples:Vec<Pose>}
#[derive(Debug,serde::Deserialize)]
struct Pose {player:String,tick:i64,eye:[f64;3],pitch:f64,yaw:f64}
fn angle(a:f64,b:f64)->f64{((a-b+180.0).rem_euclid(360.0)-180.0).abs()}
/// Establish actual game time and independently match the native camera to
/// the requested player's demo poses. Reject an ambiguous nearby player.
fn choose_verified_frame(rows:&[[f64;8]],times:&[f64],w:&Window,proof:&CameraProof)->Result<(f64,i64),String>{
    let bad=||"Camera identity or near-kill timing could not be verified; no thumbnail was guessed".to_owned();
    if rows.len()!=times.len()||rows.len()<3||!proof.offset.is_finite()||rows.iter().flatten().any(|x|!x.is_finite()){return Err(bad());}
    let ticks:Vec<f64>=rows.iter().map(|r|(r[0]-proof.offset)*64.0).collect();
    if ticks.windows(2).any(|p|(p[1]-p[0]-1.0).abs()>0.15)||
       (ticks[0]-w.start as f64).abs()>8.0|| (ticks[ticks.len()-1]-(w.end-1) as f64).abs()>8.0{return Err(bad());}
    let match_pose=|row:&[f64;8],tick:f64|->bool{
        let mut target=f64::INFINITY;let mut other=f64::INFINITY;
        for p in &proof.samples {
            if (p.tick as f64-tick).abs()>6.0 {continue;}
            let xy=(row[1]-p.eye[0]).hypot(row[2]-p.eye[1]);let z=(row[3]-p.eye[2]).abs();
            let pitch=angle(row[5],p.pitch);let yaw=angle(row[6],p.yaw);
            let score=xy+z*0.65+pitch*0.35+yaw*0.35;
            if p.player==proof.player {if xy<=28.0&&z<=30.0&&pitch<=40.0&&yaw<=45.0{target=target.min(score);}}
            else {other=other.min(score);}
        }
        target.is_finite()&&other>target+10.0
    };
    let mut candidates:Vec<usize>=(0..rows.len()).filter(|&i|{
        let delta=ticks[i]-proof.tick as f64;
        delta>=-0.25&&delta<=8.25&&match_pose(&rows[i],ticks[i])&&
        ((i>0&&match_pose(&rows[i-1],ticks[i-1]))||(i+1<rows.len()&&match_pose(&rows[i+1],ticks[i+1])))
    }).collect();
    candidates.sort_by(|&a,&b|((ticks[a]-proof.tick as f64)-2.0).abs().total_cmp(&((ticks[b]-proof.tick as f64)-2.0).abs()));
    let &i=candidates.first().ok_or_else(bad)?;
    Ok((times[i],ticks[i].round() as i64))
}

fn path_arg(path: &Path) -> Result<String,String> {
    let s = path.to_str().ok_or("Capture path is not Unicode")?;
    // The local game console parses semicolons and quotes. Never pass an
    // untrusted command string or user filename through to it.
    if s.contains(['"', ';', '\r', '\n', '\0']) { return Err("Unsupported character in capture path".into()); }
    let s = s.strip_prefix(r"\\?\").unwrap_or(s);
    if s.starts_with("UNC\\") || s.starts_with("\\\\") { return Err("Preview capture requires a local path".into()); }
    Ok(s.replace('\\', "/"))
}

/// Unique prefix owned by us, no user-provided identifiers in commands.
fn valid_prefix(p: &str) -> bool {
    p.starts_with("cfthumb_") && p.len() < 80 && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b==b'_')
}

fn cfg_plan(prefix: &str, windows: &[Window], work: &Path, ff: Option<&Path>) -> Result<Vec<(String,String)>,String> {
    if !valid_prefix(prefix) || windows.is_empty() || windows.len() > MAX_BATCH { return Err("Invalid preview batch".into()); }
    let work = path_arg(work)?;
    if let Some(ff) = ff { path_arg(ff)?; }
    let mut files=Vec::new();
    let setting=format!("{prefix}_rec");
    // Video only used as a short local source for verified stills. Retain the
    // user's current native resolution/config and downscale inside FFmpeg.
    let encoder="-an -vf scale=640:-2 -c:v libx264 -preset ultrafast -crf 18 -pix_fmt yuv420p {QUOTE}{AFX_STREAM_PATH}\\video.mp4{QUOTE}";
    let mut header=String::from("demo_ui_mode 0\nmirv_streams record screen enabled 1\nmirv_streams record cam enabled 1\n");
    header+=&crate::rec::ffmpeg::hlae_setting(&setting,encoder,ff);
    header+=&format!("mirv_streams record screen settings {setting}\nmirv_streams record fps {FPS}\nmirv_streams record name \"{work}\"\n");
    header+=&format!("mirv_cmd clear\nmirv_cmd addAtTick {ARM_TICK} \"exec {prefix}_g000\"\n");
    files.push((prefix.into(),header));
    for (i,w) in windows.iter().enumerate() {
        let g=format!("{prefix}_g{i:03}");
        let s=format!("{prefix}_s{i:03}");
        let e=format!("{prefix}_e{i:03}");
        // Every seek goes to a preroll tick, then the POV is selected both
        // before capture and at its start because a seek can reset spectating.
        files.push((g,format!("mirv_cmd clear\nmirv_cmd addAtTick {} \"spec_player {}\"\nmirv_cmd addAtTick {} \"exec {s}\"\nmirv_cmd addAtTick {} \"exec {e}\"\ndemo_gototick {}\n",w.select,w.slot,w.start,w.end,w.seek)));
        files.push((s,format!("demo_ui_mode 0\nspec_player {}\nmirv_streams record start\n",w.slot)));
        let mut end=String::from("mirv_streams record end\nmirv_cmd clear\n");
        if i+1<windows.len() { end+=&format!("exec {prefix}_g{:03}\n",i+1); }
        else { end+=&format!("mirv_cmd addAtTick {} \"quit\"\n",w.end+64); }
        files.push((e,end));
    }
    Ok(files)
}

/// Confirm every scheduled record start/end executed in order, not merely
/// that files happen to exist. Names are unique to this specific run.
fn marker_progress(log:&str,prefix:&str,mut next:usize,n:usize)->usize {
    let mut rest=log;
    while next<n*2 {
        let phase=if next%2==0 {"s"}else{"e"};
        let i=next/2;
        let needle=format!("execing {prefix}_{phase}{i:03}");
        let Some(at)=rest.find(&needle)else{break;};
        rest=&rest[at+needle.len()..];
        next+=1;
    }
    next
}
#[cfg(test)]
fn markers(log:&str,prefix:&str,n:usize)->bool {marker_progress(log,prefix,0,n)==n*2}

fn fail_pending(r:&mut [Option<Result<String,String>>], err:&str) {
    for v in r.iter_mut().filter(|x|x.is_none()) { *v=Some(Err(err.to_owned())); }
}

/// Explicit UI action only. Ready/cached media and trustworthy registered
/// recordings take precedence; no game starts on selection or a cache lookup.
/// Results preserve request order; a failing demo does not hide other results.
pub fn generate(requests: Vec<Request>, cs2: &str, hlae: &str, cancel:&AtomicBool) -> Vec<(Request,Result<String,String>)> {
    let mut result:Vec<Option<Result<String,String>>> = requests.iter().map(|r| match thumbnail::lookup(r) {
        Status::Ready(path)=>Some(Ok(path)),
        Status::Stale if crate::demo::source_stamp(&r.demo).as_ref()==Some(&r.stamp)=>None,
        Status::Stale=>Some(Err("Demo changed; reopen it".into())),
        Status::Unavailable(e)=>Some(Err(e)),
        Status::Missing=>None,
    }).collect();
    if result.iter().any(|r|r.is_none()) {
        match CAPTURE.try_lock() {
            Ok(_guard)=>{
                match operation_guard(){
                    Ok(_operation)=>{
                        let _active=Active::new();
                        #[cfg(windows)]
                        native::generate_missing(&requests,&mut result,cs2,hlae,cancel);
                        #[cfg(not(windows))]
                        fail_pending(&mut result,"Offline preview capture requires Windows");
                    }
                    Err(e)=>fail_pending(&mut result,&e),
                }
            }
            Err(_)=>fail_pending(&mut result,"Another thumbnail capture is running"),
        }
    }
    requests.into_iter().zip(result.into_iter().map(|v|v.unwrap_or_else(||Err("Preview was not generated".into())))).collect()
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::{fs, io::{Read,Seek,SeekFrom,Write}, thread, time::{Duration,Instant}};
    use std::fs::OpenOptions;
    use std::os::windows::{io::AsRawHandle,process::CommandExt};
    use std::process::{Child,Command,Stdio};
    use std::sync::atomic::AtomicU64;
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{CloseHandle,INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    use windows_sys::Win32::System::Threading::{OpenProcess,OpenThread,ResumeThread,PROCESS_QUERY_LIMITED_INFORMATION,THREAD_SUSPEND_RESUME};
    static NEXT:AtomicU64=AtomicU64::new(0);

    fn idle() -> Result<(),String> {
        let running=processes()?;
        if running.iter().any(|(name,_)| matches!(name.as_str(),"cs2.exe"|"csgo.exe"|"hlae.exe"|"ffmpeg.exe")) {
            return Err("Close CS2/HLAE or wait for the recording/export to finish, then generate previews".into());
        }
        Ok(())
    }

    fn processes() -> Result<Vec<(String,u32)>,String> {
        unsafe {
            let snap=CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS,0);
            if snap==INVALID_HANDLE_VALUE { return Err("Cannot verify that the game is idle".into()); }
            let mut e:PROCESSENTRY32W=std::mem::zeroed();
            e.dwSize=size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snap,&mut e)==0 {
                CloseHandle(snap);return Err("Cannot verify running processes".into());
            }
            let mut out=Vec::new();
            loop {
                let len=e.szExeFile.iter().position(|&x|x==0).unwrap_or(e.szExeFile.len());
                out.push((String::from_utf16_lossy(&e.szExeFile[..len]).to_ascii_lowercase(),e.th32ProcessID));
                if Process32NextW(snap,&mut e)==0 { break; }
            }
            CloseHandle(snap);
            Ok(out)
        }
    }
    fn game_idle() -> bool {
        processes().is_ok_and(|v|!v.iter().any(|(n,_)|matches!(n.as_str(),"cs2.exe"|"csgo.exe"|"hlae.exe")))
    }

    // Same Windows job-object ownership mechanism as the existing offline
    // CS:GO comparison recorder. Here HLAE starts suspended so no child can
    // escape before assignment. Closing the job ONLY stops its own processes.
    #[repr(C)]
    #[derive(Default)]
    struct Limits {
        process_time:i64,job_time:i64,flags:u32,min_set:usize,max_set:usize,
        processes:u32,affinity:usize,priority:u32,scheduling:u32,io:[u64;6],memory:[usize;4],
    }
    #[link(name="kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(security:*const c_void,name:*const u16)->*mut c_void;
        fn SetInformationJobObject(job:*mut c_void,class:i32,info:*const c_void,size:u32)->i32;
        fn AssignProcessToJobObject(job:*mut c_void,process:*mut c_void)->i32;
        fn IsProcessInJob(process:*mut c_void,job:*mut c_void,result:*mut i32)->i32;
    }
    struct Job(*mut c_void);
    impl Job {
        fn new()->Result<Self,String>{
            let job=Self(unsafe{CreateJobObjectW(std::ptr::null(),std::ptr::null())});
            let limits=Limits{flags:0x2000,..Default::default()};
            if job.0.is_null() || unsafe{SetInformationJobObject(job.0,9,(&raw const limits).cast(),size_of::<Limits>() as u32)}==0 {
                Err(format!("Preview process isolation unavailable: {}",std::io::Error::last_os_error()))
            } else {Ok(job)}
        }
        fn has(&self,pid:u32)->bool{
            unsafe{
                let p=OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,0,pid);
                if p.is_null(){return false;}
                let mut inside=0;
                let ok=IsProcessInJob(p,self.0,&mut inside)!=0;
                CloseHandle(p);ok&&inside!=0
            }
        }
        fn spawn(&self,cmd:&mut Command)->Result<Child,String>{
            // CREATE_SUSPENDED | CREATE_NO_WINDOW: assign before HLAE can
            // launch any process. Never use global taskkill or process names.
            cmd.creation_flags(0x00000004|0x08000000);
            let mut child=cmd.spawn().map_err(|e|format!("Cannot start installed offline recorder: {e}"))?;
            let result=(||->Result<(),String>{
                if unsafe{AssignProcessToJobObject(self.0,child.as_raw_handle())}==0 {
                    return Err("Could not isolate preview recorder".into());
                }
                let tid=single_thread(child.id())?;
                unsafe{
                    let h=OpenThread(THREAD_SUSPEND_RESUME,0,tid);
                    if h.is_null(){return Err("Could not resume isolated preview recorder".into());}
                    let n=ResumeThread(h);CloseHandle(h);
                    if n!=1 {return Err("Preview recorder thread state was unexpected".into());}
                }
                Ok(())
            })();
            if let Err(e)=result {let _=child.kill();let _=child.wait();return Err(e);}
            Ok(child)
        }
    }
    impl Drop for Job {fn drop(&mut self){if !self.0.is_null(){unsafe{CloseHandle(self.0);}}}}

    fn single_thread(pid:u32)->Result<u32,String>{
        unsafe{
            let snap=CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD,0);
            if snap==INVALID_HANDLE_VALUE{return Err("Cannot isolate preview recorder thread".into());}
            let mut e:THREADENTRY32=std::mem::zeroed();e.dwSize=size_of::<THREADENTRY32>() as u32;
            let mut ids=Vec::new();
            if Thread32First(snap,&mut e)!=0 {
                loop {
                    if e.th32OwnerProcessID==pid{ids.push(e.th32ThreadID);}
                    if Thread32Next(snap,&mut e)==0 {break;}
                }
            }
            CloseHandle(snap);
            if ids.len()!=1 {return Err("Preview recorder did not start in a suspended single-thread state".into());}
            Ok(ids[0])
        }
    }

    struct Work{dir:PathBuf,keep:bool}
    impl Work{
        fn new()->Result<Self,String>{
            let dir=std::env::temp_dir().join(format!("fraglight_thumb_{}_{}_{}",std::process::id(),crate::util::now_ms(),NEXT.fetch_add(1,Ordering::Relaxed)));
            fs::create_dir(&dir).map_err(|e|e.to_string())?;
            Ok(Self{dir,keep:false})
        }
    }
    impl Drop for Work {
        fn drop(&mut self){
            if self.keep{return;}
            // Recursive cleanup is limited to the exact unique directory we
            // created, still contained in the OS temp directory.
            if let (Ok(root),Ok(target))=(fs::canonicalize(std::env::temp_dir()),fs::canonicalize(&self.dir)){
                if target.parent()==Some(root.as_path())&&target.file_name().is_some_and(|n|n.to_string_lossy().starts_with("fraglight_thumb_")){
                    let _=fs::remove_dir_all(target);
                }
            }
        }
    }

    // The game might save its current settings even though this preview sets
    // no graphics or persistent console variables. Save only the active
    // account's existing cs2_* cfg files; restore exact bytes after OUR
    // isolated game exits, never while another game is running.
    fn active_cfg()->Result<PathBuf,String>{
        let id=crate::steam::reg(r"HKCU\Software\Valve\Steam\ActiveProcess","ActiveUser")
            .and_then(|v|u64::from_str_radix(v.trim_start_matches("0x"),16).ok()).filter(|&id|id>0)
            .ok_or("No active Steam account")?;
        let root=crate::steam::steam_root();
        if root.is_empty(){return Err("Steam configuration folder unavailable".into());}
        fs::canonicalize(Path::new(&root).join("userdata").join(id.to_string()).join("730/local/cfg"))
            .map_err(|_|"Cannot preserve CS2 configuration before preview capture".into())
    }

    struct Snapshot{cfg:PathBuf,files:Vec<(PathBuf,PathBuf)>}
    impl Snapshot{
        fn save(work:&mut Work)->Result<Self,String>{
            let cfg=active_cfg()?;
            let backup=work.dir.join("config-backup");
            fs::create_dir(&backup).map_err(|e|e.to_string())?;
            let mut files=Vec::new();
            for entry in fs::read_dir(&cfg).map_err(|e|e.to_string())? {
                let entry=entry.map_err(|e|e.to_string())?;
                let name=entry.file_name();
                if !name.to_string_lossy().starts_with("cs2_"){continue;}
                let ty=entry.file_type().map_err(|e|e.to_string())?;
                if !ty.is_file() || ty.is_symlink(){continue;}
                let path=fs::canonicalize(entry.path()).map_err(|e|e.to_string())?;
                if path.parent()!=Some(cfg.as_path()){return Err("Unexpected CS2 configuration path".into());}
                let dest=backup.join(name);
                fs::copy(&path,&dest).map_err(|e|format!("Could not preserve CS2 settings: {e}"))?;
                files.push((path,dest));
            }
            if files.is_empty(){return Err("No existing CS2 settings could be backed up".into());}
            // A crash or failed restore leaves the backups recoverable.
            work.keep=true;
            Ok(Self{cfg,files})
        }
        fn restore(&self)->Result<(),String>{
            if !game_idle() || active_cfg()?!=self.cfg {
                return Err("CS2 or the Steam account changed; settings backup retained".into());
            }
            for (p,b) in &self.files {
                if !game_idle(){return Err("Another game opened; settings backup retained".into());}
                let bytes=fs::read(b).map_err(|e|e.to_string())?;
                if fs::read(p).is_ok_and(|v|v==bytes){continue;}
                // Refuse to overwrite a substituted or new path.
                if fs::canonicalize(p).ok().as_deref()!=Some(p.as_path()){
                    return Err("CS2 configuration path changed; settings backup retained".into());
                }
                let tmp=p.with_extension(format!("fraglight-thumb-{}-{}.tmp",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
                let mut file=OpenOptions::new().create_new(true).write(true).open(&tmp).map_err(|e|e.to_string())?;
                let result=file.write_all(&bytes).and_then(|_|file.sync_all());
                drop(file);
                let result=result.and_then(|_|fs::rename(&tmp,p));
                if let Err(e)=result {
                    let _=fs::remove_file(&tmp);
                    return Err(format!("CS2 settings restore incomplete: {e}; backup retained"));
                }
                if fs::read(p).ok().as_deref()!=Some(bytes.as_slice()){return Err("CS2 settings verification failed; backup retained".into());}
            }
            Ok(())
        }
    }

    struct Configs(Vec<PathBuf>);
    impl Configs{
        fn create(dir:&Path,files:Vec<(String,String)>)->Result<Self,String>{
            let mut owned=Self(Vec::new());
            for (name,body) in files {
                if !valid_prefix(&name){return Err("Invalid temporary preview cfg name".into());}
                let p=dir.join(format!("{name}.cfg"));
                let mut f=OpenOptions::new().write(true).create_new(true).open(&p).map_err(|e|format!("Cannot create own preview cfg: {e}"))?;
                owned.0.push(p);
                f.write_all(body.as_bytes()).map_err(|e|e.to_string())?;
            }
            Ok(owned)
        }
    }
    impl Drop for Configs{fn drop(&mut self){for p in &self.0{let _=fs::remove_file(p);}}}

    fn local_hlae(current:&str)->Result<PathBuf,String>{
        let p=PathBuf::from(current);
        let fallback=crate::rec::hlae::own_dir().join("HLAE.exe");
        let p=if p.is_absolute()&&p.is_file()&&p.file_name().is_some_and(|n|n.eq_ignore_ascii_case("hlae.exe")){p}else{fallback};
        if !p.is_absolute()||!p.is_file(){return Err("Installed HLAE is missing; configure it before generating previews".into());}
        Ok(p)
    }
    fn local_cs2(cs2:&str)->Result<PathBuf,String>{
        let p=PathBuf::from(cs2);
        if !p.is_absolute()||!p.is_file()||!p.file_name().is_some_and(|n|n.eq_ignore_ascii_case("cs2.exe")){
            return Err("Configure the local CS2 executable before generating previews".into());
        }
        Ok(p)
    }
    fn hook(hlae:&Path)->Result<PathBuf,String>{
        let parent=hlae.parent().ok_or("Invalid HLAE path")?;
        [parent.join("x64/AfxHookSource2.dll"),parent.join("AfxHookSource2.dll")].into_iter()
            .find(|p|p.is_file()).ok_or("Installed Source 2 recording hook is missing".into())
    }
    fn log_tail(path:&Path)->String{
        let Ok(mut f)=fs::File::open(path)else{return String::new();};
        let Ok(m)=f.metadata()else{return String::new();};
        let _=f.seek(SeekFrom::Start(m.len().saturating_sub(128*1024)));
        let mut buf=Vec::new();let _=f.take(128*1024).read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    }
    fn takes(dir:&Path,n:usize)->Option<Vec<PathBuf>>{
        let mut rows=Vec::new();
        for entry in fs::read_dir(dir).ok()?.flatten(){
            if !entry.file_type().ok()?.is_dir(){continue;}
            let name=entry.file_name().to_string_lossy().into_owned();
            let Some(id)=name.strip_prefix("take").and_then(|s|s.parse::<u32>().ok())else{continue;};
            let video=entry.path().join("video.mp4");
            if !fs::metadata(&video).is_ok_and(|m|m.is_file()&&m.len()>0){return None;}
            rows.push((id,video));
        }
        rows.sort_by_key(|r|r.0);
        if rows.len()!=n||rows.windows(2).any(|p|p[1].0!=p[0].0+1){return None;}
        Some(rows.into_iter().map(|(_,p)|p).collect())
    }

    /// Confirm the actual short take contains the expected number of evenly
    /// spaced decoded game frames, then use its measured presentation time
    /// for the kill+one-tick frame. A short/truncated/mis-mapped take stays
    /// unavailable, rather than producing a misleading thumbnail.
    fn verified_frame_time(p:&Path,w:&Window,ff:&Path,cancel:&AtomicBool)->Result<Vec<f64>,String>{
        let want=(w.end-w.start) as usize;
        if want==0||want>32||w.frame as usize>=want{return Err("Invalid preview frame window".into());}
        if !fs::metadata(p).is_ok_and(|m|m.is_file()&&m.len()>0&&m.len()<=32*1024*1024){
            return Err("Unexpected preview take size".into());
        }
        let log=p.with_file_name("fraglight-frame-proof.log");
        let file=OpenOptions::new().create_new(true).write(true).open(&log).map_err(|e|e.to_string())?;
        let mut cmd=Command::new(ff);
        cmd.args(["-nostdin","-hide_banner","-loglevel","info","-i"]).arg(p)
            .args(["-map","0:v:0","-an","-vf","showinfo","-frames:v",&(want+2).to_string(),"-f","null","-"])
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::from(file));
        crate::util::no_window(&mut cmd);
        let mut child=cmd.spawn().map_err(|e|e.to_string())?;
        let deadline=Instant::now()+Duration::from_secs(12);
        let status=loop{
            if cancel.load(Ordering::Acquire)||Instant::now()>=deadline{
                let _=child.kill();let _=child.wait();
                return Err("Preview frame verification cancelled or timed out".into());
            }
            match child.try_wait(){
                Ok(Some(s))=>break s,
                Ok(None)=>thread::sleep(Duration::from_millis(75)),
                Err(e)=>{let _=child.kill();let _=child.wait();return Err(e.to_string());}
            }
        };
        if !status.success(){return Err("Could not decode the preview take".into());}
        let text=fs::read_to_string(&log).map_err(|e|e.to_string())?;
        let times:Vec<f64>=text.lines().filter(|l|l.contains("showinfo")&&l.contains("pts_time:"))
            .filter_map(|l|l.split("pts_time:").nth(1)?.split_whitespace().next()?.parse().ok()).collect();
        if times.len()!=want||times.iter().any(|t|!t.is_finite())||
            times.first().is_none_or(|t|t.abs()>0.002)||
            times.windows(2).any(|p|((p[1]-p[0])-1.0/FPS as f64).abs()>0.002){
            return Err("Preview timing could not be verified; no frame was guessed".into());
        }
        Ok(times)
    }

    fn camera_rows(video:&Path)->Result<Vec<[f64;8]>,String>{
        let dir=video.parent().ok_or("Missing take directory")?;
        let paths:Vec<_>=fs::read_dir(dir).map_err(|e|e.to_string())?.flatten()
            .filter(|e|e.path().extension().is_some_and(|x|x.eq_ignore_ascii_case("cam"))&&e.file_type().is_ok_and(|t|t.is_file()&&!t.is_symlink())).map(|e|e.path()).collect();
        if paths.len()!=1||!fs::metadata(&paths[0]).is_ok_and(|m|m.len()>0&&m.len()<128*1024){return Err("Native camera proof missing or ambiguous".into());}
        let text=fs::read_to_string(&paths[0]).map_err(|e|e.to_string())?;
        let mut rows=Vec::new();
        for line in text.lines().map(str::trim).filter(|l|l.starts_with(|c:char|c=='-'||c.is_ascii_digit())){
            let v:Vec<f64>=line.split_whitespace().map(str::parse).collect::<Result<_,_>>().map_err(|_|"Invalid native camera row")?;
            rows.push(v.try_into().map_err(|_|"Invalid native camera columns")?);
        }
        Ok(rows)
    }

    fn run_group(reqs:&[Request],cs2:&Path,hlae:&Path,ff:&Path,cancel:&AtomicBool)->Result<Vec<Result<String,String>>,String>{
        if cancel.load(Ordering::Acquire){return Err("Preview generation cancelled".into());}
        idle()?;
        let first=reqs.first().ok_or("No preview targets")?;
        if reqs.iter().any(|r|r.stamp!=first.stamp||crate::demo::source_stamp(&r.demo).as_ref()!=Some(&r.stamp)){
            return Err("Demo changed; reopen it".into());
        }
        let windows=reqs.iter().map(window).collect::<Result<Vec<_>,_>>()?;
        let mut work=Work::new()?;
        let copy=work.dir.join("preview.dem");
        // Even the local game/recorder only ever receives our disposable copy.
        fs::copy(&first.stamp.canonical,&copy).map_err(|e|format!("Cannot prepare preview demo copy: {e}"))?;
        if crate::demo::source_stamp(&first.demo).as_ref()!=Some(&first.stamp){
            return Err("Demo changed during preview preparation".into());
        }
        let request_json=serde_json::to_string(&reqs.iter().map(|r|serde_json::json!({"player":r.player,"tick":r.tick})).collect::<Vec<_>>()).map_err(|e|e.to_string())?;
        let camera=crate::node::run("thumbcam.cjs",&[copy.to_str().ok_or("Non-Unicode demo path")?,&request_json])?;
        let proofs:Vec<CameraProof>=serde_json::from_str(&camera).map_err(|e|format!("Invalid native camera references: {e}"))?;
        if proofs.len()!=reqs.len()||proofs.iter().zip(reqs).any(|(p,r)|p.player!=r.player||p.tick!=r.tick||p.samples.len()>1000||!p.offset.is_finite()) {return Err("Selected kill camera references do not match".into());}
        let out=work.dir.join("takes");fs::create_dir(&out).map_err(|e|e.to_string())?;
        let cfg=cs2.ancestors().nth(3).ok_or("Invalid CS2 path")?.join("csgo/cfg");
        if !cfg.is_dir(){return Err("CS2 cfg folder is missing".into());}
        let log=cfg.parent().ok_or("Invalid CS2 cfg path")?.join("console.log");
        let prefix=format!("cfthumb_{}_{}_{}",std::process::id(),crate::util::now_ms(),NEXT.fetch_add(1,Ordering::Relaxed));
        let ff_arg=crate::rec::ffmpeg::for_hlae(&hlae.to_string_lossy());
        let files=cfg_plan(&prefix,&windows,&out,ff_arg.as_deref())?;
        let _configs=Configs::create(&cfg,files)?;
        let dll=hook(hlae)?;
        let snapshot=Snapshot::save(&mut work)?;

        let captured=(||->Result<Vec<PathBuf>,String>{
            idle()?;
            if cancel.load(Ordering::Acquire){return Err("Preview generation cancelled".into());}
            // Existing local recorder's ordinary offline demo launch mode only.
            // No config changes, no game connect command, no updater or added hooks.
            let line=format!("-steam -insecure -novid -condebug +demo_ui_mode 0 +playdemo \"{}\" +exec {prefix}",path_arg(&copy)?);
            let mut cmd=Command::new(hlae);
            cmd.args(["-customLoader","-noGui","-autoStart","-hookDllPath"]).arg(&dll)
                .arg("-programPath").arg(cs2).arg("-cmdLine").arg(line)
                .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            let job=Job::new()?;
            let mut child=job.spawn(&mut cmd)?;
            let deadline=Instant::now()+Duration::from_secs(100+reqs.len() as u64*8);
            let mut seen=false;
            let mut seen_markers=0usize;
            let mut stable:Option<(Vec<u64>,Instant)>=None;
            let result=loop{
                if cancel.load(Ordering::Acquire){break Err("Preview generation cancelled".into());}
                let processes=processes()?;
                let games:Vec<_>=processes.iter().filter(|(n,_)|n=="cs2.exe").map(|(_,p)|*p).collect();
                if games.iter().any(|&p|!job.has(p)){break Err("Another CS2 process opened; stopped only our preview".into());}
                seen|=!games.is_empty();
                if seen_markers<windows.len()*2 {
                    seen_markers=marker_progress(&log_tail(&log),&prefix,seen_markers,windows.len());
                }
                let complete=seen_markers==windows.len()*2;
                if complete {
                    if let Some(paths)=takes(&out,windows.len()){
                        let sizes:Vec<_>=paths.iter().map(|p|fs::metadata(p).map_or(0,|m|m.len())).collect();
                        if stable.as_ref().is_some_and(|(old,at)|old==&sizes&&at.elapsed()>Duration::from_secs(2)){
                            break Ok(paths);
                        }
                        if stable.as_ref().is_none_or(|(old,_)|old!=&sizes){stable=Some((sizes,Instant::now()));}
                    }
                }
                if seen&&games.is_empty()&&!complete{break Err("CS2 closed before every scheduled thumbnail was recorded".into());}
                if Instant::now()>=deadline{break Err("Offline preview did not finish in time; no frame was guessed".into());}
                thread::sleep(Duration::from_millis(250));
            };
            // Kill-on-close only includes our suspended-launch process tree.
            drop(job);
            let _=child.wait();
            result
        })();

        // Allow Steam to finish writing configuration from this isolated run.
        let until=Instant::now()+Duration::from_secs(8);
        while !game_idle()&&Instant::now()<until{thread::sleep(Duration::from_millis(200));}
        thread::sleep(Duration::from_millis(1500));
        match snapshot.restore() {
            Ok(())=>work.keep=false,
            Err(e)=>return Err(format!("{e}. Backup: {}",work.dir.join("config-backup").display())),
        }
        let paths=captured?;
        // Never associate by filename guess. All scheduled start/end markers
        // and consecutive takes are confirmed before extracting any frame.
        Ok(reqs.iter().zip(windows.iter()).zip(paths.iter()).zip(proofs.iter()).map(|(((r,w),p),proof)|{
            if cancel.load(Ordering::Acquire){return Err("Preview generation cancelled".into());}
            let times=verified_frame_time(p,w,ff,cancel)?;
            let rows=camera_rows(p)?;
            let (seconds,observed)=choose_verified_frame(&rows,&times,w,proof)?;
            log::info!("Verified native thumbnail: selected tick {}, observed tick {}, source POV matched, frame time {:.4}",r.tick,observed,seconds);
            #[cfg(test)] println!("Verified native camera: selected tick {}, observed tick {}, source POV matched, frame time {:.4}",r.tick,observed,seconds);
            thumbnail::extract_camera_verified(r,p,seconds,observed,ff,cancel)
        }).collect())
    }

    pub(super) fn generate_missing(requests:&[Request],result:&mut [Option<Result<String,String>>],cs2:&str,hlae:&str,cancel:&AtomicBool){
        if let Err(e)=idle(){fail_pending(result,&e);return;}
        if cancel.load(Ordering::Acquire){fail_pending(result,"Preview generation cancelled");return;}
        // Ordinary raw takes lack independent camera identity/time proof.
        // Only previously verified PNGs may satisfy the direct preview cache.
        if result.iter().all(|r|r.is_some()){return;}
        if cancel.load(Ordering::Acquire){fail_pending(result,"Preview generation cancelled");return;}
        let (cs2,hlae)=match (local_cs2(cs2),local_hlae(hlae)){
            (Ok(a),Ok(b))=>(a,b),
            (Err(e),_)|(_,Err(e))=>{fail_pending(result,&e);return;}
        };
        let Some(ff)=crate::rec::ffmpeg::find(&hlae.to_string_lossy())else{fail_pending(result,"Installed FFmpeg unavailable");return;};
        let mut groups:BTreeMap<PathBuf,Vec<usize>>=BTreeMap::new();
        let mut seen=0;
        for (i,r) in requests.iter().enumerate(){
            if result[i].is_some(){continue;}
            if crate::demo::source_stamp(&r.demo).as_ref()!=Some(&r.stamp){result[i]=Some(Err("Demo changed; reopen it".into()));continue;}
            if seen>=MAX_BATCH {result[i]=Some(Err("Preview batch limit reached; generate remaining previews again".into()));continue;}
            seen+=1;
            groups.entry(r.stamp.canonical.clone()).or_default().push(i);
        }
        for ids in groups.into_values(){
            if cancel.load(Ordering::Acquire){break;}
            let mut unique:Vec<Request>=Vec::new();
            let mut reverse:Vec<Vec<usize>>=Vec::new();
            let mut keys:HashMap<(String,u32,i64,String),usize>=HashMap::new();
            for i in ids {
                let r=&requests[i];
                let key=(r.player.clone(),r.slot,r.tick,r.profile.clone());
                if let Some(&j)=keys.get(&key){reverse[j].push(i);}
                else{
                    keys.insert(key,unique.len());unique.push(r.clone());reverse.push(vec![i]);
                }
            }
            match run_group(&unique,&cs2,&hlae,&ff,cancel){
                Ok(values)=>for (v,idxs) in values.into_iter().zip(reverse){for i in idxs{result[i]=Some(v.clone());}},
                Err(e)=>for idxs in reverse{for i in idxs{result[i]=Some(Err(e.clone()));}},
            }
        }
        fail_pending(result,if cancel.load(Ordering::Acquire){"Preview generation cancelled"}else{"No verified frame available"});
    }

    #[cfg(test)]
    mod authorized_live_test {
        use super::*;
        use sha2::{Digest,Sha256};
        /// Explicit opt-in local offline playback, never run in ordinary tests.
        /// Run only when the user has authorized the short test and game/encoder
        /// processes are freshly confirmed idle; no playback on CI or startup.
        #[test]
        #[ignore = "requires explicit owner-approved local offline CS2 playback"]
        fn one_authorized_offline_thumbnail(){
            assert!(matches!(std::env::var("FRAGLIGHT_THUMB_TEST_APPROVED").as_deref(),Ok("1")),"Explicit offline-test authorization required");
            let data=PathBuf::from(std::env::var("CLIPFORGE_DATA").expect("isolated test data required"));
            assert!(data.is_absolute()&&data.file_name().is_some_and(|n|n.to_string_lossy().starts_with("fraglight-r9-thumbtest-")),"Use isolated thumbnail-test data");
            let demo=std::env::var("FRAGLIGHT_THUMB_TEST_DEMO").expect("explicit disposable demo required");
            let cs2=std::env::var("FRAGLIGHT_THUMB_TEST_CS2").expect("explicit local CS2 exe required");
            let hlae=std::env::var("FRAGLIGHT_THUMB_TEST_HLAE").expect("explicit installed HLAE exe required");
            assert!(Path::new(&demo).file_name().is_some_and(|n|n.to_string_lossy().starts_with("thumbtest-")),"Only a disposable test copy is allowed");
            idle().expect("game or encoder is not idle");
            let hash=|p:&Path| {
                let mut file=fs::File::open(p).unwrap();
                let mut sha=Sha256::new();
                let mut buf=[0u8;65536];
                loop{let n=file.read(&mut buf).unwrap();if n==0{break;}sha.update(&buf[..n]);}
                format!("{:x}",sha.finalize())
            };
            let settings=||->BTreeMap<PathBuf,String>{
                let cfg=active_cfg().unwrap();
                fs::read_dir(cfg).unwrap().flatten()
                    .filter(|e|e.file_type().is_ok_and(|t|t.is_file()&&!t.is_symlink())&&e.file_name().to_string_lossy().starts_with("cs2_"))
                    .map(|e|(e.path(),hash(&e.path()))).collect()
            };
            let before_hash=hash(Path::new(&demo));
            let original_settings=settings();
            assert!(!original_settings.is_empty());
            let parsed=crate::demo::load_archive_demo(&demo).expect("read-only demo parse failed").parsed;
            let k=parsed.single_kills.iter().find(|k|k.id.tick>5000&&k.clip.hs>0&&k.clip.slot.is_some_and(|s|(1..=10).contains(&s))&&
                k.clip.defuse_spans.as_ref().is_none_or(|spans|spans.iter().all(|d|k.id.tick<d.start||k.id.tick>=d.end))).expect("No suitable verified single frag");
            let req=Request{demo:demo.clone(),stamp:parsed.source_stamp.clone().expect("source fingerprint"),
                player:k.clip.steamid.clone(),slot:k.clip.slot.unwrap(),tick:k.id.tick,profile:thumbnail::PROFILE.into()};
            println!("Authorized offline test: POV={} tick={} slot={} round={}",k.clip.name,req.tick,req.slot,k.id.round);
            assert_eq!(thumbnail::lookup(&req),Status::Missing,"Use a fresh isolated fixture cache");
            idle().expect("game or encoder became active");
            let outcomes=generate(vec![req.clone()],&cs2,&hlae,&AtomicBool::new(false));
            let after=settings();
            assert_eq!(hash(Path::new(&demo)),before_hash,"Disposable demo changed");
            for (p,h) in &original_settings{assert_eq!(after.get(p),Some(h),"Original CS2 settings bytes changed: {}",p.display());}
            println!("Settings verified: {} original files byte-identical; {} new files",original_settings.len(),after.keys().filter(|p|!original_settings.contains_key(*p)).count());
            let (r,outcome)=outcomes.into_iter().next().expect("preview result");
            assert_eq!(r,req);
            let image_path=outcome.expect("Offline take did not produce a verified thumbnail");
            let image=image::open(&image_path).expect("PNG could not be decoded");
            assert!(image.width()>0&&image.height()>0&&image.width()<=640&&image.height()<=360);
            assert_eq!(thumbnail::lookup(&req),Status::Ready(image_path.clone()));
            println!("Verified real preview: {} ({}x{})",image_path,image.width(),image.height());
        }
    }

}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn exact_preview_plan_has_only_owned_offline_commands_and_distinct_povs(){
        let w=[Window{seek:862,select:986,start:990,end:1006,slot:3,frame:9},Window{seek:1862,select:1986,start:1990,end:2006,slot:7,frame:9}];
        let files=cfg_plan("cfthumb_123_1",&w,Path::new("C:/tmp/own"),None).unwrap();
        assert_eq!(files.len(),7);
        let s=files.iter().map(|(_,v)|v.as_str()).collect::<Vec<_>>().join("\n");
        assert!(s.contains("mirv_cmd addAtTick 990 \"exec cfthumb_123_1_s000\""));
        assert!(s.contains("mirv_cmd addAtTick 1990 \"exec cfthumb_123_1_s001\""));
        assert!(s.contains("spec_player 3\nmirv_streams record start"));
        assert!(s.contains("spec_player 7\nmirv_streams record start"));
        for forbidden in ["exec demo.cfg","connect ","sv_cheats","viewmodel_","mat_","-width","bind ","cl_drawhud"]{assert!(!s.contains(forbidden));}
        assert!(cfg_plan("not-owned",&w,Path::new("C:/tmp/own"),None).is_err());
        assert!(cfg_plan("cfthumb_1",&w,Path::new("C:/bad;connect"),None).is_err());
    }
    #[test]
    fn verified_frame_uses_game_clock_and_unique_pov(){
        let w=Window{seek:862,select:986,start:990,end:1006,slot:3,frame:9};
        let mut proof=CameraProof{player:"target".into(),tick:998,offset:200.0,samples:vec![]};
        for t in 980..1020 {proof.samples.push(Pose{player:"target".into(),tick:t,eye:[0.,0.,64.],pitch:0.,yaw:179.});proof.samples.push(Pose{player:"other".into(),tick:t,eye:[200.,0.,64.],pitch:0.,yaw:0.});}
        let rows:Vec<_>=(990..1006).map(|t|[200.0+t as f64/64.,0.,0.,64.,0.,0.,-179.,90.]).collect();
        let times:Vec<_>=(0..16).map(|n|n as f64/64.).collect();
        assert_eq!(choose_verified_frame(&rows,&times,&w,&proof).unwrap(),(10./64.,1000));
        let wrong:Vec<_>=rows.iter().map(|r|{let mut r=*r;r[1]=200.;r[6]=0.;r}).collect();
        assert!(choose_verified_frame(&wrong,&times,&w,&proof).is_err());
        assert!(choose_verified_frame(&rows[..15],&times,&w,&proof).is_err());
        for p in &mut proof.samples {if p.player=="other"{p.eye=[0.,0.,64.];p.yaw=179.;}}
        assert!(choose_verified_frame(&rows,&times,&w,&proof).is_err());
    }
    #[cfg(windows)]
    #[test]
    fn exclusive_operation_file_blocks_a_second_handle_and_releases_on_drop(){
        let dir=std::env::temp_dir().join(format!("fraglight_r9_lock_test_{}_{}",std::process::id(),crate::util::now_ms()));
        std::fs::create_dir(&dir).unwrap();
        let path=dir.join("operation.lock");
        let first=open_guard_at(&path,true).unwrap();
        assert!(open_guard_at(&path,true).is_err());
        drop(first);
        let second=open_guard_at(&path,true).unwrap();
        drop(second);
        std::fs::remove_file(&path).unwrap();std::fs::remove_dir(&dir).unwrap();
    }
    #[test]
    fn markers_must_be_complete_and_ordered(){
        let p="cfthumb_1";
        let a="execing cfthumb_1_s000\nexecing cfthumb_1_e000\nexecing cfthumb_1_s001\nexecing cfthumb_1_e001";
        assert!(markers(a,p,2));
        assert!(!markers(a,p,3));
        assert!(!markers("execing cfthumb_1_e000\nexecing cfthumb_1_s000",p,1));
        assert!(!markers(a,"cfthumb_2",2));
    }
}


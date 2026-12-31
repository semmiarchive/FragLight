// Offline recording requests a borderless window at the chosen capture size.
// Mega quality retains its existing temporary primary-monitor mode switch if
// necessary. Listed modes and a successful change request are NOT proof of
// actual game-window dimensions, active virtual super resolution, or capture
// resolution; the read-only launch verifier below observes them separately.
//
// The mode is changed dynamically, not written to the registry (dwflags = 0), so even after a reboot
// or crash Windows goes back to normal. There's also a marker file: if the app died mid-recording,
// the resolution is restored on next launch (same idea as the CS2 video settings in reshade.rs).
use std::{fs, path::{Path,PathBuf}, time::{SystemTime,UNIX_EPOCH}};

use serde::Serialize;

use windows_sys::Win32::{
    Foundation::{CloseHandle,FILETIME,HWND,LPARAM,POINT,RECT},
    Graphics::Gdi::{ChangeDisplaySettingsExW,ClientToScreen,EnumDisplayDevicesW,EnumDisplaySettingsW,
        GetMonitorInfoW,MonitorFromPoint,MonitorFromWindow,DEVMODEW,DISPLAY_DEVICEW,DISP_CHANGE_SUCCESSFUL,
        DM_PELSHEIGHT,DM_PELSWIDTH,ENUM_CURRENT_SETTINGS,HMONITOR,MONITORINFOEXW,MONITOR_DEFAULTTOPRIMARY,MONITOR_DEFAULTTONEAREST},
    System::Threading::{OpenProcess,GetProcessTimes,QueryFullProcessImageNameW,PROCESS_QUERY_LIMITED_INFORMATION},
    UI::{HiDpi::{SetThreadDpiAwarenessContext,DPI_AWARENESS_CONTEXT,DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
        WindowsAndMessaging::{EnumWindows,GetClientRect,GetWindowLongW,GetWindowTextW,GetWindowThreadProcessId,
            IsIconic,IsWindowVisible,GWL_STYLE,WS_CAPTION,WS_THICKFRAME}},
};

// Borderless has no title bar / resizable frame padding. A capture matching
// the active monitor pixels can fit exactly; never force another aspect/size.
pub(crate) fn capture_dimensions(w:u32,h:u32,scale:u32)->Option<(u32,u32)> {
    if !crate::settings::valid_dimensions(w,h) || !matches!(scale,1|2) {return None;}
    Some((w.checked_mul(scale)?,h.checked_mul(scale)?))
}

fn marker() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("clipforge").join("display_raised")
}

fn devmode() -> DEVMODEW {
    let mut dm: DEVMODEW = unsafe { std::mem::zeroed() };
    dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
    dm
}

pub fn current() -> Option<(u32, u32)> {
    let mut dm = devmode();
    let ok = unsafe { EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut dm) } != 0;
    ok.then_some((dm.dmPelsWidth, dm.dmPelsHeight))
}

// Enumerated modes of the primary display. A mode can be available for many
// reasons; enumeration doesn't tell whether a driver feature is enabled.
fn modes() -> Vec<(u32, u32)> {
    let mut v = Vec::new();
    let mut i = 0;
    // Bound a corrupt/virtual driver's mode list.
    while i<4096 {
        let mut dm=devmode();
        if unsafe { EnumDisplaySettingsW(std::ptr::null(), i, &mut dm) }==0 {break;}
        if dm.dmPelsWidth>0 && dm.dmPelsHeight>0 && !v.contains(&(dm.dmPelsWidth,dm.dmPelsHeight)) {
            v.push((dm.dmPelsWidth,dm.dmPelsHeight));
        }
        i+=1;
    }
    v
}

fn fits((sw, sh): (u32, u32), w: u32, h: u32) -> bool {
    w>0 && h>0 && sw>=w && sh>=h
}

// smallest mode that fits the requested borderless client dimensions
pub fn pick(modes: &[(u32, u32)], w: u32, h: u32) -> Option<(u32, u32)> {
    modes.iter().copied().filter(|&m| fits(m, w, h)).min_by_key(|&(a, b)| a as u64 * b as u64)
}

// None = current mode/mode enumeration unavailable. Do not invent a warning.
pub fn primary_can_fit(w:u32,h:u32)->Option<bool> {
    if current().is_some_and(|c| fits(c,w,h)) {return Some(true);}
    let available=modes();
    if available.is_empty() {return None;}
    Some(pick(&available,w,h).is_some())
}
pub fn can_fit(w:u32,h:u32)->bool {primary_can_fit(w,h)==Some(true)}

// Preserve the existing opt-in Mega temporary display switch. Ok(None):
// already fits; Ok(Some): requested mode accepted by the driver. The caller
// re-reads the current mode next to launch; acceptance is not a readback.
pub fn raise_for(w: u32, h: u32) -> Result<Option<(u32, u32)>, String> {
    if current().is_some_and(|c| fits(c, w, h)) { return Ok(None); }
    let (mw,mh)=pick(&modes(),w,h).ok_or(t!("No suitable mode was enumerated for the primary display to fit {w}x{h}",w,h))?;
    let mut dm = devmode();
    dm.dmPelsWidth = mw;
    dm.dmPelsHeight = mh;
    dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT;
    let _ = fs::create_dir_all(marker().parent().unwrap_or(&std::env::temp_dir()));
    let _ = fs::write(marker(), format!("{mw}x{mh}"));
    let r = unsafe { ChangeDisplaySettingsExW(std::ptr::null(), &dm, std::ptr::null_mut(), 0, std::ptr::null()) };
    if r != DISP_CHANGE_SUCCESSFUL {
        let _ = fs::remove_file(marker());
        return Err(t!("the driver didn't switch the display to {mw}x{mh} (code {r})", mw, mh, r));
    }
    Ok(Some((mw, mh)))
}

// Restore the normal resolution (from the registry) if we raised it
pub fn restore() {
    if !marker().exists() { return; }
    unsafe { ChangeDisplaySettingsExW(std::ptr::null(), std::ptr::null(), std::ptr::null_mut(), 0, std::ptr::null()) };
    let _ = fs::remove_file(marker());
}

// For the Mega quality panel: the primary display and an available candidate
// mode (already the doubled frame). Adapter refers to the displayed device,
// not an inferred render GPU or evidence of VSR/DSR.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UltraCheck {
    screen: Option<(u32, u32)>,
    mode: Option<(u32, u32)>,
    fits_now: bool,
    vendor: &'static str, // "amd" | "nvidia" | "intel" | "other"
    gpu: Option<String>,
}

fn vendor_of(name: &str) -> &'static str {
    let n = name.to_lowercase();
    if n.contains("nvidia") || n.contains("geforce") || n.contains("rtx") || n.contains("quadro") { "nvidia" }
    else if n.contains("amd") || n.contains("radeon") { "amd" }
    else if n.contains("intel") { "intel" }
    else { "other" }
}

// Find the adapter for this actual display device rather than guessing from a
// list of installed GPUs (e.g. an iGPU can drive a monitor while RTX renders).
fn display_adapter(device:&str)->Option<String> {
    for i in 0..128 {
        let mut dd=DISPLAY_DEVICEW::default();
        dd.cb=std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
        if unsafe{EnumDisplayDevicesW(std::ptr::null(),i,&mut dd,0)}==0 {break;}
        if wide_name(&dd.DeviceName).eq_ignore_ascii_case(device) {
            let name=wide_name(&dd.DeviceString);
            return (!name.is_empty()).then_some(name);
        }
    }
    None
}

pub fn ultra_check(width: u32, height: u32) -> UltraCheck {
    (move || {
        let screen = current();
        let fits_now = screen.is_some_and(|c| fits(c, width, height));
        let gpu=primary_monitor().and_then(|m|display_adapter(&m.name));
        UltraCheck {
            screen,
            mode: if fits_now { None } else { pick(&modes(), width, height) },
            fits_now,
            vendor: gpu.as_deref().map_or("other", vendor_of),
            gpu,
        }
    })()
}

// Win32 geometry is evidence about the window, not DXGI exclusive-fullscreen
// state or the HLAE encoder's backbuffer. The raw video is checked separately.
#[derive(Debug,Clone,PartialEq,Eq)]
pub(crate) struct MonitorState {
    pub name:String,
    pub mode:Option<(u32,u32)>,
    pub hz:Option<u32>,
    bounds:[i32;4],
}
fn wide_name(b:&[u16])->String {
    let n=b.iter().position(|&x|x==0).unwrap_or(b.len());
    String::from_utf16_lossy(&b[..n])
}
fn monitor_state(m:HMONITOR)->Option<MonitorState> {
    if m.is_null(){return None;}
    let mut info=MONITORINFOEXW::default();
    info.monitorInfo.cbSize=std::mem::size_of::<MONITORINFOEXW>() as u32;
    let ptr: *mut MONITORINFOEXW = &mut info;
    if unsafe{GetMonitorInfoW(m,ptr.cast())}==0{return None;}
    let r=info.monitorInfo.rcMonitor;
    let name=wide_name(&info.szDevice);
    if name.is_empty(){return None;}
    let mut dm=devmode();
    let ok=unsafe{EnumDisplaySettingsW(info.szDevice.as_ptr(),ENUM_CURRENT_SETTINGS,&mut dm)}!=0;
    let mode=(ok && dm.dmPelsWidth>0 && dm.dmPelsHeight>0).then_some((dm.dmPelsWidth,dm.dmPelsHeight));
    let hz=(ok && dm.dmDisplayFrequency>1).then_some(dm.dmDisplayFrequency);
    Some(MonitorState{name,mode,hz,bounds:[r.left,r.top,r.right,r.bottom]})
}
pub(crate) fn primary_monitor()->Option<MonitorState> {
    // Windows desktop origin belongs to the primary display. This is only an
    // assumption before launch, never presented as the actual CS2 monitor.
    monitor_state(unsafe{MonitorFromPoint(POINT{x:0,y:0},MONITOR_DEFAULTTOPRIMARY)})
}
fn monitor_text(m:Option<&MonitorState>)->String {
    let Some(m)=m else{return t!("unknown monitor").to_string();};
    let Some((w,h))=m.mode else{return format!("{} · {}",m.name,t!("active mode unavailable"));};
    if let Some(hz)=m.hz {format!("{} · {w}×{h} · {hz} Hz",m.name)} else {format!("{} · {w}×{h}",m.name)}
}
pub(crate) fn planned_window_text(expected:(u32,u32))->String {
    let (w,h)=expected;
    let primary=primary_monitor();
    let monitor=monitor_text(primary.as_ref());
    t!("Launch: requested borderless window {w}×{h}. Primary display before launch: {monitor}. The game's actual display will be checked after loading.",w,h,monitor).to_string()
}

#[derive(Debug,Clone,PartialEq,Eq)]
pub(crate) struct WindowSnapshot {
    pid:u32,
    hwnd:usize,
    pub client:(u32,u32),
    decorated:bool,
    pub monitor:Option<MonitorState>,
    covers_monitor:Option<bool>,
}
fn near_size(a:(u32,u32),b:(u32,u32))->bool {
    a.0.abs_diff(b.0)<=2 && a.1.abs_diff(b.1)<=2
}
fn covers(a:[i32;4],b:[i32;4])->bool {
    a.into_iter().zip(b).all(|(x,y)|x.abs_diff(y)<=2)
}
impl WindowSnapshot {
    pub(crate) fn report(&self,expected:(u32,u32))->(String,bool) {
        let mode=if self.decorated {t!("window with frame")}
            else if self.covers_monitor==Some(true){t!("borderless window covering monitor")}
            else if self.covers_monitor==Some(false){t!("borderless window not covering monitor")}
            else {t!("borderless window, monitor coverage unknown")};
        let monitor=monitor_text(self.monitor.as_ref());
        let (w,h)=expected;
        let (cw,ch)=self.client;
        let active_mode=self.monitor.as_ref().and_then(|m|m.mode);
        let chosen_matches_monitor=active_mode.is_some_and(|m|near_size(m,expected));
        let warning=self.decorated || !near_size(self.client,expected) || (chosen_matches_monitor && self.covers_monitor==Some(false));
        let mut text=t!("Game window check: requested borderless {w}×{h}; observed {mode}, client {cw}×{ch}px; active display {monitor}. This is window geometry, not proof of the recorded frame or exclusive fullscreen.",w,h,mode,cw,ch,monitor).to_string();
        if active_mode.is_some_and(|m|!near_size(m,expected)) && self.covers_monitor==Some(false) && near_size(self.client,expected) && !self.decorated {
            text.push_str(" ");
            text.push_str(t!("The chosen capture size differs from the monitor; keeping it without stretching or forcing fullscreen."));
        }
        (text,warning)
    }
}

// Thread-local coordinate virtualization only. Restore immediately after the
// read; never alter system DPI, the window, its styles or display settings.
struct PhysicalDpi(DPI_AWARENESS_CONTEXT);
impl PhysicalDpi {
    fn enter()->Option<Self> {
        let previous=unsafe{SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)};
        if previous.is_null() { None } else { Some(Self(previous)) }
    }
}
impl Drop for PhysicalDpi {
    fn drop(&mut self){unsafe{SetThreadDpiAwarenessContext(self.0);}}
}
fn filetime(ft:FILETIME)->u64 { ((ft.dwHighDateTime as u64)<<32)|ft.dwLowDateTime as u64 }
fn launch_filetime(since:SystemTime)->Option<u64> {
    let d=since.duration_since(UNIX_EPOCH).ok()?;
    d.as_secs().checked_mul(10_000_000)?.checked_add((d.subsec_nanos()/100) as u64)?.checked_add(116_444_736_000_000_000)
}
fn owned_process(pid:u32,expected:&Path,not_before:u64)->bool {
    if pid==0{return false;}
    let h=unsafe{OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,0,pid)};
    if h.is_null(){return false;}
    // Only OS metadata from this process, no memory access, commands or input.
    let result=(||->Option<bool>{
        let mut path=vec![0u16;32768];let mut len=path.len() as u32;
        if unsafe{QueryFullProcessImageNameW(h,0,path.as_mut_ptr(),&mut len)}==0 || len as usize>path.len(){return None;}
        let image=fs::canonicalize(PathBuf::from(String::from_utf16_lossy(&path[..len as usize]))).ok()?;
        let (mut created,mut exited,mut kernel,mut user)=(FILETIME::default(),FILETIME::default(),FILETIME::default(),FILETIME::default());
        if unsafe{GetProcessTimes(h,&mut created,&mut exited,&mut kernel,&mut user)}==0{return None;}
        Some(image.to_string_lossy().eq_ignore_ascii_case(&expected.to_string_lossy()) && filetime(created)>=not_before)
    })();
    unsafe{CloseHandle(h);}
    result==Some(true)
}

pub(crate) fn observe_game_window(cs2:&str,launched_at:SystemTime)->Option<WindowSnapshot> {
    let expected=fs::canonicalize(cs2).ok()?;
    let not_before=launch_filetime(launched_at)?;
    // Without physical-pixel coordinates, do not claim a DPI-sensitive size.
    let _dpi=PhysicalDpi::enter()?;
    struct Find {expected:PathBuf,not_before:u64,best:Option<WindowSnapshot>}
    unsafe extern "system" fn each(h:HWND,data:LPARAM)->i32 {
        unsafe {
            let state=&mut *(data as *mut Find);
            if IsWindowVisible(h)==0 || IsIconic(h)!=0{return 1;}
            let mut title=[0u16;128];
            let n=GetWindowTextW(h,title.as_mut_ptr(),title.len() as i32);
            if n<=0 || !String::from_utf16_lossy(&title[..n as usize]).eq_ignore_ascii_case("Counter-Strike 2"){return 1;}
            let mut pid=0;
            GetWindowThreadProcessId(h,&mut pid);
            if !owned_process(pid,&state.expected,state.not_before){return 1;}
            let mut client=RECT::default();
            if GetClientRect(h,&mut client)==0{return 1;}
            let mut a=POINT{x:client.left,y:client.top};
            let mut b=POINT{x:client.right,y:client.bottom};
            if ClientToScreen(h,&mut a)==0 || ClientToScreen(h,&mut b)==0{return 1;}
            let w=b.x.saturating_sub(a.x);let hi=b.y.saturating_sub(a.y);
            if w<160 || hi<160{return 1;}
            let style=GetWindowLongW(h,GWL_STYLE) as u32;
            if style==0{return 1;}
            let decorated=style&(WS_CAPTION|WS_THICKFRAME)!=0;
            let monitor=monitor_state(MonitorFromWindow(h,MONITOR_DEFAULTTONEAREST));
            let covers_monitor=monitor.as_ref().map(|m|covers([a.x,a.y,b.x,b.y],m.bounds));
            let snapshot=WindowSnapshot{pid,hwnd:h as usize,client:(w as u32,hi as u32),decorated,monitor,covers_monitor};
            let area=|s:&WindowSnapshot|u64::from(s.client.0)*u64::from(s.client.1);
            if state.best.as_ref().is_none_or(|old|area(&snapshot)>area(old)){state.best=Some(snapshot);}
        }
        1
    }
    let mut finder=Find{expected,not_before,best:None};
    unsafe{EnumWindows(Some(each),&mut finder as *mut Find as LPARAM);}
    finder.best
}

// Only report stable observations after the real demo-ready marker. A splash,
// minimization, DPI transition or moving window resets the consecutive count.
#[derive(Default)]
pub(crate) struct StableWindow {last:Option<WindowSnapshot>,count:u8}
impl StableWindow {
    pub(crate) fn sample(&mut self,snapshot:Option<WindowSnapshot>)->Option<WindowSnapshot> {
        if snapshot.is_none(){self.last=None;self.count=0;return None;}
        if self.last==snapshot{self.count=self.count.saturating_add(1);}
        else{self.last=snapshot;self.count=1;}
        if self.count>=4{self.last.clone()}else{None}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // read-only: shows what this PC has (cargo test -- --ignored --nocapture)
    #[test]
    #[ignore]
    fn show_modes_here() {
        println!("current {:?}", current());
        println!("4:3 x2 -> {:?}, 1080p x2 -> {:?}", pick(&modes(), 2560, 1920), pick(&modes(), 3840, 2160));
        println!("can_fit 4:3 {} 1080p {}", can_fit(2560, 1920), can_fit(3840, 2160));
    }

    #[test]
    fn validates_selected_and_doubled_capture_dimensions() {
        assert_eq!(capture_dimensions(1440,1080,1),Some((1440,1080)));
        assert_eq!(capture_dimensions(1920,1080,2),Some((3840,2160)));
        assert_eq!(capture_dimensions(3840,2160,2),Some((7680,4320)));
        assert_eq!(capture_dimensions(0,1080,1),None);
        assert_eq!(capture_dimensions(1921,1080,1),None);
        assert_eq!(capture_dimensions(u32::MAX,1080,2),None);
        assert_eq!(capture_dimensions(1920,1080,3),None);
    }
    #[test]
    fn window_report_distinguishes_coverage_requested_size_and_actual_monitor() {
        let secondary=MonitorState{name:"DISPLAY2".into(),mode:Some((2560,1440)),hz:Some(144),bounds:[-2560,0,0,1440]};
        assert!(covers([-2560,0,0,1440],secondary.bounds));
        assert!(!covers([-2560,0,-1120,1080],secondary.bounds));
        let mut sample=WindowSnapshot{pid:1,hwnd:2,client:(1440,1080),decorated:false,monitor:Some(secondary),covers_monitor:Some(false)};
        assert!(!sample.report((1440,1080)).1); // explicit 4:3 preserved, not stretched
        assert!(sample.report((2560,1440)).1); // expected vs actual mismatch
        sample.decorated=true;
        assert!(sample.report((1440,1080)).1); // frame contrary to borderless request
        sample.decorated=false;sample.client=(2560,1440);
        assert!(sample.report((2560,1440)).1); // covers false despite matching mode
        sample.covers_monitor=Some(true);
        assert!(!sample.report((2560,1440)).1);
        sample.monitor=None;sample.covers_monitor=None;
        assert!(!sample.report((2560,1440)).1); // unknown is not a false warning
        let mut stable=StableWindow::default();
        for _ in 0..3{assert!(stable.sample(Some(sample.clone())).is_none());}
        assert!(stable.sample(Some(sample.clone())).is_some());
        assert!(stable.sample(None).is_none());
        assert!(stable.sample(Some(sample)).is_none());
    }

    #[test]
    fn picks_smallest_mode_that_fits_the_window() {
        let m = [(1920, 1080), (2560, 1440), (3840, 2160), (5120, 2880), (7680, 4320)];
        // 4:3 doubled still needs a taller mode; capture aspect is unchanged.
        assert_eq!(pick(&m, 2560, 1920), Some((3840, 2160)));
        // A borderless 3840×2160 client fits a 4K active mode exactly.
        assert_eq!(pick(&m, 3840, 2160), Some((3840, 2160)));
        assert_eq!(pick(&[(1920, 1080)], 2560, 1920), None);
    }
}

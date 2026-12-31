// Clip settings (video, effects, camera, sound), same field format as the cf-clip key.
// Stored in clip.json. With nothing saved, the video format comes from the default video settings.
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Fx {
    pub slowmo: bool,
    pub damage: bool,
    pub xray: bool,
    pub hide_demo_ui: bool,
    /// Execute the user-owned demo.cfg only for a new offline demo recording.
    pub load_cfg: bool,
    /// full: the game's HUD, match: ClipForge HUD, game: as in game (mirv_pov), killfeed: killfeed only
    pub hud: String,
    pub keys: bool,
    pub cam_victim: bool,
    pub replay_mark: bool,
    pub replay_voice: bool,
    pub voice_tail: bool,
    pub cam_orbit: bool,
    pub kill_flash: bool,
    pub flash_color: String,
    pub hs_zoom: bool,
    /// edit pack: punch-in and glitch on kills, cinema bars, color grade with glow
    pub edit_fx: bool,
    /// and its parts: the last kill from the side, the hit on the kill, cinema bars, cold color
    pub edit_side: bool,
    pub edit_hit: bool,
    pub edit_bars: bool,
    pub edit_color: bool,
    /// the flight into the player's head at the start, and the lyrics of the track in the map
    pub edit_fly: bool,
    pub edit_words: bool,
    pub rtx: bool,
    /// Optional custom recording look. Previous looks still use rtx/ultra.
    pub reshade_custom: bool,
    pub reshade_preset: String,
    /// Verified, app-managed immutable preset copy (not the user's original path).
    pub reshade_custom_path: String,
    pub reshade_custom_name: String,
    pub ultra: bool,
    pub potato: bool,
    pub engine_quality: crate::rec::video_quality::EngineQuality,
    /// Retain the last custom native graphics choices across regular presets.
    #[serde(default)]
    pub engine_graphics: Option<crate::rec::video_quality::EngineGraphics>,
    /// Pixel world (rec/pixel.rs) and its parts
    pub pixel: bool,
    pub pixel_weapons: bool,
    pub pixel_hud: bool,
    pub pixel_sounds: bool,
    /// 0: no music, otherwise the track number
    pub pixel_track: u32,
}

impl Fx {
    pub fn select_engine_quality(&mut self, quality:crate::rec::video_quality::EngineQuality) {
        use crate::rec::video_quality::{EngineGraphics,EngineQuality};
        if quality==EngineQuality::Custom && self.engine_graphics.is_none() {
            self.engine_graphics=Some(EngineGraphics::from_preset(self.engine_quality));
        }
        self.engine_quality=quality;
    }
    pub fn active_engine_graphics(&self)->Option<crate::rec::video_quality::EngineGraphics> {
        (self.engine_quality==crate::rec::video_quality::EngineQuality::Custom).then(||self.engine_graphics.unwrap_or_default())
    }

    pub fn pixel_parts(&self) -> crate::rec::pixel::Parts {
        crate::rec::pixel::Parts { weapons: self.pixel && self.pixel_weapons, hud: self.pixel && self.pixel_hud, sounds: self.pixel && self.pixel_sounds }
    }
    /// HUD of the recording: the pixel one is drawn over the game's own full HUD
    pub fn hud_mode(&self) -> &str {
        if self.pixel_parts().hud { "full" } else { &self.hud }
    }
}

impl Default for Fx {
    fn default() -> Self {
        Fx {
            slowmo: false,
            damage: false,
            xray: false,
            hide_demo_ui: true,
            load_cfg: false,
            hud: "full".into(),
            keys: false,
            cam_victim: true,
            replay_mark: true,
            replay_voice: false,
            voice_tail: true,
            cam_orbit: false,
            kill_flash: false,
            flash_color: "pink".into(),
            hs_zoom: false,
            edit_fx: false,
            edit_side: true,
            edit_hit: true,
            edit_bars: true,
            edit_color: true,
            edit_fly: true,
            edit_words: true,
            rtx: false,
            reshade_custom: false,
            reshade_preset: "ice".into(),
            reshade_custom_path: String::new(),
            reshade_custom_name: String::new(),
            ultra: false,
            potato: false,
            engine_quality: Default::default(),
            engine_graphics: None,
            pixel: false,
            pixel_weapons: true,
            pixel_hud: true,
            pixel_sounds: true,
            pixel_track: 1,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Pad {
    pub before: f64,
    pub after: f64,
}
impl Default for Pad {
    fn default() -> Self {
        Pad { before: 1.5, after: 2.0 }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Viewmodel {
    pub fov: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub bob: bool,
}
impl Default for Viewmodel {
    fn default() -> Self {
        Viewmodel { fov: 68.0, x: 2.5, y: 0.0, z: -1.5, bob: false }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Merge {
    pub on: bool,
    pub keep: bool,
}
impl Default for Merge {
    fn default() -> Self {
        Merge { on: true, keep: false }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ClipSettings {
    pub fx: Fx,
    /// none | all | team | enemy
    pub voice: String,
    pub fps: u32,
    pub blur: bool,
    pub blur_samples: u32,
    pub blur_short: bool,
    pub fov: u32,
    pub aspect: String,
    pub stretch: bool,
    pub res_id: String,
    pub custom_res_id: Option<String>,
    pub trim: bool,
    pub pad: Pad,
    pub vm: Viewmodel,
    pub use_gpu: bool,
        pub merge: Merge,
    pub cut_gaps: bool,
    /// Optional per-round combination of consecutive selected individual kills.
    /// Independent of the final video merge toggle.
    pub combine_individual_frags: bool,
    pub tail_secs: u32,
    /// track picked on the Sound step and its loudness, 0..1
    pub music: Option<crate::music::Track>,
    pub music_vol: f32,
}

impl Default for ClipSettings {
    fn default() -> Self {
        ClipSettings {
            fx: Fx::default(),
            voice: "none".into(),
            fps: 120,
            blur: true,
            blur_samples: 3,
            blur_short: false,
            fov: 90,
            aspect: "16:9".into(),
            stretch: true,
            res_id: "1920x1080".into(),
            custom_res_id: None,
            trim: true,
            pad: Pad::default(),
            vm: Viewmodel::default(),
            use_gpu: true,
            merge: Merge::default(),
            cut_gaps: true,
            combine_individual_frags: false,
            tail_secs: 4,
            music: None,
            music_vol: 0.7,
        }
    }
}

/// Resolution presets: id → (Mbit/s for the size estimate, crf)
pub fn bitrate(res_id: &str) -> (u32, u32) {
    match res_id {
        "1280x720" => (12, 20),
        "1920x1080" => (20, 18),
        "2560x1440" => (40, 16),
        "3840x2160" => (80, 15),
        "960x720" => (10, 20),
        "1280x960" => (14, 18),
        "1440x1080" => (16, 17),
        "1600x1200" => (18, 17),
        "1080x1080" => (16, 18),
        "1080x1920" => (20, 18),
        "720x1280" => (12, 20),
        _ => crate::settings::parse_resolution(res_id).map_or((20, 18), |(w,h)| {
            let pixels = u64::from(w) * u64::from(h);
            let mbps = ((pixels * 20 + 1_036_800) / 2_073_600).clamp(8,160) as u32;
            let crf = if pixels <= 1_000_000 { 20 } else if pixels <= 1_500_000 { 18 }
                else if pixels <= 2_200_000 { 17 } else if pixels <= 4_000_000 { 16 } else { 15 };
            (mbps, crf)
        }),
    }
}

pub const BLUR_SAMPLES: [u32; 3] = [3, 6, 12];
pub const MAX_REC_FPS: u32 = 960;
pub const GAP: (u32, u32, u32) = (10, 3, 5);

/// The dead time between two kills that are far apart, its first and last tick. None: they are close together
pub fn dead_time(a: i64, b: i64) -> Option<(i64, i64)> {
    const LEAST: i64 = 3;
    let (from, to) = (a + GAP.1 as i64 * 64, b - GAP.2 as i64 * 64);
    (b - a > GAP.0 as i64 * 64 && to - from >= LEAST * 64).then_some((from, to))
}

pub const TAIL_SECS: (u32, u32, u32) = (2, 12, 4);

impl ClipSettings {
    /// How many times more frames are recorded than end up in the video (rec_mult in render.rs)
    pub fn rec_mult(&self) -> u32 {
        let blur = if self.blur { 3.max(self.blur_samples.min(MAX_REC_FPS / self.fps.max(1))) } else { 1 };
        blur.max(if self.fx.slowmo { 3 } else { 1 })
    }
    /// Resolution for the aspect ratio: the saved preset or custom value, validated.
    pub fn res(&self) -> (&str, &str, &str, u32, u32) {
        crate::settings::resolve_resolution(&self.aspect, &self.res_id)
    }
}

fn file() -> PathBuf {
    crate::util::data_dir().join("clip.json")
}

// R9 deliberately ignores unknown Fx fields when it saves clip.json. Keep
// only the R10 preset draft in a separate app-owned file, never the active look.
#[derive(Deserialize, Serialize)]
#[serde(rename_all="camelCase")]
struct CustomLookDraft {
    preset:String,
    imported_path:String,
    imported_name:String,
}
fn custom_draft_file()->PathBuf {crate::util::data_dir().join("reshade-custom-r10.json")}
fn has_custom_fields(raw:&serde_json::Value)->bool {
    raw.get("fx").and_then(|v|v.as_object()).is_some_and(|o|
        ["reshadeCustom","reshadePreset","reshadeCustomPath","reshadeCustomName"].iter().any(|k|o.contains_key(*k)))
}
fn valid_name(s:&str)->bool {
    !s.is_empty() && s.len()<=1024 && !s.chars().any(|c|c.is_control() || matches!(c,'/'|'\\'|':'))
}
fn restore_custom_draft(f:&mut Fx) {
    let path=custom_draft_file();
    let Ok(meta)=fs::symlink_metadata(&path) else {return;};
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len()>16*1024 {return;}
    let Ok(bytes)=fs::read(path) else {return;};
    let Ok(draft)=serde_json::from_slice::<CustomLookDraft>(&bytes) else {return;};
    let validate=crate::rec::reshade::validate_selection;
    if validate(true,false,true,&draft.preset,&draft.imported_path).is_err() {return;}
    f.reshade_preset=draft.preset;
    if !draft.imported_path.is_empty() && validate(true,false,true,"imported",&draft.imported_path).is_ok() {
        f.reshade_custom_path=draft.imported_path;
        f.reshade_custom_name=if valid_name(&draft.imported_name) {draft.imported_name} else {String::new()};
    }
    // Never set reshade_custom, rtx, ultra or potato from the compatibility file.
}
fn save_custom_draft(f:&Fx)->Result<(),String> {
    use std::io::Write;
    let path=custom_draft_file();
    let draft=CustomLookDraft {preset:f.reshade_preset.clone(), imported_path:f.reshade_custom_path.clone(),
        imported_name:f.reshade_custom_name.clone()};
    let raw=serde_json::to_vec_pretty(&draft).map_err(|e|e.to_string())?;
    if raw.len()>16*1024 {return Err("ReShade preset draft is too large.".into());}
    if fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink() && m.len()<=16*1024)
        && fs::read(&path).is_ok_and(|old|old==raw) {return Ok(());}
    let time=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e|e.to_string())?.as_nanos();
    let tmp=path.with_extension(format!("json.{time}.tmp"));
    let mut file=fs::OpenOptions::new().create_new(true).write(true).open(&tmp).map_err(|e|e.to_string())?;
    if let Err(e)=file.write_all(&raw).and_then(|()|file.sync_all()) {
        drop(file);let _=fs::remove_file(&tmp);return Err(e.to_string());
    }
    drop(file);
    if let Err(e)=fs::rename(&tmp,&path) {let _=fs::remove_file(&tmp);return Err(e.to_string());}
    Ok(())
}

pub fn load(video_default: &crate::settings::VideoDefault) -> ClipSettings {
    if let Ok(raw) = fs::read(file()) {
        if let Ok(mut c) = serde_json::from_slice::<ClipSettings>(&raw) {
            if c.custom_res_id.is_none() {
                c.custom_res_id = video_default.custom_res_id.clone();
            }
            if serde_json::from_slice::<serde_json::Value>(&raw).is_ok_and(|v|!has_custom_fields(&v)) {
                restore_custom_draft(&mut c.fx);
            }
            return c;
        }
    }
    use crate::settings::legacy;
    let mut has_r10=false;
    let mut c = ClipSettings { aspect: video_default.aspect.clone(), res_id: video_default.res_id.clone(), custom_res_id: video_default.custom_res_id.clone(), stretch: video_default.stretch, ..ClipSettings::default() };
        // fields cf-clip doesn't have keep their defaults (video format comes from the default video settings)
    if let Some(v) = legacy("cf-clip").and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()) {
        has_r10=has_custom_fields(&v);
        let mut base = serde_json::to_value(&c).unwrap_or_default();
        if let (Some(b), Some(o)) = (base.as_object_mut(), v.as_object()) {
            for (k, val) in o {
                if k == "fx" {
                    if let (Some(bf), Some(of)) = (b.get_mut("fx").and_then(|f| f.as_object_mut()), val.as_object()) {
                        for (fk, fv) in of {
                            bf.insert(fk.clone(), fv.clone());
                        }
                    }
                } else {
                    b.insert(k.clone(), val.clone());
                }
            }
        }
        if let Ok(parsed) = serde_json::from_value(base) {
            c = parsed;
        }
    }
    if let Some(m) = legacy("cf-merge").and_then(|s| serde_json::from_str(&s).ok()) {
        c.merge = m;
    }
    if let Some(g) = legacy("cf-cut-gaps") {
        c.cut_gaps = g != "0";
    }
    if let Some(t) = legacy("cf-tail-secs").and_then(|s| s.parse().ok()).filter(|t| (TAIL_SECS.0..=TAIL_SECS.1).contains(t)) {
        c.tail_secs = t;
    }
    if !BLUR_SAMPLES.contains(&c.blur_samples) {
        c.blur_samples = 3;
    }
    if !has_r10 { restore_custom_draft(&mut c.fx); }
    let _ = save(&c);
    c
}

pub fn save(c: &ClipSettings) -> Result<(), String> {
    let p = file();
    if let Some(d) = p.parent() {
        let _ = fs::create_dir_all(d);
    }
    let json = serde_json::to_vec_pretty(c).map_err(|e| e.to_string())?;
    let tmp = p.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &p).map_err(|e| e.to_string())?;
    save_custom_draft(&c.fx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_cfg_round_trips_and_defaults_off() {
        let mut c: ClipSettings = serde_json::from_str(r#"{"fx":{"hud":"full"}}"#).unwrap();
        assert!(!c.fx.load_cfg);
        assert!(!ClipSettings::default().fx.load_cfg);
        c.fx.load_cfg = true;
        let saved = serde_json::to_value(&c).unwrap();
        assert_eq!(saved["fx"]["loadCfg"], true);
        let reopened: ClipSettings = serde_json::from_value(saved).unwrap();
        assert!(reopened.fx.load_cfg);
    }

    #[test]
    fn old_clip_parses() {
        let raw = r#"{"fx":{"slowmo":false,"hud":"match","killFlash":true,"flashColor":"white"},"voice":"none","fps":240,"blur":true,"blurSamples":12,"aspect":"16:9","resId":"3840x2160","pad":{"before":1.5,"after":2},"useGpu":true}"#;
        let c: ClipSettings = serde_json::from_str(raw).unwrap();
        assert_eq!(c.fps, 240);
        assert_eq!(c.fx.hud, "match");
        assert!(c.fx.kill_flash && c.fx.hide_demo_ui);
        assert_eq!(c.rec_mult(), 4); // 960/240
        assert_eq!(c.res().2, "4K");
    }
}

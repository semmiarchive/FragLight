//! Native CS2 video presets for the offline recorder. These edit only the signed-in Steam
//! account's existing video.cfg keys, independently of the recording's stylized effects.
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EngineQuality {
    #[default]
    AsInGame,
    Low,
    Medium,
    High,
    Maximum,
}

// These are the game's video.cfg keys, not launch flags or console cheats.
// Low/maximum match the ordinary video profiles supported by CS2 and used by
// the existing recorder. Intermediate levels use the normal in-game quality steps.
// Render size, refresh rate, HDR, display mode and other user choices are untouched.
const KEYS: [&str; 11] = [
    "setting.shaderquality",
    "setting.r_texturefilteringquality",
    "setting.msaa_samples",
    "setting.r_csgo_cmaa_enable",
    "setting.videocfg_shadow_quality",
    "setting.videocfg_dynamic_shadows",
    "setting.videocfg_texture_detail",
    "setting.videocfg_particle_detail",
    "setting.videocfg_ao_detail",
    "setting.videocfg_parallax_detail",
    "setting.videocfg_fsr_detail",
];

impl EngineQuality {
    fn settings(self, reshade: bool) -> Vec<(&'static str, &'static str)> {
        let mut values = match self {
            Self::AsInGame => return Vec::new(),
            Self::Low      => ["0", "2", "0", "0", "0", "0", "0", "0", "0", "0", "0"],
            Self::Medium   => ["0", "3", "2", "0", "1", "0", "1", "1", "0", "0", "0"],
            Self::High     => ["1", "4", "4", "0", "2", "1", "2", "2", "2", "1", "0"],
            Self::Maximum  => ["1", "5", "8", "0", "3", "1", "2", "3", "3", "1", "0"],
        };
        // ReShade's existing depth path cannot use MSAA. Applying its CMAA2
        // exception here keeps its older backup mechanism out of this account.
        if reshade {
            values[2] = "0";
            values[3] = "1";
        }
        KEYS.into_iter().zip(values).collect()
    }
}

/// Parse exactly one quoted KeyValues setting, preserving whitespace, CRLF and comments.
fn value_range(line: &str) -> Option<(&str, Range<usize>)> {
    let a = line.find('"')?;
    if !line[..a].trim().is_empty() { return None; }
    let b = a + 1 + line[a+1..].find('"')?;
    let key = &line[a+1..b];
    if !key.starts_with("setting.") { return None; }
    let c = b + 1 + line[b+1..].find('"')?;
    if !line[b+1..c].trim().is_empty() { return None; }
    let d = c + 1 + line[c+1..].find('"')?;
    Some((key, c+1..d))
}

fn find_value<'a>(text: &'a str, key: &str) -> Result<Option<&'a str>, String> {
    let mut found = None;
    for line in text.split_inclusive('\n') {
        if let Some((name, range)) = value_range(line) {
            if name == key {
                if found.is_some() {
                    return Err(format!("Duplicate CS2 video setting: {key}"));
                }
                found = Some(&line[range]);
            }
        }
    }
    Ok(found)
}

fn replace_existing(text: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        if let Some((name, range)) = value_range(line) {
            if let Some((_, value)) = values.iter().find(|(k, _)| *k == name) {
                out.push_str(&line[..range.start]);
                out.push_str(value);
                out.push_str(&line[range.end..]);
                continue;
            }
        }
        out.push_str(line);
    }
    out
}

fn apply(text: &str, quality: EngineQuality, reshade: bool) -> Result<String, String> {
    let values = quality.settings(reshade);
    // Never invent an unrecognized/missing key after a game update. Stop and
    // let the user pick As in game rather than silently pretending a preset worked.
    for (key, _) in &values {
        // This newer key exists on current CS2 profiles, but older versions
        // may lack it. In that case leave it untouched, never add it.
        if find_value(text, key)?.is_none() && *key != "setting.videocfg_parallax_detail" {
            return Err(format!("CS2 video configuration lacks {key}; use As in game."));
        }
    }
    Ok(replace_existing(text, &values))
}

const BACKUP_EXT: &str = "txt.fraglight-quality.json";
const BACKUP_VERSION: u32 = 1;
static TRANSACTION_LOCK: Mutex<()> = Mutex::new(());

fn transaction_lock() -> MutexGuard<'static, ()> {
    TRANSACTION_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Serialize, Deserialize)]
struct Backup {
    version: u32,
    owner_pid: u32,
    original: String,
    applied: String,
}

fn backup_path(cfg: &Path) -> PathBuf { cfg.with_extension(BACKUP_EXT) }

fn io_error(path: &Path, e: impl std::fmt::Display) -> String {
    format!("{}: {e}", path.display())
}

/// Write a durable temporary file in the same directory, then replace the intended file.
/// If anything fails, existing config and durable backup are left in place.
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    static NONCE: AtomicU64 = AtomicU64::new(0);
    let nonce = NONCE.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("txt.fraglight-quality-{}-{nonce}.tmp", std::process::id()));
    let mut f = OpenOptions::new().create_new(true).write(true).open(&tmp).map_err(|e| io_error(&tmp, e))?;
    let result = f.write_all(bytes).and_then(|_| f.sync_all());
    drop(f);
    let result = result.and_then(|_| fs::rename(&tmp, path));
    if let Err(e) = result {
        // This is the one temporary file we just successfully created.
        let _ = fs::remove_file(&tmp);
        return Err(io_error(path, e));
    }
    Ok(())
}

fn open_backup(cfg: &Path) -> Result<(fs::File, Backup), String> {
    let path = backup_path(cfg);
    let mut opts = OpenOptions::new();
    opts.read(true);
    // Keep an exclusive read/write claim during restoration, including the
    // moment the old marker is deleted. This prevents a second app instance
    // from recovering a new recording's backup after the old one is removed.
    // Share delete only to allow deleting this marker while its handle is open.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_DELETE: u32 = 4;
        opts.share_mode(FILE_SHARE_DELETE);
    }
    let mut lock = opts.open(&path).map_err(|e| io_error(&path, e))?;
    let mut bytes = Vec::new();
    lock.read_to_end(&mut bytes).map_err(|e| io_error(&path, e))?;
    let backup: Backup = serde_json::from_slice(&bytes).map_err(|e| io_error(&path, e))?;
    if backup.version != BACKUP_VERSION {
        return Err(format!("Unsupported FragLight video backup: {}", path.display()));
    }
    Ok((lock, backup))
}

fn stage_at(cfg: &Path, quality: EngineQuality, reshade: bool) -> Result<bool, String> {
    if quality == EngineQuality::AsInGame { return Ok(false); }
    // This older ReShade backup is independently restored by the previous recorder.
    // Avoid overlapping ownership of a user's file.
    if cfg.with_extension("txt.clipforge").exists() {
        return Err("A previous Cinematic recording still has a CS2 video backup. Restore it before selecting a graphics preset.".into());
    }
    let original = fs::read_to_string(cfg).map_err(|e| io_error(cfg, e))?;
    let applied = apply(&original, quality, reshade)?;
    if original == applied { return Ok(false); }
    let path = backup_path(cfg);
    let backup = Backup { version: BACKUP_VERSION, owner_pid: std::process::id(), original, applied };
    let bytes = serde_json::to_vec(&backup).map_err(|e| io_error(&path, e))?;
    // create_new is an exclusive claim; a stale/in-use backup is never overwritten.
    let mut f = OpenOptions::new().create_new(true).write(true).open(&path).map_err(|e| io_error(&path, e))?;
    let backed_up = f.write_all(&bytes).and_then(|_| f.sync_all());
    drop(f);
    if let Err(e) = backed_up {
        // We created this incomplete marker, and the original file is untouched.
        let _ = fs::remove_file(&path);
        return Err(io_error(&path, e));
    }
    // If Steam rewrote the file while we were preparing the transaction, don't
    // overwrite those newer values. We haven't written any settings yet.
    if fs::read_to_string(cfg).ok().as_deref() != Some(backup.original.as_str()) {
        let _ = fs::remove_file(&path);
        return Err("CS2 video configuration changed during preparation; try again.".into());
    }
    // Keep the entire original byte representation in a synced backup first.
    // If writing the new video config fails, recovery can still use the backup.
    atomic_write(cfg, backup.applied.as_bytes())?;
    Ok(true)
}

/// Late recovery may run after the player used CS2 independently. Only restore
/// settings that this preset changed and that still match the value we applied.
/// On a normal owned session we restore the exact original file.
fn recover_text(backup: &Backup, now: &str, late: bool) -> Result<String, String> {
    if !late || now == backup.applied {
        return Ok(backup.original.clone());
    }
    let mut values = Vec::new();
    for key in KEYS {
        let (old, applied, current) = (
            find_value(&backup.original, key)?,
            find_value(&backup.applied, key)?,
            find_value(now, key)?,
        );
        if let (Some(old), Some(applied), Some(current)) = (old, applied, current) {
            if old != applied && current == applied {
                values.push((key, old));
            }
        }
    }
    Ok(replace_existing(now, &values))
}

fn restore_at(cfg: &Path, late: bool) -> Result<(), String> {
    let (lock, backup) = open_backup(cfg)?;
    if !late && backup.owner_pid != std::process::id() {
        return Err("The CS2 video backup belongs to a different recording process.".into());
    }
    restore_locked(cfg, backup, lock, late)
}

fn restore_locked(cfg: &Path, backup: Backup, lock: fs::File, late: bool) -> Result<(), String> {
    let now = match fs::read_to_string(cfg) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(io_error(cfg, e)),
    };
    let text = match now.as_deref() {
        Some(now) => recover_text(&backup, now, late)?,
        None => backup.original,
    };
    if now.as_deref() != Some(text.as_str()) {
        atomic_write(cfg, text.as_bytes())?;
    }
    // Remove the claim only after the video configuration is safely restored.
    let path = backup_path(cfg);
    let result = fs::remove_file(&path).map_err(|e| io_error(&path, e));
    // On Windows this finalizes deletion of the locked marker.
    drop(lock);
    result
}

fn legacy_recording_pending() -> bool {
    // The existing CS2/CS:GO transition recorder also keeps this account's
    // video configuration. Never claim it while that transaction is pending.
    crate::util::data_dir().join("csgo_cs2_settings").exists()
}

fn steam_users() -> PathBuf {
    Path::new(&crate::steam::steam_root()).join("userdata")
}

fn active_cfg() -> Result<PathBuf, String> {
    let id = crate::steam::reg(r"HKCU\Software\Valve\Steam\ActiveProcess", "ActiveUser")
        .and_then(|v| u64::from_str_radix(v.trim_start_matches("0x"), 16).ok())
        .filter(|&id| id > 0)
        .ok_or("No active Steam account. Sign in to Steam or choose As in game.")?;
    let p = steam_users().join(id.to_string()).join("730/local/cfg/cs2_video.txt");
    if !p.is_file() {
        return Err(format!("No CS2 video configuration for the active Steam account: {}", p.display()));
    }
    Ok(p)
}

// Fail closed if the process query itself fails; we must never edit video settings
// while an unrelated CS2 session might be using them.
fn tasklist(filter: &str) -> Result<String, String> {
    let mut cmd = Command::new("tasklist");
    cmd.args(["/FI", filter, "/NH", "/FO", "CSV"]);
    crate::util::no_window(&mut cmd);
    let out = cmd.output().map_err(|e| format!("Could not check running processes: {e}"))?;
    if !out.status.success() {
        return Err("Could not check running processes; the CS2 video configuration was not changed.".into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn ensure_idle() -> Result<(), String> {
    let csv = tasklist("IMAGENAME eq cs2.exe")?;
    if csv.lines().any(|line| line.split(',').next().is_some_and(|s| s.trim_matches('"').eq_ignore_ascii_case("cs2.exe"))) {
        return Err("CS2 is running. Close it before changing recording graphics.".into());
    }
    Ok(())
}

fn owner_alive(pid: u32) -> Result<bool, String> {
    if pid == std::process::id() { return Ok(true); }
    let csv = tasklist(&format!("PID eq {pid}"))?;
    Ok(csv.lines().any(|line| line.split(',').nth(1).and_then(|s| s.trim_matches('"').parse::<u32>().ok()) == Some(pid)))
}

/// Recover a previous interrupted recording. No action when CS2 or the
/// FragLight process that owns a backup is still running.
pub fn recover() {
    let _guard = transaction_lock();
    recover_locked();
}

fn recover_locked() {
    if legacy_recording_pending() || ensure_idle().is_err() { return; }
    let Ok(users) = fs::read_dir(steam_users()) else { return };
    for user in users.flatten() {
        if user.file_name().to_string_lossy().parse::<u32>().is_err() { continue; }
        let cfg = user.path().join("730/local/cfg/cs2_video.txt");
        if !backup_path(&cfg).exists() { continue; }
        let result = open_backup(&cfg).and_then(|(lock, backup)| {
            if owner_alive(backup.owner_pid)? || ensure_idle().is_err() { return Ok(()); }
            restore_locked(&cfg, backup, lock, true)
        });
        if let Err(e) = result { log::warn!("CS2 graphics recovery: {e}"); }
    }
}

/// Scoped to the recorder's own offline job. Holds no game handles and changes
/// no launch parameters. The durable backup is kept if CS2 cannot be closed.
pub struct VideoQualityGuard {
    cfg: PathBuf,
    armed: bool,
}

impl VideoQualityGuard {
    /// Verify that the graphics selection is usable before the recorder clears
    /// any old raw render cache. No video setting is written here.
    pub fn validate(quality: EngineQuality, reshade: bool) -> Result<(), String> {
        if quality == EngineQuality::AsInGame { return Ok(()); }
        let _guard = transaction_lock();
        recover_locked(); // Finish any interrupted prior session; no new preset writes.
        if legacy_recording_pending() {
            return Err("A previous CS2/CS:GO recording has a pending settings backup. Restart FragLight before selecting graphics quality.".into());
        }
        ensure_idle()?;
        let cfg = active_cfg()?;
        if backup_path(&cfg).exists() || cfg.with_extension("txt.clipforge").exists() {
            return Err("Recover the previous recording's CS2 video backup before selecting a graphics preset.".into());
        }
        let text = fs::read_to_string(&cfg).map_err(|e| io_error(&cfg, e))?;
        apply(&text, quality, reshade).map(|_| ())
    }

    pub fn prepare(quality: EngineQuality, reshade: bool) -> Result<Option<Self>, String> {
        let _guard = transaction_lock();
        recover_locked();
        if quality == EngineQuality::AsInGame { return Ok(None); }
        if legacy_recording_pending() {
            return Err("A previous CS2/CS:GO recording has a pending settings backup. Restart FragLight before selecting graphics quality.".into());
        }
        ensure_idle()?;
        let cfg = active_cfg()?;
        if backup_path(&cfg).exists() {
            return Err("A previous recording has a pending graphics backup. Close CS2 and restart FragLight before the next recording.".into());
        }
        ensure_idle()?;
        let changed = stage_at(&cfg, quality, reshade)?;
        // Do not construct/drop a guard while holding the transaction lock if
        // the selected preset was identical to the existing settings.
        if changed { Ok(Some(Self { cfg, armed: true })) } else { Ok(None) }
    }

    pub fn finish(mut self) -> Result<(), String> {
        let result = self.restore();
        self.armed = false; // a failed attempt keeps its durable backup for recovery
        result
    }

    fn restore(&mut self) -> Result<(), String> {
        if !self.armed { return Ok(()); }
        let _guard = transaction_lock();
        ensure_idle()?;
        // Steam can finish writing a closed game's configuration a moment later.
        std::thread::sleep(Duration::from_millis(1500));
        ensure_idle()?;
        restore_at(&self.cfg, false)
    }
}

impl Drop for VideoQualityGuard {
    fn drop(&mut self) {
        if let Err(e) = self.restore() {
            log::warn!("CS2 graphics settings need recovery: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn fixture() -> String {
        let mut s = "\"video.cfg\"\r\n{\r\n\t\"setting.defaultres\"   \"1920\"\r\n\t\"setting.defaultresheight\"   \"1080\"\r\n".to_string();
        for (k, v) in EngineQuality::Low.settings(false) {
            s += &format!("\t\"{k}\"  \"{v}\"\r\n");
        }
        s += "\t\"setting.videocfg_hdr_detail\"  \"-1\"\r\n\t\"setting.unknown\"  \"123\"\r\n}\r\n";
        s
    }

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static N: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!("fraglight-quality-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
        fn cfg(&self) -> PathBuf { self.0.join("cs2_video.txt") }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.cfg());
            let _ = fs::remove_file(backup_path(&self.cfg()));
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn native_levels_are_distinct_and_as_in_game_is_exact() {
        let original = fixture();
        assert_eq!(apply(&original, EngineQuality::AsInGame, false).unwrap(), original);
        let mut texts = std::collections::HashSet::new();
        for quality in [EngineQuality::Low, EngineQuality::Medium, EngineQuality::High, EngineQuality::Maximum] {
            let text = apply(&original, quality, false).unwrap();
            assert!(texts.insert(text.clone()));
            for (key, value) in quality.settings(false) {
                assert_eq!(find_value(&text, key).unwrap(), Some(value));
            }
            assert!(text.contains("\"setting.defaultres\"   \"1920\"\r\n"));
            assert!(text.contains("\"setting.videocfg_hdr_detail\"  \"-1\"\r\n"));
            assert!(text.contains("\"setting.unknown\"  \"123\"\r\n"));
        }
    }

    #[test]
    fn reshade_override_does_not_change_other_graphics() {
        let text = apply(&fixture(), EngineQuality::Maximum, true).unwrap();
        assert_eq!(find_value(&text, KEYS[2]).unwrap(), Some("0"));
        assert_eq!(find_value(&text, KEYS[3]).unwrap(), Some("1"));
        assert_eq!(find_value(&text, KEYS[4]).unwrap(), Some("3"));
    }

    #[test]
    fn malformed_or_missing_key_is_not_invented() {
        let original = fixture();
        let missing = original.replace(KEYS[2], "setting.not_a_real_key");
        let duplicated = original.clone() + "\"setting.msaa_samples\" \"4\"\n";
        assert!(apply(&missing, EngineQuality::High, false).is_err());
        assert!(apply(&duplicated, EngineQuality::High, false).is_err());
        assert_eq!(apply(&missing, EngineQuality::AsInGame, false).unwrap(), missing);
        let older = original.replace("setting.videocfg_parallax_detail", "setting.unrelated");
        let text = apply(&older, EngineQuality::High, false).unwrap();
        assert_eq!(find_value(&text, "setting.videocfg_parallax_detail").unwrap(), None);
    }

    #[test]
    fn capture_backup_restores_original_bytes_and_owns_only_one_file() {
        let d = Fixture::new();
        let path = d.cfg();
        let original = fixture();
        fs::write(&path, &original).unwrap();
        assert!(stage_at(&path, EngineQuality::Maximum, false).unwrap());
        assert!(backup_path(&path).exists());
        assert!(stage_at(&path, EngineQuality::Medium, false).is_err());
        assert_ne!(fs::read_to_string(&path).unwrap(), original);
        restore_at(&path, false).unwrap();
        assert_eq!(fs::read(&path).unwrap(), original.as_bytes());
        assert!(!backup_path(&path).exists());
        assert!(!stage_at(&path, EngineQuality::AsInGame, true).unwrap());
        assert!(!stage_at(&path, EngineQuality::Low, false).unwrap());
        assert!(!backup_path(&path).exists());
    }

    #[test]
    fn normal_restore_refuses_other_backup_owner() {
        let d = Fixture::new();
        let path = d.cfg();
        fs::write(&path, fixture()).unwrap();
        assert!(stage_at(&path, EngineQuality::Maximum, false).unwrap());
        let mark = backup_path(&path);
        let mut backup: Backup = serde_json::from_slice(&fs::read(&mark).unwrap()).unwrap();
        backup.owner_pid = std::process::id().wrapping_add(1);
        fs::write(&mark, serde_json::to_vec(&backup).unwrap()).unwrap();
        let before = fs::read(&path).unwrap();
        assert!(restore_at(&path, false).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(mark.exists());
    }

    #[test]
    fn late_restore_preserves_new_player_choices() {
        let d = Fixture::new();
        let path = d.cfg();
        let original = fixture();
        fs::write(&path, &original).unwrap();
        assert!(stage_at(&path, EngineQuality::Maximum, false).unwrap());
        let current = fs::read_to_string(&path).unwrap();
        // User later changed shadows, resolution and an unrelated setting.
        let current = replace_existing(&current, &[
            (KEYS[4], "1"), ("setting.defaultres", "2560"), ("setting.unknown", "456")
        ]);
        fs::write(&path, current).unwrap();
        restore_at(&path, true).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(find_value(&text, KEYS[4]).unwrap(), Some("1"));
        assert_eq!(find_value(&text, KEYS[2]).unwrap(), Some("0"));
        assert_eq!(find_value(&text, "setting.defaultres").unwrap(), Some("2560"));
        assert_eq!(find_value(&text, "setting.unknown").unwrap(), Some("456"));
    }

    #[test]
    fn defaults_and_serialized_ids_are_compatible() {
        assert_eq!(serde_json::to_string(&EngineQuality::AsInGame).unwrap(), "\"asInGame\"");
        assert_eq!(serde_json::from_str::<EngineQuality>("\"maximum\"").unwrap(), EngineQuality::Maximum);
        let old: crate::clip::Fx = serde_json::from_str("{}").unwrap();
        assert_eq!(old.engine_quality, EngineQuality::AsInGame);
        assert_eq!(serde_json::to_value(old).unwrap()["engineQuality"], "asInGame");
    }
}

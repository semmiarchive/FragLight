// Skin catalog (the open ByMykel/CSGO-API database, ~5 MB) and the skin picks for a demo.
// The catalog is cached in data_dir/skins/catalog.json for a week (offline we use the old one),
// images in data_dir/skins/img. Picks live in skins.json under "demo path|steamid";
// on first access they're imported from cf-skins:<path>|<steamid>.
use crate::skins::{Finish, GlovesPlan, KnifePlan, Plan};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

const CATALOG_URL: &str = "https://raw.githubusercontent.com/ByMykel/CSGO-API/main/public/api/en/skins.json";
const KNIFE_CAT: &str = "sfui_invpanel_filter_melee";
const GLOVES_CAT: &str = "sfui_invpanel_filter_gloves";
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

#[derive(Debug, Clone)]
pub struct Skin {
    pub def: u16,
    pub paint: u32,
    pub name: String,
    /// finish name without the weapon: "Redline"
    pub short: String,
    pub image: String,
    /// rarity color, 0xRRGGBB
    pub color: u32,
    pub min: f32,
    pub max: f32,
}

#[derive(Debug, Default)]
pub struct Catalog {
    pub by_weapon: HashMap<u16, Vec<Skin>>,
    pub names: HashMap<u16, String>,
    /// knife models in catalog order
    pub knives: Vec<u16>,
    /// glove models in catalog order
    pub gloves: Vec<u16>,
}

impl Catalog {
    pub fn find(&self, def: u16, paint: u32) -> Option<&Skin> {
        self.by_weapon.get(&def)?.iter().find(|s| s.paint == paint)
    }
    pub fn name(&self, def: u16) -> Option<&str> {
        self.names.get(&def).map(String::as_str)
    }
}

fn dir() -> PathBuf {
    crate::util::data_dir().join("skins")
}

fn hex(s: &str) -> u32 {
    u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or(0xb0c3d9)
}

fn parse(raw: &[u8]) -> Result<Catalog, String> {
    let list: Vec<serde_json::Value> = serde_json::from_slice(raw).map_err(|e| t!("skin catalog: {e}", e))?;
    let mut c = Catalog::default();
    for s in &list {
        let Some(def) = s["weapon"]["weapon_id"].as_u64() else { continue };
        let def = def as u16;
        let paint = match &s["paint_index"] {
            serde_json::Value::String(p) => p.parse().unwrap_or(0),
            v => v.as_u64().unwrap_or(0) as u32,
        };
        if paint == 0 {
            continue;
        }
        let name = s["name"].as_str().unwrap_or_default().to_string();
        let short = s["pattern"]["name"].as_str().map(str::to_string).or_else(|| name.split(" | ").nth(1).map(str::to_string)).unwrap_or_else(|| name.clone());
        let skin = Skin {
            def,
            paint,
            short,
            image: s["image"].as_str().unwrap_or_default().to_string(),
            color: hex(s["rarity"]["color"].as_str().unwrap_or("#b0c3d9")),
            min: s["min_float"].as_f64().unwrap_or(0.0) as f32,
            max: s["max_float"].as_f64().unwrap_or(1.0) as f32,
            name,
        };
        c.by_weapon.entry(def).or_default().push(skin);
        if let Some(w) = s["weapon"]["name"].as_str() {
            c.names.insert(def, w.to_string());
        }
        let cat = s["category"]["id"].as_str().unwrap_or_default();
        if cat == KNIFE_CAT && !c.knives.contains(&def) {
            c.knives.push(def);
        }
        if cat == GLOVES_CAT && !c.gloves.contains(&def) {
            c.gloves.push(def);
        }
    }
    Ok(c)
}

/// Fresh cache, otherwise download; offline falls back to the old cache
pub fn load() -> Result<Catalog, String> {
    let f = dir().join("catalog.json");
    let fresh = fs::metadata(&f).and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok()).is_some_and(|age| age < MAX_AGE);
    if fresh {
        if let Ok(c) = fs::read(&f).map_err(|e| e.to_string()).and_then(|r| parse(&r)) {
            return Ok(c);
        }
    }
    match download() {
        Ok(raw) => {
            let c = parse(&raw)?;
            store(&raw);
            Ok(c)
        }
        Err(e) => fs::read(&f).map_err(|_| e).and_then(|r| parse(&r)),
    }
}

fn download() -> Result<Vec<u8>, String> {
    ureq::get(CATALOG_URL)
        .header("User-Agent", "clipforge")
        .call()
        .map_err(|e| t!("skin catalog: {e}", e))
        .and_then(|mut r| r.body_mut().with_config().limit(64 << 20).read_to_vec().map_err(|e| t!("skin catalog: {e}", e)))
}

fn store(raw: &[u8]) {
    let f = dir().join("catalog.json");
    let _ = fs::create_dir_all(dir());
    let tmp = f.with_extension("json.tmp");
    if fs::write(&tmp, raw).is_ok() {
        let _ = fs::rename(&tmp, &f);
    }
}

/// Download the catalog right now, whatever the cache age (after a CS2 update with new skins).
/// The old cache stays if the download or the parse fails.
pub fn refresh() -> Result<(), String> {
    let raw = download()?;
    parse(&raw)?;
    store(&raw);
    Ok(())
}

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Skin image from cache or download; None if that failed
pub fn image(url: &str) -> Option<PathBuf> {
    if url.is_empty() {
        return None;
    }
    let p = dir().join("img").join(format!("{:016x}.png", fnv(url)));
    if p.exists() {
        return Some(p);
    }
    let bytes = crate::steam_web::image_bytes(url)?;
    let _ = fs::create_dir_all(p.parent()?);
    let tmp = p.with_extension("tmp");
    fs::write(&tmp, bytes).ok()?;
    fs::rename(&tmp, &p).ok()?;
    Some(p)
}

// ---------- skin picks ----------

/// A picked skin (unknown fields are ignored)
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Chosen {
    pub def: u16,
    pub paint: u32,
    pub seed: u32,
    pub wear: f32,
}

impl Chosen {
    fn finish(&self) -> Finish {
        Finish { paint: self.paint, seed: self.seed, wear: self.wear }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Choice {
    /// key is the weapon index as a string
    pub weapons: BTreeMap<String, Chosen>,
    pub knife: Option<Chosen>,
    pub gloves: Option<Chosen>,
    /// what CS:GO shows for skins it doesn't have, by csgo::looks::key
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub csgo: BTreeMap<String, Chosen>,
}

impl Choice {
    pub fn is_empty(&self) -> bool {
        self.weapons.is_empty() && self.knife.is_none() && self.gloves.is_none()
    }
    pub fn count(&self) -> usize {
        self.weapons.len() + self.knife.is_some() as usize + self.gloves.is_some() as usize
    }
    /// Plan for rewriting the demo
    pub fn plan(&self) -> Plan {
        Plan {
            weapons: self.weapons.iter().map(|(d, c)| (d.clone(), c.finish())).collect(),
            knife: self.knife.map(|k| KnifePlan { def: k.def, finish: Some(k.finish()) }),
            gloves: self.gloves.map(|g| GlovesPlan { def: g.def, finish: g.finish() }),
        }
    }
}


/// Local, reusable selections for the recording wizard only. No demo paths, player IDs or
/// inventory data are stored here. CS:GO-specific fallbacks stay in the per-demo choices.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PresetStore {
    entries: BTreeMap<String, Choice>,
}

impl PresetStore {
    fn path() -> PathBuf {
        crate::util::data_dir().join("skin-presets.json")
    }

    pub fn load() -> Result<Self, String> {
        Self::load_from(&Self::path())
    }

    fn load_from(path: &std::path::Path) -> Result<Self, String> {
        let raw = match fs::read(path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.to_string()),
        };
        let store: Self = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
        // Never silently erase a corrupt or unsupported file.
        for (name, choice) in &store.entries {
            if Self::name(name)? != *name || !choice.csgo.is_empty() || !Self::valid(choice) {
                return Err(t!("Invalid skin preset file").into());
            }
        }
        let mut names: std::collections::BTreeSet<String> = Default::default();
        for name in store.entries.keys() {
            if !names.insert(name.to_lowercase()) {
                return Err(t!("Invalid skin preset file").into());
            }
        }
        Ok(store)
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::path())
    }

    fn save_to(&self, path: &std::path::Path) -> Result<(), String> {
        write_json_atomic(path, self)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Choice)> {
        self.entries.iter()
    }

    fn name(raw: &str) -> Result<String, String> {
        let name = raw.trim();
        if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
            return Err(t!("Enter a preset name (1-64 characters)").into());
        }
        Ok(name.to_owned())
    }

    fn duplicate(&self, name: &str, except: Option<&str>) -> bool {
        let lower = name.to_lowercase();
        self.entries.keys().any(|key| Some(key.as_str()) != except && key.to_lowercase() == lower)
    }

    fn valid(c: &Choice) -> bool {
        let valid = |c: &Chosen| c.def != 0 && c.seed <= 1000 && c.wear.is_finite() && (0.0..=1.0).contains(&c.wear);
        c.weapons.iter().all(|(key, c)| key == &c.def.to_string() && valid(c))
            && c.knife.iter().all(valid) && c.gloves.iter().all(valid)
    }

    /// Save a snapshot, including an empty selection (useful for returning to stock skins).
    /// A duplicate name is rejected rather than silently overwriting a saved preset.
    pub fn insert(&mut self, raw: &str, c: &Choice) -> Result<(), String> {
        let name = Self::name(raw)?;
        if self.duplicate(&name, None) {
            return Err(t!("A preset with this name already exists").into());
        }
        if !Self::valid(c) {
            return Err(t!("Invalid skin preset selection").into());
        }
        let mut snapshot = c.clone();
        snapshot.csgo.clear();
        self.entries.insert(name, snapshot);
        Ok(())
    }

    pub fn rename(&mut self, from: &str, to: &str) -> Result<(), String> {
        let name = Self::name(to)?;
        if !self.entries.contains_key(from) {
            return Err(t!("Skin preset not found").into());
        }
        if self.duplicate(&name, Some(from)) {
            return Err(t!("A preset with this name already exists").into());
        }
        let choice = self.entries.remove(from).expect("checked above");
        self.entries.insert(name, choice);
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> Result<(), String> {
        self.entries.remove(name).map(|_| ()).ok_or_else(|| t!("Skin preset not found").into())
    }

    /// Return the exact replacement choices for a target demo. Keep its independent CS:GO
    /// fallback selections untouched. The caller saves this through the existing offline
    /// per-demo choice store, and the renderer uses Choice::plan() as before.
    pub fn applied_choice(&self, name: &str, previous: &Choice) -> Result<Choice, String> {
        let mut choice = self.entries.get(name).cloned().ok_or_else(|| t!("Skin preset not found").to_string())?;
        choice.csgo = previous.csgo.clone();
        Ok(choice)
    }
}


fn write_json_atomic(path: &std::path::Path, value: &impl Serialize) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    let tmp = path.with_extension(format!("json.{}.{}.tmp", std::process::id(), crate::util::now_ms()));
    let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&tmp).map_err(|e| e.to_string())?;
    use std::io::Write;
    let result = file.write_all(&json).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| fs::rename(&tmp, path));
    if result.is_err() { let _ = fs::remove_file(&tmp); }
    result.map_err(|e| e.to_string())
}

/// Saving an explicitly applied preset (including the empty selection) should not allow the old
/// legacy per-demo choice to reappear on the next read. Never erase other choices on parse error.
pub fn save_preset_choice(path: &str, steamid: &str, c: &Choice) -> Result<(), String> {
    save_preset_choice_to(&choices_file(), path, steamid, c)
}

fn save_preset_choice_to(file: &std::path::Path, path: &str, steamid: &str, c: &Choice) -> Result<(), String> {
    let mut all: HashMap<String, Choice> = match fs::read(file) {
        Ok(raw) => serde_json::from_slice(&raw).map_err(|e| e.to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
        Err(e) => return Err(e.to_string()),
    };
    all.insert(format!("{path}|{steamid}"), c.clone());
    write_json_atomic(file, &all)
}

fn choices_file() -> PathBuf {
    crate::util::data_dir().join("skins.json")
}

fn all_choices() -> HashMap<String, Choice> {
    fs::read(choices_file()).ok().and_then(|r| serde_json::from_slice(&r).ok()).unwrap_or_default()
}

pub fn choice(path: &str, steamid: &str) -> Choice {
    let key = format!("{path}|{steamid}");
    let mut all = all_choices();
    if let Some(c) = all.get(&key) {
        return c.clone();
    }
    let legacy = crate::settings::legacy(&format!("cf-skins:{key}")).and_then(|s| serde_json::from_str::<Choice>(&s).ok()).unwrap_or_default();
    if !legacy.is_empty() {
        all.insert(key, legacy.clone());
        let _ = write(&all);
    }
    legacy
}

pub fn save_choice(path: &str, steamid: &str, c: &Choice) -> Result<(), String> {
    let mut all = all_choices();
    let key = format!("{path}|{steamid}");
    if c.is_empty() && c.csgo.is_empty() {
        all.remove(&key);
    } else {
        all.insert(key, c.clone());
    }
    write(&all)
}

fn write(all: &HashMap<String, Choice>) -> Result<(), String> {
    let p = choices_file();
    let json = serde_json::to_vec_pretty(all).map_err(|e| e.to_string())?;
    let tmp = p.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

/// Wear name by float
pub fn wear_name(w: f32) -> &'static str {
    match w {
        w if w < 0.07 => "Factory New",
        w if w < 0.15 => "Minimal Wear",
        w if w < 0.38 => "Field-Tested",
        w if w < 0.45 => "Well-Worn",
        _ => "Battle-Scarred",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_choice_parses() {
        let raw = r##"{"weapons":{"7":{"def":7,"paint":282,"name":"AK-47 | Redline","short":"Redline","image":"x","color":"#d32ce6","min":0.1,"max":0.7,"seed":12,"wear":0.15}},"knife":null,"gloves":null}"##;
        let c: Choice = serde_json::from_str(raw).unwrap();
        assert_eq!(c.weapons["7"].paint, 282);
        assert_eq!(c.plan().weapons["7"].seed, 12);
        assert_eq!(c.count(), 1);
    }

    fn fixture_choice() -> Choice {
        Choice {
            weapons: [("7".into(), Chosen { def: 7, paint: 282, seed: 12, wear: 0.15 })].into_iter().collect(),
            knife: Some(Chosen { def: 515, paint: 38, seed: 333, wear: 0.07 }),
            gloves: Some(Chosen { def: 5030, paint: 10018, seed: 9, wear: 0.2 }),
            csgo: [("fallback".into(), Chosen { def: 7, paint: 10, seed: 1, wear: 0.3 })].into_iter().collect(),
        }
    }

    #[test]
    fn skin_presets_roundtrip() {
        let dir = std::env::temp_dir().join(format!("fraglight-presets-test-{}-{}", std::process::id(), crate::util::now_ms()));
        let path = dir.join("skin-presets.json");
        let mut store = PresetStore::load_from(&path).unwrap();
        store.insert("  Red setup  ", &fixture_choice()).unwrap();
        store.save_to(&path).unwrap();
        let data = fs::read_to_string(&path).unwrap();
        assert!(!data.contains("csgo"));
        assert!(!data.contains("fallback"));
        let mut loaded = PresetStore::load_from(&path).unwrap();
        assert_eq!(loaded, store);
        loaded.rename("Red setup", "Blue setup").unwrap();
        loaded.save_to(&path).unwrap();
        assert_eq!(PresetStore::load_from(&path).unwrap(), loaded);
        // Corruption is surfaced, not silently replaced by an empty preset store.
        fs::write(&path, "broken").unwrap();
        assert!(PresetStore::load_from(&path).is_err());
        fs::write(&path, r#"{"foo":0}"#).unwrap();
        assert!(PresetStore::load_from(&path).is_err());
        fs::remove_file(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn skin_presets_exact_apply_and_offline_plan() {
        let mut store = PresetStore::default();
        let fixture = fixture_choice();
        store.insert("Red", &fixture).unwrap();
        let mut prior = Choice::default();
        prior.weapons.insert("9".into(), Chosen { def: 9, paint: 5, seed: 1, wear: 0.1 });
        prior.csgo = fixture.csgo.clone();
        let applied = store.applied_choice("Red", &prior).unwrap();
        assert_eq!(applied, fixture);
        assert!(prior.weapons.contains_key("9"));
        let plan = applied.plan();
        assert_eq!(plan.weapons.len(), 1);
        assert_eq!(plan.weapons["7"].seed, 12);
        assert_eq!(plan.knife.unwrap().def, 515);
        assert_eq!(plan.gloves.unwrap().def, 5030);
        // Empty preset intentionally clears replacement slots, not existing other-game fallbacks.
        store.insert("Default", &Choice::default()).unwrap();
        let reset = store.applied_choice("Default", &applied).unwrap();
        assert!(reset.is_empty());
        assert_eq!(reset.csgo, fixture.csgo);
    }

    #[test]
    fn skin_presets_validation_rename_and_delete() {
        let mut store = PresetStore::default();
        let c = fixture_choice();
        store.insert("Test", &c).unwrap();
        assert!(store.insert("test", &c).is_err());
        assert!(store.insert(" ", &c).is_err());
        assert!(store.insert("Bad\nName", &c).is_err());
        assert!(store.insert(&"a".repeat(65), &c).is_err());
        store.insert("Other", &c).unwrap();
        assert!(store.rename("Other", "tEsT").is_err());
        store.rename("Test", "TEST").unwrap();
        assert!(store.applied_choice("TEST", &c).is_ok());
        assert!(store.applied_choice("Test", &c).is_err());
        store.remove("Other").unwrap();
        assert!(store.remove("Other").is_err());
        assert_eq!(store.iter().count(), 1);
        let mut bad = c;
        bad.weapons.get_mut("7").unwrap().wear = f32::NAN;
        assert!(store.insert("Broken", &bad).is_err());
    }


    #[test]
    fn skin_presets_apply_to_exact_demo_choice_store() {
        let dir = std::env::temp_dir().join(format!("fraglight-presets-apply-test-{}-{}", std::process::id(), crate::util::now_ms()));
        let path = dir.join("skins.json");
        let fixture = fixture_choice();
        let mut presets = PresetStore::default();
        presets.insert("Red", &fixture).unwrap();
        presets.insert("Default", &Choice::default()).unwrap();
        save_preset_choice_to(&path, "other.dem", "other", &fixture).unwrap();
        let applied = presets.applied_choice("Red", &Choice::default()).unwrap();
        save_preset_choice_to(&path, "target.dem", "target", &applied).unwrap();
        let read = || -> HashMap<String, Choice> { serde_json::from_slice(&fs::read(&path).unwrap()).unwrap() };
        assert_eq!(read()["target.dem|target"], applied);
        assert_eq!(read()["other.dem|other"], fixture);
        let reset = presets.applied_choice("Default", &applied).unwrap();
        save_preset_choice_to(&path, "target.dem", "target", &reset).unwrap();
        // Empty choice is explicit so choice() will not re-import legacy selections.
        assert!(read()["target.dem|target"].is_empty());
        assert_eq!(read()["other.dem|other"], fixture);
        fs::write(&path, "broken").unwrap();
        assert!(save_preset_choice_to(&path, "target.dem", "target", &applied).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "broken");
        fs::remove_file(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

}

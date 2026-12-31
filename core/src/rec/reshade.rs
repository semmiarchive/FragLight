// Offline demo ReShade looks through the existing HLAE addon (ReShade_advancedfx).
// Cinema uses only the bundled, audited SweetFX Technicolor2 and LumaSharpen.
// Max quality and custom looks retain their existing bundled qUINT effects and depth configuration.
//
// Nothing goes into the game folder: everything lives in %LOCALAPPDATA%\clipforge\reshade and HLAE
// loads ReShade into CS2 as a second DLL (after AfxHookSource2.dll), only while recording.
//
// Downloaded once: ReShade (the addon build, the only one that loads addons), ReShade_advancedfx and
// the qUINT shaders (free, github martymcmodding/qUINT). ReShade and addon versions are the ones
// HLAE calls tested (AfxHookSource2 changelog).
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

use crate::rec::ffmpeg::download;

const RESHADE_URL: &str = "https://reshade.me/downloads/ReShade_Setup_6.4.1_Addon.exe";
const ADDON_URL: &str = "https://github.com/advancedfx/ReShade_advancedfx/releases/download/v1.4.1/ReShade_advancedfx_1_4_1.zip";
const SHADERS_URL: &str = "https://codeload.github.com/martymcmodding/qUINT/zip/refs/heads/master";

pub fn own_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("clipforge").join("reshade")
}

// ReShade named dxgi.dll: it picks the API to hook (DirectX 11) from the module name,
// and its base folder (ReShade.ini, addons) is the dll's own folder
pub fn dll() -> PathBuf { own_dir().join("dxgi.dll") }

fn shaders_dir() -> PathBuf { own_dir().join("reshade-shaders").join("Shaders") }

const CINEMA_SHADER_DIR_NAME: &str = "fraglight-cinema-sweetfx-v1";
const CINEMA_PRESET: &str = include_str!("cinema_sweetfx/cinema.ini");
// Embedded source-only graphics files and their complete accompanying notices.
// The dedicated search directory is used only by Cinema; no user supplied
// code, DLL, global INI or arbitrary shader path enters this resource list.
const CINEMA_ASSETS: &[(&str, &[u8])] = &[
    ("Technicolor2.fx", include_bytes!("cinema_sweetfx/Technicolor2.fx")),
    ("LumaSharpen.fx", include_bytes!("cinema_sweetfx/LumaSharpen.fx")),
    ("ReShade.fxh", include_bytes!("cinema_sweetfx/ReShade.fxh")),
    ("LICENSE-SweetFX-MIT.txt", include_bytes!("cinema_sweetfx/LICENSE-SweetFX-MIT.txt")),
    ("LICENSE-ReShade-CC0.txt", include_bytes!("cinema_sweetfx/LICENSE-ReShade-CC0.txt")),
    ("NOTICE.txt", include_bytes!("cinema_sweetfx/NOTICE.txt")),
];

fn has_addon(dir: &Path) -> bool {
    fs::read_dir(dir).map(|rd| rd.flatten().any(|e| {
        let n = e.file_name().to_string_lossy().to_lowercase();
        n.ends_with(".addon") || n.ends_with(".addon64")
    })).unwrap_or(false)
}

fn ready() -> bool {
    dll().exists() && has_addon(&own_dir()) && shaders_dir().join("qUINT_mxao.fx").exists()
}

// ---- zip without external tools: the ReShade installer is an exe with a zip at the end, tar doesn't always take it ----

struct Entry { name: String, method: u16, comp: usize, local: usize }

fn u16le(d: &[u8], i: usize) -> usize { u16::from_le_bytes([d[i], d[i + 1]]) as usize }
fn u32le(d: &[u8], i: usize) -> usize { u32::from_le_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]) as usize }

fn zip_entries(d: &[u8]) -> Result<Vec<Entry>, String> {
    if d.len() < 22 { return Err(t!("empty archive").into()); }
    // the end of central directory is searched from the end (a comment and the exe signature may follow it)
    let min = d.len().saturating_sub(1 << 20);
    let eocd = (min..=d.len() - 22).rev().find(|&i| &d[i..i + 4] == b"PK\x05\x06").ok_or(t!("not a zip"))?;
    let n = u16le(d, eocd + 10);
    let cd_size = u32le(d, eocd + 12);
    let cd_off = u32le(d, eocd + 16);
    // in a zip inside an exe all offsets are shifted by the exe's length
    let cd_start = eocd.checked_sub(cd_size).ok_or(t!("broken zip"))?;
    let shift = cd_start.saturating_sub(cd_off);
    let mut p = cd_start;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        if p + 46 > d.len() || &d[p..p + 4] != b"PK\x01\x02" { return Err(t!("broken zip directory").into()); }
        let (nl, el, cl) = (u16le(d, p + 28), u16le(d, p + 30), u16le(d, p + 32));
        out.push(Entry {
            name: String::from_utf8_lossy(&d[p + 46..(p + 46 + nl).min(d.len())]).replace('\\', "/"),
            method: u16le(d, p + 10) as u16,
            comp: u32le(d, p + 20),
            local: u32le(d, p + 42) + shift,
        });
        p += 46 + nl + el + cl;
    }
    Ok(out)
}

fn zip_read(d: &[u8], e: &Entry) -> Result<Vec<u8>, String> {
    let l = e.local;
        if l + 30 > d.len() || &d[l..l + 4] != b"PK\x03\x04" { return Err(t!("broken zip: {name}", name = e.name)); }
    let start = l + 30 + u16le(d, l + 26) + u16le(d, l + 28);
        let raw = d.get(start..start + e.comp).ok_or_else(|| t!("broken zip: {name}", name = e.name))?;
    match e.method {
        0 => Ok(raw.to_vec()),
        8 => {
            let mut v = Vec::new();
            flate2::read::DeflateDecoder::new(raw).read_to_end(&mut v).map_err(|er| er.to_string())?;
            Ok(v)
        }
            m => Err(t!("zip compression {m} is not supported ({name})", m, name = e.name)),
    }
}

fn file_name(entry: &str) -> &str { entry.rsplit('/').next().unwrap_or(entry) }

// ---- install ----

fn fetch(tmp: &Path, url: &str, name: &str, on: &dyn Fn(f64, f64)) -> Result<Vec<u8>, String> {
    let f = tmp.join(name);
    download(url, &f, on).map_err(|e| t!("could not download {name}: {e}", name, e))?;
    fs::read(&f).map_err(|e| e.to_string())
}

fn install(app: &super::host::Sink) -> Result<(), String> {
    let dir = own_dir();
    let tmp = dir.with_file_name("reshade_download");
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let step = |label: &'static str| move |done: f64, total: f64| { let _ = super::host::emit(&app, "reshade-progress", (label, done, total)); };

    // 1. ReShade: ReShade64.dll from the installer → dxgi.dll
    let setup = fetch(&tmp, RESHADE_URL, "reshade_setup.exe", &step("ReShade"))?;
    let ents = zip_entries(&setup).map_err(|e| t!("ReShade installer: {e}", e))?;
    let e = ents.iter().find(|e| file_name(&e.name).eq_ignore_ascii_case("ReShade64.dll")).ok_or(t!("the ReShade installer has no ReShade64.dll"))?;
    fs::write(dll(), zip_read(&setup, e)?).map_err(|e| e.to_string())?;

    // 2. HLAE addon: the 64-bit .addon from the x64 folder
    let zip = fetch(&tmp, ADDON_URL, "advancedfx.zip", &step("ReShade_advancedfx"))?;
    let ents = zip_entries(&zip)?;
    let is_addon = |e: &&Entry| { let n = e.name.to_lowercase(); n.ends_with(".addon") || n.ends_with(".addon64") };
    let e = ents.iter().filter(is_addon).find(|e| e.name.to_lowercase().contains("x64"))
        .or_else(|| ents.iter().find(|e| e.name.to_lowercase().ends_with(".addon64")))
        .ok_or(t!("the ReShade_advancedfx archive has no x64 addon"))?;
    fs::write(dir.join(file_name(&e.name)), zip_read(&zip, e)?).map_err(|e| e.to_string())?;

    // 3. qUINT shaders
    let zip = fetch(&tmp, SHADERS_URL, "quint.zip", &step("qUINT"))?;
    let tex = own_dir().join("reshade-shaders").join("Textures");
    fs::create_dir_all(shaders_dir()).map_err(|e| e.to_string())?;
    fs::create_dir_all(&tex).map_err(|e| e.to_string())?;
    for e in zip_entries(&zip)? {
        let name = file_name(&e.name);
        if name.is_empty() { continue; }
        let to = if e.name.contains("/Shaders/") { shaders_dir() } else if e.name.contains("/Textures/") { tex.clone() } else { continue };
        fs::write(to.join(name), zip_read(&zip, &e)?).map_err(|e| e.to_string())?;
    }
    let _ = fs::remove_dir_all(&tmp);
    if !ready() { return Err(t!("ReShade did not download completely, try again").into()); }
    Ok(())
}

// ---- settings ----

// Preset-only import. Never accept a ReShade global config, an effect search
// path, a DLL/addon, scripts, external textures, or arbitrary shader sources.
// Custom uses just the existing bundled qUINT pack for local demo recording.
const MAX_PRESET_BYTES: usize = 128 * 1024;
// Keep the historical saved slot IDs/paths for compatibility. Their user
// supplied replacement presets are now CS2 Solaris, Neon Pulse and Redline.
const BUILTIN_ICE: &str = include_str!("presets/ice.ini"); // CS2 Solaris
const BUILTIN_AMBER: &str = include_str!("presets/amber.ini"); // CS2 Neon Pulse
const BUILTIN_ARENA: &str = include_str!("presets/arena.ini"); // CS2 Redline
const TECHNIQUES: &[&str] = &[
    "MXAO@qUINT_mxao.fx", "SSR@qUINT_ssr.fx", "Bloom@qUINT_bloom.fx",
    "Lightroom@qUINT_lightroom.fx", "DELC_Sharpen@qUINT_sharp.fx",
];
const SECTIONS: &[&str] = &[
    "qUINT_mxao.fx", "qUINT_ssr.fx", "qUINT_bloom.fx",
    "qUINT_lightroom.fx", "qUINT_sharp.fx",
];

fn builtin(id: &str) -> Option<&'static str> {
    match id { "ice" => Some(BUILTIN_ICE), "amber" => Some(BUILTIN_AMBER),
        "arena" => Some(BUILTIN_ARENA), _ => None }
}
fn preset_dir() -> PathBuf { crate::util::data_dir().join("reshade-presets") }

fn local_absolute(path: &Path) -> bool {
    if !path.is_absolute() || path.as_os_str().to_string_lossy().chars().any(|c| c.is_control() || c=='"' || c==',') {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let mut it=path.components();
        if !matches!(it.next(), Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))) {
            return false; // no network share, device namespace or relative drive
        }
        if it.any(|c| matches!(c, Component::Normal(x) if x.to_string_lossy().contains(':'))) { return false; }
    }
    true
}
fn is_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() { return true; }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 { return true; }
    }
    false
}
// Materialize trusted, embedded Cinema files in a distinct app-owned folder.
// Never overwrite an existing different file or accept extra shader files.
// This does not run during app startup or for Max quality / Custom modes.
fn prepare_cinema_shaders() -> Result<(),String> {
    let err=t!("The built-in Cinema shader folder is missing, modified, or not writable.").to_string();
    let base=own_dir();
    let bm=fs::symlink_metadata(&base).map_err(|_|err.clone())?;
    if !local_absolute(&base) || !bm.is_dir() || is_reparse(&bm) {return Err(err);}
    let dir=base.join(CINEMA_SHADER_DIR_NAME);
    match fs::create_dir(&dir) {
        Ok(())=>{},
        Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},
        Err(_)=>return Err(err),
    }
    let dm=fs::symlink_metadata(&dir).map_err(|_|err.clone())?;
    if !dm.is_dir() || is_reparse(&dm) {return Err(err);}
    let canonical=fs::canonicalize(&dir).map_err(|_|err.clone())?;
    if !local_absolute(&canonical) || canonical.parent()!=Some(fs::canonicalize(&base).map_err(|_|err.clone())?.as_path()) {return Err(err);}
    let matches=|path:&Path,bytes:&[u8]|->Result<(),String>{
        let meta=fs::symlink_metadata(path).map_err(|_|err.clone())?;
        if !meta.is_file() || is_reparse(&meta) || meta.len()!=bytes.len() as u64 {return Err(err.clone());}
        let f=fs::File::open(path).map_err(|_|err.clone())?;
        let mut existing=Vec::new();
        f.take((bytes.len()+1) as u64).read_to_end(&mut existing).map_err(|_|err.clone())?;
        if existing.as_slice()!=bytes {return Err(err.clone());}
        Ok(())
    };
    for entry in fs::read_dir(&canonical).map_err(|_|err.clone())? {
        let entry=entry.map_err(|_|err.clone())?;
        let name=entry.file_name();
        let Some((_,expected))=CINEMA_ASSETS.iter().find(|(allowed,_)|name.to_str()==Some(*allowed)) else {return Err(err.clone());};
        matches(&entry.path(),expected)?;
    }
    for &(name,bytes) in CINEMA_ASSETS {
        let path=canonical.join(name);
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f)=>{
                if f.write_all(bytes).and_then(|()|f.sync_all()).is_err() {
                    drop(f);let _=fs::remove_file(&path);return Err(err.clone());
                }
                drop(f);matches(&path,bytes)?;
            },
            Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>matches(&path,bytes)?,
            Err(_)=>return Err(err.clone()),
        }
    }
    Ok(())
}
fn ordinary_path(path: PathBuf) -> PathBuf {
    // ReShade config expects an ordinary absolute path, not Windows' canonical
    // verbatim prefix. Only disk paths have passed local_absolute.
    #[cfg(windows)]
    if let Some(s)=path.to_str().and_then(|s| s.strip_prefix(r"\\?\"))
        && s.as_bytes().get(1)==Some(&b':') { return PathBuf::from(s); }
    path
}
fn read_preset_bytes(path: &Path) -> Result<Vec<u8>, String> {
    const LOCAL_ERR: &str = "Select a local .ini preset file.";
    if !local_absolute(path) || !path.extension().and_then(|e| e.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("ini")) {
        return Err(LOCAL_ERR.into());
    }
    let metadata=fs::symlink_metadata(path).map_err(|_| LOCAL_ERR.to_string())?;
    if !metadata.is_file() || is_reparse(&metadata) || metadata.len()>MAX_PRESET_BYTES as u64 {
        return Err("Select a regular .ini preset no larger than 128 KB.".into());
    }
    let canonical=fs::canonicalize(path).map_err(|_| LOCAL_ERR.to_string())?;
    if !local_absolute(&canonical) { return Err(LOCAL_ERR.into()); }
    let f=fs::File::open(canonical).map_err(|_| LOCAL_ERR.to_string())?;
    let mut bytes=Vec::new();
    f.take((MAX_PRESET_BYTES+1) as u64).read_to_end(&mut bytes).map_err(|_| LOCAL_ERR.to_string())?;
    if bytes.len()>MAX_PRESET_BYTES { return Err("Select a regular .ini preset no larger than 128 KB.".into()); }
    Ok(bytes)
}
// Managed snapshots and runtime copies must remain byte-exact and strictly
// validated; only a newly selected source is eligible for normalization.
fn read_preset(path: &Path) -> Result<Vec<u8>, String> {
    let bytes=read_preset_bytes(path)?;
    validate_bytes(&bytes)?;
    Ok(bytes)
}
const UNSUPPORTED_SHADERS: &str = "The preset uses unsupported shaders. Only the bundled qUINT effects are supported.";
fn technique_list(value: &str) -> bool {
    let mut seen=HashSet::new();
    !value.is_empty() && value.split(',').all(|name| {
        let name=name.trim();
        TECHNIQUES.contains(&name) && seen.insert(name)
    })
}
fn numeric_uniform(value: &str) -> bool {
    let count=value.split(',').count();
    count<=16 && value.split(',').all(|v| v.trim().parse::<f32>().is_ok_and(|n| n.is_finite() && n.abs()<=10000.))
}
fn valid_uniform(section: &str, key: &str, value: &str) -> bool {
    if key=="PreprocessorDefinitions" {
        // Only the existing fixed qUINT MXAO macros, bounded numeric values.
        if section!="qUINT_mxao.fx" { return false; }
        let mut seen=HashSet::new();
        return !value.is_empty() && value.split(',').all(|s| {
            let Some((name,n))=s.trim().split_once('=') else {return false;};
            let max=match name {
                "MXAO_ENABLE_IL"|"MXAO_SMOOTHNORMALS"=>1, "MXAO_MIPLEVEL_IL"=>4, _=>return false,
            };
            seen.insert(name) && n.parse::<u32>().is_ok_and(|v|v<=max)
        });
    }
    if !key.bytes().all(|c| c.is_ascii_alphanumeric() || c==b'_') || !numeric_uniform(value) { return false; }
    let compatible=match section {
        "qUINT_mxao.fx"=>key.starts_with("MXAO_"),
        "qUINT_ssr.fx"=>key.starts_with("SSR_"),
        "qUINT_bloom.fx"=>key.starts_with("BLOOM_"),
        "qUINT_lightroom.fx"=>key.starts_with("LIGHTROOM_"),
        "qUINT_sharp.fx"=>key.starts_with("SHARP_") || matches!(key,"DEPTH_MASK_ENABLE"|"RMS_MASK_ENABLE"|"SHARPEN_MODE"),
        _=>false,
    };
    if !compatible { return false; }
    // Prevent implausible workloads from an imported file.
    match key {
        "MXAO_GLOBAL_SAMPLE_QUALITY_PRESET"=>value.parse::<u32>().is_ok_and(|n|n<=4),
        "MXAO_GLOBAL_RENDER_SCALE"=>value.parse::<f32>().is_ok_and(|n| (0.25..=1.0).contains(&n)),
        "SSR_RAY_INC"=>value.parse::<f32>().is_ok_and(|n| (0.1..=16.0).contains(&n)),
        // qUINT_sharp declares exactly Chroma (0) and Luma (1).
        "SHARPEN_MODE"=>value.parse::<u32>().is_ok_and(|n|n<=1),
        _=>true,
    }
}
fn validate_bytes(bytes: &[u8]) -> Result<(), String> {
    const FORMAT: &str = "The preset is not a valid UTF-8 ReShade preset.";
    const DIRECTIVE: &str = "The preset contains unsupported configuration directives.";
    if bytes.is_empty() || bytes.len()>MAX_PRESET_BYTES { return Err(FORMAT.into()); }
    let content=std::str::from_utf8(bytes).map_err(|_|FORMAT.to_string())?.trim_start_matches('\u{feff}');
    if content.chars().any(|c| c.is_control() && !matches!(c,'\r'|'\n'|'\t')) { return Err(FORMAT.into()); }
    let mut section="";
    let mut sections=HashSet::new();
    let mut keys=HashSet::new();
    let mut techniques=false;
    for line in content.lines() {
        let line=line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') { continue; }
        if line.len()>4096 { return Err(FORMAT.into()); }
        if line.starts_with('[') {
            let Some(name)=line.strip_prefix('[').and_then(|l|l.strip_suffix(']')) else { return Err(FORMAT.into()); };
            if !SECTIONS.contains(&name) || !sections.insert(name) { return Err(DIRECTIVE.into()); }
            section=name;
            continue;
        }
        let Some((key,value))=line.split_once('=') else { return Err(FORMAT.into()); };
        let (key,value)=(key.trim(),value.trim());
        if !keys.insert((section,key)) { return Err(DIRECTIVE.into()); }
        if section.is_empty() {
            // ReShade can save an explicitly empty global macro list. It is
            // inert metadata; never accept a non-empty global definition.
            if key=="PreprocessorDefinitions" && value.is_empty() {continue;}
            if !matches!(key,"Techniques"|"TechniqueSorting") { return Err(DIRECTIVE.into()); }
            if !technique_list(value) { return Err(UNSUPPORTED_SHADERS.into()); }
            if key=="Techniques" { techniques=true; }
        } else if !valid_uniform(section,key,value) { return Err(DIRECTIVE.into()); }
    }
    if !techniques { return Err(FORMAT.into()); }
    Ok(())
}

// ReShade can save the same technique identifier more than once in its two
// top-level lists. Canonicalize only repeated, exactly allowlisted identifiers
// in the selected source. Keep ordering and every other setting unchanged.
// Unknown effects, duplicate keys/sections, unsafe directives, size limits,
// and every other existing strict validation rule continue to apply.
fn normalize_import_techniques(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let rejected=match validate_bytes(bytes) {
        Ok(())=>return Ok(bytes.to_vec()),
        Err(e) if e==UNSUPPORTED_SHADERS=>e,
        Err(e)=>return Err(e),
    };
    let content=std::str::from_utf8(bytes).map_err(|_|rejected.clone())?;
    let mut top_level=true;
    let mut changed=false;
    let mut out=String::with_capacity(content.len());
    for (i,raw) in content.split_inclusive('\n').enumerate() {
        let line=if i==0 {raw.trim_start_matches('\u{feff}').trim()} else {raw.trim()};
        // Never allow normalization to bypass the existing per-line limit.
        if line.len()>4096 { return Err(rejected); }
        if line.starts_with('[') {top_level=false;}
        if top_level && !line.starts_with(';') && !line.starts_with('#')
            && let Some((key,value))=line.split_once('=')
            && matches!(key.trim(),"Techniques"|"TechniqueSorting") {
            let mut seen=HashSet::new();
            let mut unique=Vec::new();
            let mut repeated=false;
            for name in value.split(',').map(str::trim) {
                if !TECHNIQUES.contains(&name) {return Err(rejected);}
                if seen.insert(name) {unique.push(name);} else {repeated=true;}
            }
            if repeated {
                let equals=raw.find('=').ok_or_else(||rejected.clone())?;
                out.push_str(&raw[..=equals]);
                out.push_str(&unique.join(","));
                // Preserve BOM, layout of all other lines, and the original
                // line ending on the modified list itself.
                if raw.ends_with("\r\n") {out.push_str("\r\n");}
                else if raw.ends_with('\n') {out.push('\n');}
                changed=true;
                continue;
            }
        }
        out.push_str(raw);
    }
    if !changed {return Err(rejected);}
    validate_bytes(out.as_bytes())?;
    Ok(out.into_bytes())
}

pub fn validate_custom_preset(path: &Path) -> Result<(), String> {
    normalize_import_techniques(&read_preset_bytes(path)?).map(|_|())
}
fn content_name(bytes: &[u8]) -> String { format!("{:x}.ini",Sha256::digest(bytes)) }
fn managed_root(create: bool) -> Result<PathBuf,String> {
    const ERR: &str="Could not access the app's managed ReShade presets folder.";
    let dir=preset_dir();
    if !local_absolute(&dir) { return Err(ERR.into()); }
    let parent=dir.parent().ok_or(ERR.to_string())?;
    if create && !parent.exists() { fs::create_dir_all(parent).map_err(|_|ERR.to_string())?; }
    let pm=fs::symlink_metadata(parent).map_err(|_|ERR.to_string())?;
    if !pm.is_dir() || is_reparse(&pm) {return Err(ERR.into());}
    if create {
        match fs::create_dir(&dir) {
            Ok(())=>{},
            Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},
            Err(_)=>return Err(ERR.into()),
        }
    }
    let dm=fs::symlink_metadata(&dir).map_err(|_|ERR.to_string())?;
    if !dm.is_dir() || is_reparse(&dm) {return Err(ERR.into());}
    let canonical=fs::canonicalize(&dir).map_err(|_|ERR.to_string())?;
    if !local_absolute(&canonical) || canonical.parent()!=Some(fs::canonicalize(parent).map_err(|_|ERR.to_string())?.as_path()) { return Err(ERR.into()); }
    Ok(canonical)
}
fn write_managed(bytes: &[u8]) -> Result<PathBuf,String> {
    let dest=managed_root(true)?.join(content_name(bytes));
    match fs::OpenOptions::new().write(true).create_new(true).open(&dest) {
        Ok(mut f)=>{
            if f.write_all(bytes).and_then(|()|f.sync_all()).is_err() {
                drop(f); let _=fs::remove_file(&dest);
                return Err("Could not save the selected ReShade preset.".into());
            }
        },
        Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{
            if read_preset(&dest)?!=bytes {return Err("The app's managed preset was modified. Import the original preset again.".into());}
        },
        Err(_)=>return Err("Could not save the selected ReShade preset.".into()),
    }
    Ok(ordinary_path(dest))
}
/// Import never edits the selected source: a strictly validated snapshot (with
/// repeated allowlisted technique identifiers normalized, if needed) is stored
/// under a content-addressed app-owned filename. No arbitrary path in a job.
pub fn import_custom_preset(path: &Path) -> Result<String,String> {
    let bytes=normalize_import_techniques(&read_preset_bytes(path)?)?;
    Ok(write_managed(&bytes)?.to_string_lossy().into_owned())
}
fn managed_import(path: &str) -> Result<PathBuf,String> {
    const ERR: &str="The imported ReShade preset is missing or changed. Select/import it again.";
    let path=Path::new(path);
    if !local_absolute(path) {return Err(ERR.into());}
    let root=managed_root(false)?;
    let parent=path.parent().ok_or(ERR.to_string())?;
    // Check containment before reading a job's path, not after.
    if fs::canonicalize(parent).map_err(|_|ERR.to_string())?!=root {return Err(ERR.into());}
    let canonical=fs::canonicalize(path).map_err(|_|ERR.to_string())?;
    if canonical.parent()!=Some(root.as_path()) {return Err(ERR.into());}
    let bytes=read_preset(path).map_err(|_|ERR.to_string())?;
    if canonical.file_name().and_then(|n|n.to_str())!=Some(content_name(&bytes).as_str()) { return Err(ERR.into()); }
    Ok(ordinary_path(canonical))
}
pub fn validate_selection(reshade: bool, ultra: bool, custom: bool, id: &str, imported: &str) -> Result<(),String> {
    if !custom { return Ok(()); }
    if !reshade || ultra { return Err("Custom ReShade needs the Custom recording look (not Max quality).".into()); }
    if id=="imported" { managed_import(imported)?; return Ok(()); }
    let content=builtin(id).ok_or("Select a built-in or imported ReShade preset.")?;
    validate_bytes(content.as_bytes())
}
/// Detect only enabled MXAO/SSR, not sections or sorting metadata.
fn uses_depth_techniques(content:&str)->bool {
    content.lines().filter_map(|line|line.split_once('='))
        .filter(|(key,_)|key.trim().trim_start_matches('\u{feff}')=="Techniques")
        .flat_map(|(_,value)|value.split(',').map(str::trim))
        .any(|id|matches!(id,"MXAO@qUINT_mxao.fx"|"SSR@qUINT_ssr.fx"))
}
pub(crate) fn selection_uses_depth(ultra:bool,custom:bool,id:&str,imported:&str)->Result<bool,String> {
    if ultra {return Ok(true);}
    if !custom {return Ok(false);}
    if id=="imported" {
        let path=managed_import(imported)?;
        let bytes=read_preset(&path)?;
        let content=std::str::from_utf8(&bytes).map_err(|_|"Invalid preset encoding.")?;
        return Ok(uses_depth_techniques(content));
    }
    let content=builtin(id).ok_or("Select a built-in or imported ReShade preset.")?;
    Ok(uses_depth_techniques(content))
}
pub fn validate_local_demo(path: &str) -> Result<(),String> {
    let path=Path::new(path);
    if local_absolute(path) && path.extension().and_then(|s|s.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("dem"))
        && fs::canonicalize(path).is_ok_and(|p|local_absolute(&p))
        && fs::metadata(path).is_ok_and(|m|m.is_file()) { return Ok(()); }
    Err("Custom ReShade is available only for a local .dem recording.".into())
}
fn selected_path(custom: bool,id: &str,imported: &str) -> Result<Option<PathBuf>,String> {
    if !custom { return Ok(None); }
    if id=="imported" { return managed_import(imported).map(Some); }
    let content=builtin(id).ok_or("Select a built-in or imported ReShade preset.")?;
    validate_bytes(content.as_bytes())?;
    write_managed(content.as_bytes()).map(Some)
}
pub fn custom_fingerprint(custom: bool,id: &str,imported: &str) -> Option<String> {
    if !custom { return None; }
    if id=="imported" { return Some(format!("imported:{imported}")); }
    // Stable saved IDs now identify new content; invalidate old raw captures
    // without changing user-owned imported preset paths or settings.
    builtin(id).map(|p|format!("builtin:{id}:{:x}",Sha256::digest(p.as_bytes())))
}
// Do not reuse footage recorded with the previous R12 depth-based Cinema.
// Other modes retain their existing cache-key behavior.
pub fn recording_look_fingerprint(reshade: bool,ultra: bool,custom: bool,id: &str,imported: &str) -> Option<String> {
    if custom {return custom_fingerprint(custom,id,imported);}
    if reshade && !ultra {return Some("cinema:sweetfx-technicolor2-lumasharpen-v1".into());}
    None
}

// A distinct per-recording active copy protects the managed import from any
// native ReShade preset saves. Its bytes come ONLY from the chosen validated
// snapshot, not from either default preset. We never truncate an existing path.
fn runtime_copy(path:&Path)->Result<PathBuf,String> {
    let dir=own_dir();
    let meta=fs::symlink_metadata(&dir).map_err(|_|"Cannot access the ReShade recording folder.")?;
    if !meta.is_dir() || is_reparse(&meta) || !local_absolute(&dir) {return Err("Invalid local ReShade recording folder.".into());}
    let bytes=read_preset(path)?;
    let mut tag=content_name(&bytes);tag.truncate(tag.len()-4);
    let unique=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_|"Cannot create recording preset.")?.as_nanos();
    for suffix in 0..32 {
        let active=dir.join(format!("clipforge_custom_active-{tag}-{unique}-{suffix}.ini"));
        match fs::OpenOptions::new().write(true).create_new(true).open(&active) {
            Ok(mut f)=>{
                if f.write_all(&bytes).and_then(|()|f.sync_all()).is_err() {
                    drop(f); let _=fs::remove_file(&active); return Err("Cannot write the custom ReShade recording preset.".into());
                }
                return Ok(active);
            },
            Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},
            Err(_)=>return Err("Cannot write the custom ReShade recording preset.".into()),
        }
    }
    Err("Cannot create the custom ReShade recording preset.".into())
}
fn replace_config(dir:&Path,ini:&str)->Result<(),String> {
    let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_|"Cannot write recording config.")?.as_nanos();
    let tmp=dir.join(format!("ReShade.ini.r10-{stamp}.tmp"));
    let target=dir.join("ReShade.ini");
    let mut f=fs::OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(|_|"Cannot write recording config.")?;
    if f.write_all(ini.as_bytes()).and_then(|()|f.sync_all()).is_err() {
        drop(f);let _=fs::remove_file(&tmp);return Err("Cannot write recording config.".into());
    }
    drop(f);
    if fs::rename(&tmp,&target).is_err() {
        let _=fs::remove_file(&tmp);return Err("Cannot replace recording config.".into());
    }
    Ok(())
}

// ReShade.ini: shaders and preset from our folder, depth from the HLAE addon (built-in Generic Depth
// off), depth values as in the ReShade_advancedfx wiki. The ReShade overlay draws nothing.
fn write_config(ultra: bool, custom_path: Option<&Path>) -> Result<(), String> {
    let dir = own_dir();
    let d = dir.to_string_lossy();
    let builtin=dir.join(if ultra { "clipforge_ultra.ini" } else { "clipforge_cinematic.ini" });
    let selected=custom_path.unwrap_or(&builtin);
    if !local_absolute(selected) || !local_absolute(&dir) {return Err("Invalid local ReShade preset path.".into());}
    let preset=selected.to_string_lossy();
    // Cinema has its own search path; Max quality and Custom stay on the
    // original qUINT path and cannot accidentally activate SweetFX assets.
    let effect_search=if custom_path.is_none() && !ultra {
        dir.join(CINEMA_SHADER_DIR_NAME).to_string_lossy().into_owned()
    } else {format!("{d}\\reshade-shaders\\Shaders\\**")};
    let ini = format!(
        "[ADDON]\r\nDisabledAddons=Generic Depth\r\n\r\n\
         [GENERAL]\r\nEffectSearchPaths={effect_search}\r\nTextureSearchPaths={d}\\reshade-shaders\\Textures\\**\r\n\
         IntermediateCachePath={d}\\cache\r\nPresetPath={preset}\r\n\
         PerformanceMode=1\r\nSkipLoadingDisabledEffects=1\r\nNoReloadOnInit=0\r\n\
         PreprocessorDefinitions=RESHADE_DEPTH_INPUT_IS_REVERSED=0,RESHADE_DEPTH_LINEARIZATION_FAR_PLANE=255,RESHADE_DEPTH_INPUT_IS_UPSIDE_DOWN=0,RESHADE_DEPTH_INPUT_IS_LOGARITHMIC=0\r\n\r\n\
         [OVERLAY]\r\nTutorialProgress=4\r\nShowFPS=0\r\nShowClock=0\r\nShowFrameTime=0\r\nShowPresetName=0\r\nShowPresetTransitionMessage=0\r\nShowScreenshotMessage=0\r\n"
    );
    fs::create_dir_all(dir.join("cache")).map_err(|e| e.to_string())?;
    if custom_path.is_some() { return replace_config(&dir,&ini); }
    fs::write(dir.join("ReShade.ini"), ini).map_err(|e| e.to_string())?;
    fs::write(dir.join("clipforge_cinematic.ini"), CINEMA_PRESET.replace('\n', "\r\n")).map_err(|e| e.to_string())?;
    fs::write(dir.join("clipforge_ultra.ini"), ULTRA.replace('\n', "\r\n")).map_err(|e| e.to_string())
}

// Original R12 Cinema retained verbatim as a legacy compatibility/reference
// fixture. The new built-in Cinema is CINEMA_PRESET and no longer selects it.
#[cfg(test)]
const PRESET: &str = "\
Techniques=MXAO@qUINT_mxao.fx,SSR@qUINT_ssr.fx,Bloom@qUINT_bloom.fx,Lightroom@qUINT_lightroom.fx,DELC_Sharpen@qUINT_sharp.fx
TechniqueSorting=MXAO@qUINT_mxao.fx,SSR@qUINT_ssr.fx,Bloom@qUINT_bloom.fx,Lightroom@qUINT_lightroom.fx,DELC_Sharpen@qUINT_sharp.fx

[qUINT_mxao.fx]
PreprocessorDefinitions=MXAO_ENABLE_IL=1,MXAO_SMOOTHNORMALS=1,MXAO_MIPLEVEL_IL=1
MXAO_GLOBAL_SAMPLE_QUALITY_PRESET=4
MXAO_SAMPLE_RADIUS=3.0
MXAO_GLOBAL_RENDER_SCALE=1.0
MXAO_SSAO_AMOUNT=1.35
MXAO_SSIL_AMOUNT=1.8
MXAO_SSIL_SATURATION=1.3
MXAO_BLEND_TYPE=0
MXAO_FADE_DEPTH_START=0.1
MXAO_FADE_DEPTH_END=0.6

[qUINT_ssr.fx]
SSR_FIELD_OF_VIEW=60.0
SSR_REFLECTION_INTENSITY=0.65
SSR_FRESNEL_EXP=4.0
SSR_FADE_DIST=0.6
SSR_RAY_INC=1.6
SSR_ACCEPT_RANGE=2.5
SSR_JITTER_AMOUNT=0.25
SSR_FILTER_SIZE=0.8
SSR_RELIEF_AMOUNT=0.05
SSR_RELIEF_SCALE=0.35

[qUINT_bloom.fx]
BLOOM_INTENSITY=0.9
BLOOM_CURVE=2.2
BLOOM_SAT=1.2
BLOOM_DIRT=0.0
BLOOM_LAYER_MULT_1=0.05
BLOOM_LAYER_MULT_2=0.05
BLOOM_LAYER_MULT_3=0.1
BLOOM_LAYER_MULT_4=0.2
BLOOM_LAYER_MULT_5=0.5
BLOOM_LAYER_MULT_6=0.2
BLOOM_LAYER_MULT_7=0.05
BLOOM_ADAPT_STRENGTH=0.4
BLOOM_ADAPT_EXPOSURE=0.0
BLOOM_ADAPT_SPEED=2.0
BLOOM_ADAPT_MODE=0
BLOOM_TONEMAP_COMPRESSION=3.0

[qUINT_lightroom.fx]
LIGHTROOM_GLOBAL_EXPOSURE=0.0
LIGHTROOM_GLOBAL_GAMMA=0.02
LIGHTROOM_GLOBAL_BLACKS_CURVE=-0.08
LIGHTROOM_GLOBAL_SHADOWS_CURVE=-0.12
LIGHTROOM_GLOBAL_MIDTONES_CURVE=0.0
LIGHTROOM_GLOBAL_HIGHLIGHTS_CURVE=0.08
LIGHTROOM_GLOBAL_WHITES_CURVE=0.05
LIGHTROOM_GLOBAL_CONTRAST=0.18
LIGHTROOM_GLOBAL_SATURATION=-0.05
LIGHTROOM_GLOBAL_VIBRANCE=0.15
LIGHTROOM_GLOBAL_TEMPERATURE=0.08
LIGHTROOM_GLOBAL_TINT=0.0
LIGHTROOM_ENABLE_VIGNETTE=1
LIGHTROOM_VIGNETTE_SHOW_RADII=0
LIGHTROOM_VIGNETTE_OFFS=0.0,0.0
LIGHTROOM_VIGNETTE_RADIUS_INNER=0.35
LIGHTROOM_VIGNETTE_RADIUS_OUTER=1.35
LIGHTROOM_VIGNETTE_AMOUNT=0.35
LIGHTROOM_VIGNETTE_CURVE=1.5

[qUINT_sharp.fx]
SHARP_STRENGTH=0.6
DEPTH_MASK_ENABLE=1
RMS_MASK_ENABLE=1
";

// "Mega quality": the same without grain and haze. No indirect light (MXAO IL is the main source of
// speckles on walls), only soft corner shadows; weaker reflections without ray jitter and with wider
// smoothing; barely visible glow on bright spots only; color is contrast and deep shadows without
// lifting the sky. No sharpening here: the build adds it after downscaling (render.rs).
const ULTRA: &str = "\
Techniques=MXAO@qUINT_mxao.fx,SSR@qUINT_ssr.fx,Bloom@qUINT_bloom.fx,Lightroom@qUINT_lightroom.fx
TechniqueSorting=MXAO@qUINT_mxao.fx,SSR@qUINT_ssr.fx,Bloom@qUINT_bloom.fx,Lightroom@qUINT_lightroom.fx

[qUINT_mxao.fx]
PreprocessorDefinitions=MXAO_ENABLE_IL=0,MXAO_SMOOTHNORMALS=1
MXAO_GLOBAL_SAMPLE_QUALITY_PRESET=4
MXAO_SAMPLE_RADIUS=2.5
MXAO_GLOBAL_RENDER_SCALE=1.0
MXAO_SSAO_AMOUNT=1.0
MXAO_BLEND_TYPE=0
MXAO_FADE_DEPTH_START=0.1
MXAO_FADE_DEPTH_END=0.5

[qUINT_ssr.fx]
SSR_FIELD_OF_VIEW=60.0
SSR_REFLECTION_INTENSITY=0.45
SSR_FRESNEL_EXP=5.0
SSR_FADE_DIST=0.5
SSR_RAY_INC=1.6
SSR_ACCEPT_RANGE=2.0
SSR_JITTER_AMOUNT=0.0
SSR_FILTER_SIZE=1.6
SSR_RELIEF_AMOUNT=0.0
SSR_RELIEF_SCALE=0.35

[qUINT_bloom.fx]
BLOOM_INTENSITY=0.35
BLOOM_CURVE=3.0
BLOOM_SAT=1.0
BLOOM_DIRT=0.0
BLOOM_LAYER_MULT_1=0.05
BLOOM_LAYER_MULT_2=0.05
BLOOM_LAYER_MULT_3=0.08
BLOOM_LAYER_MULT_4=0.12
BLOOM_LAYER_MULT_5=0.2
BLOOM_LAYER_MULT_6=0.1
BLOOM_LAYER_MULT_7=0.03
BLOOM_ADAPT_STRENGTH=0.2
BLOOM_ADAPT_EXPOSURE=0.0
BLOOM_ADAPT_SPEED=2.0
BLOOM_ADAPT_MODE=0
BLOOM_TONEMAP_COMPRESSION=4.0

[qUINT_lightroom.fx]
LIGHTROOM_GLOBAL_EXPOSURE=0.0
LIGHTROOM_GLOBAL_GAMMA=0.0
LIGHTROOM_GLOBAL_BLACKS_CURVE=-0.14
LIGHTROOM_GLOBAL_SHADOWS_CURVE=-0.1
LIGHTROOM_GLOBAL_MIDTONES_CURVE=0.0
LIGHTROOM_GLOBAL_HIGHLIGHTS_CURVE=-0.06
LIGHTROOM_GLOBAL_WHITES_CURVE=0.0
LIGHTROOM_GLOBAL_CONTRAST=0.24
LIGHTROOM_GLOBAL_SATURATION=0.0
LIGHTROOM_GLOBAL_VIBRANCE=0.2
LIGHTROOM_GLOBAL_TEMPERATURE=0.04
LIGHTROOM_GLOBAL_TINT=0.0
LIGHTROOM_ENABLE_VIGNETTE=1
LIGHTROOM_VIGNETTE_SHOW_RADII=0
LIGHTROOM_VIGNETTE_OFFS=0.0,0.0
LIGHTROOM_VIGNETTE_RADIUS_INNER=0.4
LIGHTROOM_VIGNETTE_RADIUS_OUTER=1.4
LIGHTROOM_VIGNETTE_AMOUNT=0.25
LIGHTROOM_VIGNETTE_CURVE=1.5
";

// ---- MSAA: the HLAE addon needs depth without MSAA (ReShade_advancedfx wiki) ----
// While recording, MSAA is switched off in cs2_video.txt of every account (CMAA2 instead); the old
// file sits next to it (.clipforge) and is restored after recording or on the next app launch.

const BACKUP_EXT: &str = "txt.clipforge";

fn video_cfgs() -> Vec<PathBuf> {
    let root = Path::new(&crate::steam::steam_root()).join("userdata");
    fs::read_dir(root).map(|rd| rd.flatten()
        .map(|e| e.path().join("730").join("local").join("cfg").join("cs2_video.txt"))
        .filter(|p| p.exists()).collect()).unwrap_or_default()
}

fn msaa_on(text: &str) -> bool {
    text.lines().any(|l| {
        let t = l.trim();
        t.starts_with("\"setting.msaa_samples\"") && !t.trim_end_matches('"').ends_with("\"0")
    })
}

fn set_setting(text: &str, key: &str, val: &str) -> String {
    let q = format!("\"{key}\"");
    text.split('\n').map(|l| {
        if l.trim().starts_with(&q) {
            let cr = if l.ends_with('\r') { "\r" } else { "" };
            let indent: String = l.chars().take_while(|c| c.is_whitespace()).collect();
            format!("{indent}{q}\t\t\"{val}\"{cr}")
        } else { l.to_string() }
    }).collect::<Vec<_>>().join("\n")
}

fn msaa_off() {
    for p in video_cfgs() {
        let Ok(text) = fs::read_to_string(&p) else { continue };
        if !msaa_on(&text) { continue; }
        let bak = p.with_extension(BACKUP_EXT);
        if !bak.exists() && fs::copy(&p, &bak).is_err() { continue; }
        let t = set_setting(&set_setting(&text, "setting.msaa_samples", "0"), "setting.r_csgo_cmaa_enable", "1");
        let _ = fs::write(&p, t);
    }
}

// restore video settings if a recording changed them (called after a render and on app start)
pub fn restore_video() {
    let root = Path::new(&crate::steam::steam_root()).join("userdata");
    let Ok(rd) = fs::read_dir(root) else { return };
    for e in rd.flatten() {
        let bak = e.path().join("730").join("local").join("cfg").join("cs2_video.txt.clipforge");
        if bak.exists() { let _ = fs::rename(&bak, bak.with_extension("txt")); }
    }
}

// Explicit native AA stays intact. Only As-in-game depth looks may need the
// existing temporary legacy AA fallback.
pub fn prepare(ultra: bool, legacy_depth_aa: bool) -> Result<PathBuf, String> {
    if !ready() { return Err(t!("ReShade for the Cinematic preset is not downloaded yet").into()); }
    if !ultra {prepare_cinema_shaders()?;}
    write_config(ultra,None)?;
    if legacy_depth_aa { msaa_off(); }
    Ok(dll())
}

/// Only used on the existing offline demo-render path; a custom look changes
/// the selected .ini, never the hook/addon or launch options.
pub fn prepare_selected(ultra:bool,custom:bool,id:&str,imported:&str,legacy_depth_aa:bool) -> Result<PathBuf,String> {
    if !custom { return prepare(ultra,legacy_depth_aa); }
    validate_selection(true,ultra,custom,id,imported)?;
    if !ready() { return Err(t!("ReShade for the Cinematic preset is not downloaded yet").into()); }
    let selected=selected_path(custom,id,imported)?.ok_or("Select a custom recording preset.")?;
    let active=runtime_copy(&selected)?;
    write_config(false,Some(&active))?;
    if legacy_depth_aa { msaa_off(); }
    Ok(dll())
}

#[derive(Serialize)]
pub struct ReshadeStatus { ready: bool, msaa: bool }

pub fn reshade_status() -> ReshadeStatus {
    let msaa = video_cfgs().iter().any(|p| fs::read_to_string(p).map(|t| msaa_on(&t)).unwrap_or(false));
    ReshadeStatus { ready: ready(), msaa }
}

// Ok right away if ReShade with everything needed is there; otherwise downloads it (progress via
// reshade-progress: [what, MB, total MB])
pub fn ensure_reshade(app: super::host::Sink) -> Result<(), String> {
    if ready() { return Ok(()); }
    install(&app)
}

#[cfg(test)]
mod custom_preset_tests {
    use super::*;
    #[test]
    fn only_enabled_depth_techniques_require_compatible_aa() {
        assert!(uses_depth_techniques(ULTRA));
        assert!(!uses_depth_techniques(CINEMA_PRESET));
        for id in ["ice","amber","arena"] {
            assert!(!selection_uses_depth(false,true,id,"").unwrap());
        }
        assert!(!uses_depth_techniques("Techniques=Bloom@qUINT_bloom.fx\nTechniqueSorting=MXAO@qUINT_mxao.fx\n[qUINT_mxao.fx]"));
        assert!(uses_depth_techniques("Techniques=Bloom@qUINT_bloom.fx, SSR@qUINT_ssr.fx"));
    }

    #[test] fn builtin_and_legacy_parse() {
        for p in [BUILTIN_ICE,BUILTIN_AMBER,BUILTIN_ARENA,PRESET,ULTRA] {
            assert!(validate_bytes(p.as_bytes()).is_ok());
        }
    }
    // Source-only regression tests: do not run until the owner approves a build.
    #[test] fn cinema_selects_only_two_fixed_effects_and_cache_revision() {
        let expected="Techniques=Technicolor2@Technicolor2.fx,LumaSharpen@LumaSharpen.fx\nTechniqueSorting=Technicolor2@Technicolor2.fx,LumaSharpen@LumaSharpen.fx\n\n[Technicolor2.fx]\nColorStrength=0.2,0.2,0.2\nBrightness=1.0\nSaturation=1.0\nStrength=1.0\n\n[LumaSharpen.fx]\nsharp_strength=0.65\nsharp_clamp=0.035\npattern=1\noffset_bias=1.0\nshow_sharpen=0\n";
        assert_eq!(CINEMA_PRESET,expected);
        assert_eq!(CINEMA_ASSETS.len(),6);
        assert!(CINEMA_ASSETS.iter().all(|(name,data)|!name.is_empty() && !data.is_empty()));
        assert!(validate_bytes(CINEMA_PRESET.as_bytes()).is_err()); // Custom remains qUINT-only
        assert_eq!(recording_look_fingerprint(true,false,false,"ice",""),Some("cinema:sweetfx-technicolor2-lumasharpen-v1".into()));
        assert_eq!(recording_look_fingerprint(false,false,false,"ice",""),None);
        assert_eq!(recording_look_fingerprint(true,true,false,"ice",""),None);
        assert_eq!(recording_look_fingerprint(true,false,true,"ice",""),custom_fingerprint(true,"ice",""));
    }
    #[test] fn blocks_global_config_and_unknown_code() {
        for s in [
            "", "Techniques=Unknown@evil.fx", "Techniques=Lightroom@../qUINT_lightroom.fx",
            "Techniques=Lightroom@qUINT_lightroom.fx\n[GENERAL]\nEffectSearchPaths=C:/script",
            "Techniques=Lightroom@qUINT_lightroom.fx\n[qUINT_lightroom.fx]\nLIGHTROOM_GLOBAL_CONTRAST=NaN",
            "Techniques=Lightroom@qUINT_lightroom.fx\n[qUINT_lightroom.fx]\nLIGHTROOM_GLOBAL_CONTRAST=../../oops",
            "Techniques=MXAO@qUINT_mxao.fx\n[qUINT_mxao.fx]\nPreprocessorDefinitions=UNTRUSTED=C:/bad",
            "Techniques=MXAO@qUINT_mxao.fx\n[qUINT_mxao.fx]\nMXAO_GLOBAL_SAMPLE_QUALITY_PRESET=999",
            "Techniques=Lightroom@qUINT_lightroom.fx\nTechniques=Bloom@qUINT_bloom.fx",
        ] {assert!(validate_bytes(s.as_bytes()).is_err());}
        assert!(validate_bytes(&[0xff,0xff]).is_err());
    }
    #[test] fn new_builtin_slots_and_safe_reshade_metadata() {
        let requested=[("ice","0.240000","0.410000"),("amber","0.300000","0.360000"),("arena","0.390000","0.480000")];
        for (id,contrast,sharp) in requested {
            let preset=builtin(id).unwrap();
            assert!(validate_bytes(preset.as_bytes()).is_ok());
            assert!(preset.contains(&format!("LIGHTROOM_GLOBAL_CONTRAST={contrast}")));
            assert!(preset.contains(&format!("SHARP_STRENGTH={sharp}")));
            assert!(preset.contains("PreprocessorDefinitions="));
            assert!(preset.contains("SHARPEN_MODE=1"));
            assert_eq!(normalize_import_techniques(preset.as_bytes()).unwrap(),preset.as_bytes());
            assert_eq!(custom_fingerprint(true,id,""),Some(format!("builtin:{id}:{:x}",Sha256::digest(preset.as_bytes()))));
        }
        assert_eq!(custom_fingerprint(true,"imported","C:/fixture/snapshot.ini"),Some("imported:C:/fixture/snapshot.ini".into()));
        let head="Techniques=DELC_Sharpen@qUINT_sharp.fx\nPreprocessorDefinitions=\n[qUINT_sharp.fx]\n";
        for mode in ["0","1"] {assert!(validate_bytes(format!("{head}SHARPEN_MODE={mode}").as_bytes()).is_ok());}
        for mode in ["2","-1","0.5","NaN","0,1"] {assert!(validate_bytes(format!("{head}SHARPEN_MODE={mode}").as_bytes()).is_err());}
        assert!(validate_bytes(b"Techniques=DELC_Sharpen@qUINT_sharp.fx\nPreprocessorDefinitions=RESHADE_DEPTH_INPUT_IS_REVERSED=1").is_err());
        assert!(validate_bytes(b"Techniques=DELC_Sharpen@qUINT_sharp.fx\nPreprocessorDefinitions=\nPreprocessorDefinitions=").is_err());
        assert!(validate_bytes(b"Techniques=Lightroom@qUINT_lightroom.fx\n[qUINT_lightroom.fx]\nSHARPEN_MODE=1").is_err());
    }
    #[test] fn duplicate_techniques_are_normalized_only_when_importing() {
        let source="\u{feff}; keep comments\r\nTechniques=MXAO@qUINT_mxao.fx,MXAO@qUINT_mxao.fx,Lightroom@qUINT_lightroom.fx\r\nTechniqueSorting=Lightroom@qUINT_lightroom.fx,MXAO@qUINT_mxao.fx,Lightroom@qUINT_lightroom.fx,DELC_Sharpen@qUINT_sharp.fx,DELC_Sharpen@qUINT_sharp.fx\r\n\r\n[qUINT_mxao.fx]\r\nMXAO_SAMPLE_RADIUS=3.0\r\n";
        let expected="\u{feff}; keep comments\r\nTechniques=MXAO@qUINT_mxao.fx,Lightroom@qUINT_lightroom.fx\r\nTechniqueSorting=Lightroom@qUINT_lightroom.fx,MXAO@qUINT_mxao.fx,DELC_Sharpen@qUINT_sharp.fx\r\n\r\n[qUINT_mxao.fx]\r\nMXAO_SAMPLE_RADIUS=3.0\r\n";
        assert!(validate_bytes(source.as_bytes()).is_err()); // strict managed path
        let normalized=normalize_import_techniques(source.as_bytes()).unwrap();
        assert_eq!(normalized,expected.as_bytes());
        assert!(validate_bytes(&normalized).is_ok());
        assert_eq!(normalize_import_techniques(&normalized).unwrap(),normalized); // idempotent
        for builtin in [BUILTIN_ICE,BUILTIN_AMBER,BUILTIN_ARENA,PRESET,ULTRA] {
            assert_eq!(normalize_import_techniques(builtin.as_bytes()).unwrap(),builtin.as_bytes());
        }
    }
    #[test] fn normalization_cannot_relax_other_rules() {
        let repeated="Techniques=MXAO@qUINT_mxao.fx,MXAO@qUINT_mxao.fx\n";
        for extra in [
            "TechniqueSorting=Unknown@evil.fx,Unknown@evil.fx\n",
            "TechniqueSorting=MXAO@qUINT_mxao.fx,MXAO@../qUINT_mxao.fx\n",
            "EffectSearchPaths=C:/script\n", "[GENERAL]\nAddons=C:/bad.dll\n",
            "[qUINT_mxao.fx]\nMXAO_SAMPLE_RADIUS=NaN\n",
            "[qUINT_mxao.fx]\nMXAO_GLOBAL_SAMPLE_QUALITY_PRESET=999\n",
            "[qUINT_mxao.fx]\nPreprocessorDefinitions=UNTRUSTED=C:/bad\n",
            "[qUINT_mxao.fx]\n[qUINT_mxao.fx]\n",
            "Techniques=MXAO@qUINT_mxao.fx\n",
        ] {assert!(normalize_import_techniques(format!("{repeated}{extra}").as_bytes()).is_err());}
        assert!(normalize_import_techniques(b"Techniques=Unknown@evil.fx,Unknown@evil.fx").is_err());
        let oversized=format!("{repeated}TechniqueSorting={}",vec!["MXAO@qUINT_mxao.fx";256].join(","));
        assert!(normalize_import_techniques(oversized.as_bytes()).is_err());
    }
    #[test] fn old_modes_ignore_saved_custom_and_invalid_custom_rejects() {
        assert!(validate_selection(false,false,false,"invalid","bogus").is_ok());
        assert!(validate_selection(true,true,false,"invalid","bogus").is_ok());
        assert!(validate_selection(true,false,true,"ice","").is_ok());
        assert!(validate_selection(true,false,true,"not-a-preset","").is_err());
        assert!(validate_selection(false,false,true,"ice","").is_err());
        assert!(validate_selection(true,true,true,"ice","").is_err());
        assert_eq!(custom_fingerprint(false,"ice",""),None);
    }
}

//! User-owned FragLight release channel. Only the exact GitHub repository;
//! GitHub's HTTPS release metadata supplies the mandatory SHA-256 asset digest.
//! The new channel has no upstream signing key: it never falls back to upstream,
//! an arbitrary URL or a missing digest. Private access uses the user's own
//! authenticated, publisher-verified official GitHub CLI, never exposed tokens.
use base64::Engine;
use minisign_verify::{PublicKey, Signature};
use serde::Deserialize;
use sha2::{Digest,Sha256};
use std::io::{Read,Write};
use std::path::{Path,PathBuf};
use std::time::{Duration,Instant,SystemTime,UNIX_EPOCH};
use std::{fs,sync::Mutex};

const REPO:&str="https://github.com/semmiarchive/FragLight";
const API:&str="https://api.github.com/repos/semmiarchive/FragLight/releases";
const MAX_METADATA:usize=512*1024;
const MAX_ASSET:u64=512*1024*1024;
const PRIVATE_ERR:&str="FragLight update repository is private or unavailable. Use the official GitHub CLI to sign in with repository access, then try again.";
const INVALID_ERR:&str="The FragLight GitHub release has invalid update metadata.";
const HASH_ERR:&str="The FragLight update failed SHA-256 verification. Nothing was installed.";
const NETWORK_ERR:&str="Could not reach FragLight's GitHub Releases. Check your connection and try again.";
// Kept solely to verify historical upstream signed files (not the new channel).
const PUBKEY:&str="dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDZGMDFFMUIxMTJBOUJFMEIKUldRTHZxa1NzZUVCYjRPUzBWYzR4UnBQMmVGcWdoRFdxdVNUSVpsVXA0VGxMdGJRdDV0R1o1cEQK";

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
enum Source{Public,PrivateGh}
#[derive(Debug,Clone)]
pub struct Release {
    pub version:String,
    pub notes:String,
    tag:String,
    digest:[u8;32],
    size:u64,
    source:Source,
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,PartialOrd,Ord)]
struct Version(u32,u32,u32,u32);
fn number(s:&str)->Option<u32>{
    if s.is_empty() || (s.len()>1 && s.starts_with('0')) || !s.bytes().all(|b|b.is_ascii_digit()) || s.len()>9 {return None;}
    s.parse().ok()
}
fn parse_ver(tag:&str)->Option<Version>{
    let (version,revision)=tag.strip_prefix('v')?.split_once("-R")?;
    let mut p=version.split('.');
    let v=Version(number(p.next()?)?,number(p.next()?)?,number(p.next()?)?,number(revision)?);
    if p.next().is_some() || v.3==0 {return None;}
    Some(v)
}
pub fn newer(version:&str,current:&str)->bool{
    parse_ver(version).zip(parse_ver(current)).is_some_and(|(a,b)|a>b)
}
fn asset_name(tag:&str)->String{ format!("FragLight.Custom.ReShade.{}.exe",tag.trim_start_matches('v')) }
fn asset_url(tag:&str)->String{ format!("{REPO}/releases/download/{tag}/{}",asset_name(tag)) }
fn parse_hex(s:&str)->Option<[u8;32]>{
    if s.len()!=64 || !s.bytes().all(|b|b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {return None;}
    let mut hash=[0;32];
    for (i,b) in hash.iter_mut().enumerate(){*b=u8::from_str_radix(&s[i*2..i*2+2],16).ok()?;}
    Some(hash)
}

#[derive(Deserialize)]
struct GitHubAsset {
    id:u64, name:String, size:u64, state:String, digest:Option<String>,
    url:String, browser_download_url:String,
}
#[derive(Deserialize)]
struct GitHubRelease {
    tag_name:String, draft:bool, prerelease:bool, html_url:String,
    #[serde(default)] body:Option<String>,
    assets:Vec<GitHubAsset>,
}
fn parse_release(raw:&[u8])->Result<Option<Release>,String>{
    let r:GitHubRelease=serde_json::from_slice(raw).map_err(|_|INVALID_ERR)?;
    if r.draft || r.prerelease {return Ok(None);}
    parse_ver(&r.tag_name).ok_or(INVALID_ERR)?;
    if r.html_url!=format!("{REPO}/releases/tag/{}",r.tag_name) {return Err(INVALID_ERR.into());}
    let mut matches=r.assets.iter().filter(|a|a.name==asset_name(&r.tag_name));
    let a=matches.next().ok_or("The FragLight release has no compatible Windows standalone executable.")?;
    if matches.next().is_some() || a.id==0 || a.state!="uploaded" || a.size<64 || a.size>MAX_ASSET
        || a.url!=format!("{API}/assets/{}",a.id) || a.browser_download_url!=asset_url(&r.tag_name) {
        return Err(INVALID_ERR.into());
    }
    let digest=a.digest.as_deref().and_then(|d|d.strip_prefix("sha256:")).and_then(parse_hex)
        .ok_or("The FragLight release lacks a valid SHA-256 digest. The update was not offered.")?;
    Ok(Some(Release{
        version:r.tag_name.trim_start_matches('v').to_owned(),
        notes:r.body.unwrap_or_default().chars().take(16384).collect(),
        tag:r.tag_name,digest,size:a.size,source:Source::Public,
    }))
}
fn filter_latest(raw:&[u8],current:&str)->Result<Option<Release>,String>{
    // Check tag first: older channels need not carry compatible assets.
    let metadata:serde_json::Value=serde_json::from_slice(raw).map_err(|_|INVALID_ERR)?;
    if metadata["draft"].as_bool().ok_or(INVALID_ERR)? || metadata["prerelease"].as_bool().ok_or(INVALID_ERR)? {return Ok(None);}
    let v=metadata["tag_name"].as_str().ok_or(INVALID_ERR)?;
    let version=parse_ver(v).ok_or(INVALID_ERR)?;
    let actual=parse_ver(current).ok_or("Invalid running FragLight release version.")?;
    if version<=actual {return Ok(None);}
    parse_release(raw)
}
fn agent(timeout:u64)->ureq::Agent{
    ureq::Agent::config_builder()
        .https_only(true).max_redirects(0).max_redirects_will_error(false)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_recv_response(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(timeout)))
        .build().into()
}
// No shell string construction. Locate only normal official CLI install paths
// and validate the Windows Authenticode publisher before running anything.
// We never read GH_TOKEN, auth config, keychain entries or run gh auth token.
#[cfg(windows)]
fn timed_command(cmd:&mut std::process::Command,timeout:Duration,limit:usize,progress:impl Fn())->Result<Vec<u8>,String>{
    use std::{process::Stdio,thread};
    crate::util::no_window(cmd);
    let mut child=cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|_|PRIVATE_ERR)?;
    let stdout=child.stdout.take().ok_or(PRIVATE_ERR)?;
    let reader=thread::spawn(move||{
        let mut bytes=Vec::new();stdout.take((limit+1) as u64).read_to_end(&mut bytes).map(|_|bytes)
    });
    let started=Instant::now();
    loop{
        match child.try_wait(){
            Ok(Some(status))=>{
                let bytes=reader.join().map_err(|_|PRIVATE_ERR)?.map_err(|_|PRIVATE_ERR)?;
                if !status.success()||bytes.len()>limit{return Err(PRIVATE_ERR.into());}
                return Ok(bytes);
            },
            Ok(None)=>{},
            Err(_)=>return Err(PRIVATE_ERR.into()),
        }
        if started.elapsed()>timeout{let _=child.kill();let _=child.wait();return Err(PRIVATE_ERR.into());}
        progress();thread::sleep(Duration::from_millis(100));
    }
}
#[cfg(windows)]
fn verified_cli()->Option<(PathBuf,fs::File)>{
    use std::process::Command;
    let mut choices=Vec::new();
    for var in ["ProgramFiles","ProgramW6432","LOCALAPPDATA"]{
        if let Some(base)=std::env::var_os(var){
            let base=PathBuf::from(base);
            if var=="LOCALAPPDATA"{
                choices.push(base.join("Programs").join("GitHub CLI").join("gh.exe"));
                let versions=base.join("Programs").join("GitHubCLI");
                if let Ok(entries)=fs::read_dir(versions){
                    for e in entries.flatten().take(32){
                        let name=e.file_name();
                        if name.to_str().is_some_and(|s|s.len()<32&&!s.is_empty()&&s.bytes().all(|b|b.is_ascii_digit()||b==b'.')) {
                            choices.push(e.path().join("bin").join("gh.exe"));
                        }
                    }
                }
            }else{
                choices.push(base.join("GitHub CLI").join("gh.exe"));
            }
        }
    }
    use std::os::windows::{ffi::OsStringExt,fs::OpenOptionsExt};
    let mut buf=vec![0u16;32768];
    let len=unsafe {windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(buf.as_mut_ptr(),buf.len() as u32)} as usize;
    if len==0 || len>=buf.len(){return None;}
    buf.truncate(len);
    let ps=PathBuf::from(std::ffi::OsString::from_wide(&buf)).join("WindowsPowerShell").join("v1.0").join("powershell.exe");
    plain_file(&ps).ok()?;
    const SIGNER:&str=r#"$ErrorActionPreference='Stop'; $s=Get-AuthenticodeSignature -LiteralPath $env:FRAGLIGHT_CLI_FILE; if ($s.Status -eq 'Valid' -and $s.SignerCertificate.GetNameInfo([System.Security.Cryptography.X509Certificates.X509NameType]::SimpleName,$false) -eq 'GitHub, Inc.') { exit 0 }; exit 1"#;
    for file in choices{
        if plain_file(&file).is_err(){continue;}
        let Ok(file)=fs::canonicalize(file) else {continue;};
        if plain_file(&file).is_err(){continue;}
        // Hold the verified binary open for reading, disallow writes/deletes
        // until its short-lived official CLI process exits.
        let Ok(guard)=fs::OpenOptions::new().read(true).share_mode(1).open(&file) else {continue;};
        let mut c=Command::new(&ps);
        c.args(["-NoProfile","-NonInteractive","-Command",SIGNER]).env("FRAGLIGHT_CLI_FILE",&file);
        if timed_command(&mut c,Duration::from_secs(12),1024,||{}).is_ok(){return Some((file,guard));}
    }
    None
}
#[cfg(windows)]
fn gh_cmd()->Result<(std::process::Command,fs::File),String>{
    let (path,guard)=verified_cli().ok_or(PRIVATE_ERR)?;
    let mut c=std::process::Command::new(path);
    c.env("GH_HOST","github.com").env("GH_PROMPT_DISABLED","1")
        .env("GH_NO_UPDATE_NOTIFIER","1").env("GH_NO_EXTENSION_UPDATE_NOTIFIER","1")
        .env_remove("GH_TOKEN").env_remove("GITHUB_TOKEN").env_remove("GH_ENTERPRISE_TOKEN").env_remove("GITHUB_ENTERPRISE_TOKEN");
    Ok((c,guard))
}
#[cfg(windows)]
fn private_metadata()->Result<Vec<u8>,String>{
    let (mut c,_guard)=gh_cmd()?;
    c.args(["api","--hostname","github.com","repos/semmiarchive/FragLight/releases/latest","-H","Accept: application/vnd.github+json","-H","X-GitHub-Api-Version: 2022-11-28"]);
    timed_command(&mut c,Duration::from_secs(25),MAX_METADATA,||{})
}
#[cfg(not(windows))]
fn private_metadata()->Result<Vec<u8>,String>{Err(PRIVATE_ERR.into())}

#[derive(Debug,PartialEq,Eq)]
enum HttpMetadata {Public,TryPrivate}
fn metadata_status(status:u16)->Result<HttpMetadata,String>{
    match status{
        200=>Ok(HttpMetadata::Public),
        404=>Ok(HttpMetadata::TryPrivate),
        403|429=>Err("GitHub update checks are temporarily rate-limited or unavailable. Try again later.".into()),
        _=>Err(NETWORK_ERR.into()),
    }
}
fn get_metadata()->Result<(Vec<u8>,Source),String>{
    let url=format!("{API}/latest");
    let mut response=agent(20).get(&url)
        .header("User-Agent","FragLight-Updater")
        .header("Accept","application/vnd.github+json")
        .header("X-GitHub-Api-Version","2022-11-28")
        .call().map_err(|_|NETWORK_ERR)?;
    match metadata_status(response.status().as_u16())?{
        HttpMetadata::Public=>{},
        HttpMetadata::TryPrivate=>return private_metadata().map(|b|(b,Source::PrivateGh)),
    }
    let mut data=Vec::new();
    response.body_mut().with_config().limit((MAX_METADATA+1) as u64).reader().take((MAX_METADATA+1) as u64)
        .read_to_end(&mut data).map_err(|_|NETWORK_ERR)?;
    if data.len()>MAX_METADATA {return Err(INVALID_ERR.into());}
    Ok((data,Source::Public))
}
type CheckResult=Result<Option<Release>,String>;
static CHECK:Mutex<Option<(Instant,String,CheckResult)>>=Mutex::new(None);
/// Coalesce concurrent startup/manual checks, cache briefly, never auto-install.
pub fn check(current:&str)->CheckResult{
    parse_ver(current).ok_or("Invalid running FragLight release version.")?;
    let mut cache=CHECK.lock().map_err(|_|NETWORK_ERR)?;
    if let Some((at,v,result))=cache.as_ref() && v==current && at.elapsed()<Duration::from_secs(45){return result.clone();}
    let result=get_metadata().and_then(|(raw,source)|filter_latest(&raw,current).map(|release|release.map(|mut r|{r.source=source;r})));
    *cache=Some((Instant::now(),current.to_owned(),result.clone()));
    result
}
fn approved_redirect(location:&str)->bool{
    if location.len()>8192 || location.contains('\\') || location.chars().any(|c|c.is_control()) {return false;}
    let Ok(uri)=location.parse::<ureq::http::Uri>() else {return false;};
    uri.scheme_str()==Some("https") &&
        uri.authority().is_some_and(|a|matches!(a.as_str(),"release-assets.githubusercontent.com"|"objects.githubusercontent.com"))
        && uri.path().starts_with("/github-production-release-asset")
}

fn b64(s:&str)->Result<String,String>{
    let raw=base64::engine::general_purpose::STANDARD.decode(s.trim()).map_err(|e|e.to_string())?;
    String::from_utf8(raw).map_err(|e|e.to_string())
}
/// Historical upstream signature utility; not used by the owner-repo updater.
pub fn verify(data:&[u8],signature:&str)->Result<(),String>{
    let key=PublicKey::decode(&b64(PUBKEY)?).map_err(|e|e.to_string())?;
    let sig=Signature::decode(&b64(signature)?).map_err(|e|e.to_string())?;
    key.verify(data,&sig,true).map_err(|_| t!("the update's signature doesn't match, it wasn't installed").to_string())
}

fn is_reparse(meta:&fs::Metadata)->bool{
    if meta.file_type().is_symlink(){return true;}
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes()&0x400!=0 {return true;}
    }
    false
}
fn local_absolute(p:&Path)->bool{
    if !p.is_absolute(){return false;}
    #[cfg(windows)]{
        use std::path::{Component,Prefix};
        if !matches!(p.components().next(),Some(Component::Prefix(x)) if matches!(x.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_))){return false;}
    }
    true
}
fn plain_file(p:&Path)->Result<fs::Metadata,String>{
    let m=fs::symlink_metadata(p).map_err(|_|"Cannot read the FragLight update file.")?;
    if !m.is_file() || is_reparse(&m) || !local_absolute(p){return Err("Invalid local FragLight update file.".into());}
    Ok(m)
}
fn plain_dir(p:&Path)->Result<PathBuf,String>{
    let m=fs::symlink_metadata(p).map_err(|_|"Cannot access the FragLight update folder.")?;
    if !m.is_dir() || is_reparse(&m) || !local_absolute(p){return Err("Invalid local FragLight update folder.".into());}
    let c=fs::canonicalize(p).map_err(|_|"Cannot access the FragLight update folder.")?;
    if !local_absolute(&c){return Err("Invalid local FragLight update folder.".into());}
    Ok(c)
}
fn staging_root(create:bool)->Result<PathBuf,String>{
    let parent=crate::util::data_dir();
    if !local_absolute(&parent){return Err("Invalid FragLight data folder.".into());}
    if create && !parent.exists(){fs::create_dir_all(&parent).map_err(|_|"Cannot access the FragLight data folder.")?;}
    let parent=plain_dir(&parent)?;
    let root=parent.join("updates-r11");
    if create {match fs::create_dir(&root){Ok(())=>{},Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(_)=>return Err("Cannot create the FragLight update folder.".into())}}
    let root=plain_dir(&root)?;
    if root.parent()!=Some(parent.as_path()){return Err("Invalid local FragLight update folder.".into());}
    Ok(root)
}
fn fresh_stage(tag:&str)->Result<PathBuf,String>{
    parse_ver(tag).ok_or(INVALID_ERR)?;
    let root=staging_root(true)?;
    let stamp=SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_|"Cannot create update folder.")?.as_nanos();
    for suffix in 0..16 {
        let path=root.join(format!("update-{tag}-{stamp}-{suffix}"));
        match fs::create_dir(&path){Ok(())=>return plain_dir(&path),Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(_)=>return Err("Cannot create update folder.".into())}
    }
    Err("Cannot create update folder.".into())
}
fn valid_stage(path:&Path,tag:&str)->Result<PathBuf,String>{
    parse_ver(tag).ok_or(INVALID_ERR)?;
    let original=plain_dir(path)?;
    if original.parent()!=Some(staging_root(false)?.as_path())
        || !original.file_name().and_then(|s|s.to_str()).is_some_and(|s|s.starts_with(&format!("update-{tag}-"))
            && s.strip_prefix(&format!("update-{tag}-")).is_some_and(|s|s.len()<=64 && s.bytes().all(|c|c.is_ascii_digit()||c==b'-'))) {
        return Err("Invalid FragLight update staging folder.".into());
    }
    Ok(original)
}
fn hash_file(path:&Path,max:u64)->Result<([u8;32],u64),String>{
    let m=plain_file(path)?;
    if m.len()>max {return Err(HASH_ERR.into());}
    let mut f=fs::File::open(path).map_err(|_|HASH_ERR)?;
    let mut hash=Sha256::new();let mut size=0u64;let mut buf=[0u8;64*1024];
    loop {
        let n=f.read(&mut buf).map_err(|_|HASH_ERR)?;
        if n==0{break;}
        size+=n as u64;if size>max{return Err(HASH_ERR.into());}hash.update(&buf[..n]);
    }
    Ok((hash.finalize().into(),size))
}
fn verify_asset(path:&Path,rel:&Release)->Result<(),String>{
    let (digest,size)=hash_file(path,rel.size)?;
    if size!=rel.size||digest!=rel.digest{return Err(HASH_ERR.into());}
    let mut magic=[0;2];
    fs::File::open(path).and_then(|mut f|f.read_exact(&mut magic)).map_err(|_|HASH_ERR)?;
    if &magic!=b"MZ"{return Err("The verified update is not a Windows executable.".into());}
    Ok(())
}
#[derive(Debug,Clone)]
pub struct VerifiedUpdate {stage:PathBuf,release:Release}
impl VerifiedUpdate {
    pub fn path(&self)->PathBuf{self.stage.join("asset.exe")}
    pub fn tag(&self)->&str{&self.release.tag}
    pub fn digest_hex(&self)->String{self.release.digest.iter().map(|b|format!("{b:02x}")).collect()}
    pub fn size(&self)->u64{self.release.size}
    pub fn verify(&self)->Result<(),String>{valid_stage(&self.stage,&self.release.tag)?;verify_asset(&self.path(),&self.release)}
    pub fn save_to_downloads(&self)->Result<PathBuf,String>{deliver_to(&self.stage,&self.release,&downloads_dir()?)}
    /// An installed portable wrapper performs the actual replacement after
    /// receiving a validated request and the native application exits normally.
    /// A development build without a wrapper can instead save to Downloads.
    pub fn request_portable_apply(&self,current:&str)->Result<bool,String>{
        self.verify()?;
        if !newer(self.tag(),current){return Err("The selected release is not newer.".into());}
        #[cfg(windows)] {
            if std::env::var_os("FRAGLIGHT_SELF_UPDATE_EXE").is_none()
                && std::env::var_os("FRAGLIGHT_SELF_UPDATE_PARENT_PID").is_none()
                && std::env::var_os("FRAGLIGHT_SELF_UPDATE_REQUEST").is_none()
                && std::env::var_os("FRAGLIGHT_SELF_UPDATE_NONCE").is_none(){return Ok(false);}
            let _guard=crate::thumbnail_capture::operation_guard()?;
            return portable::request(self);
        }
        #[cfg(not(windows))] {Ok(false)}
    }
}
#[cfg(windows)]
fn private_download(rel:&Release,on:&dyn Fn(f64,f64))->Result<VerifiedUpdate,String>{
    let stage=fresh_stage(&rel.tag)?;
    let name=asset_name(&rel.tag);
    let (mut c,_guard)=gh_cmd()?;
    c.args(["release","download",&rel.tag,"--repo","github.com/semmiarchive/FragLight","--pattern",&name,"--dir"]).arg(&stage);
    let source=stage.join(&name);
    timed_command(&mut c,Duration::from_secs(900),16*1024,||{
        if let Ok(m)=fs::metadata(&source){on(m.len().min(rel.size) as f64/1048576.,rel.size as f64/1048576.);}
    })?;
    verify_asset(&source,rel)?;
    let path=stage.join("asset.exe");
    if path.exists(){return Err(INVALID_ERR.into());}
    fs::rename(&source,&path).map_err(|_|"Cannot stage the verified private update.")?;
    on(rel.size as f64/1048576.,rel.size as f64/1048576.);
    Ok(VerifiedUpdate{stage,release:rel.clone()})
}
#[cfg(not(windows))]
fn private_download(_: &Release,_:&dyn Fn(f64,f64))->Result<VerifiedUpdate,String>{Err(PRIVATE_ERR.into())}
/// Caller invokes only after the user presses Update. Exact owner/tag asset;
/// redirected CDN requests must remain HTTPS on GitHub's release-asset hosts.
pub fn download(rel:&Release,on:&dyn Fn(f64,f64))->Result<VerifiedUpdate,String>{
    parse_ver(&rel.tag).ok_or(INVALID_ERR)?;
    if rel.source==Source::PrivateGh{return private_download(rel,on);}
    let client=agent(900);
    let mut url=asset_url(&rel.tag);
    let mut redirects=0;
    let mut response=loop{
        let r=client.get(&url).header("User-Agent","FragLight-Updater").header("Accept-Encoding","identity").call().map_err(|_|NETWORK_ERR)?;
        if matches!(r.status().as_u16(),301|302|303|307|308){
            let next=r.headers().get("location").and_then(|v|v.to_str().ok()).filter(|s|approved_redirect(s)).ok_or(INVALID_ERR)?;
            redirects+=1;if redirects>3 {return Err(INVALID_ERR.into());}
            url=next.to_owned();continue;
        }
        if r.status().as_u16()!=200{return Err(NETWORK_ERR.into());}
        break r;
    };
    if let Some(n)=response.headers().get("content-length").and_then(|v|v.to_str().ok()).and_then(|v|v.parse::<u64>().ok())
        && n!=rel.size{return Err(HASH_ERR.into());}
    let stage=fresh_stage(&rel.tag)?;
    let path=stage.join("asset.exe");
    let result=(||->Result<(),String>{
        let mut f=fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|_|"Cannot save the verified update.")?;
        let mut body=response.body_mut().with_config().limit(rel.size+1).reader();
        let mut hash=Sha256::new();let mut count=0u64;let mut buf=[0u8;64*1024];
        loop{
            let n=body.read(&mut buf).map_err(|_|NETWORK_ERR)?;if n==0{break;}
            count+=n as u64;if count>rel.size{return Err(HASH_ERR.into());}
            hash.update(&buf[..n]);f.write_all(&buf[..n]).map_err(|_|"Cannot save the verified update.")?;
            on(count as f64/1048576.,rel.size as f64/1048576.);
        }
        let digest:[u8;32]=hash.finalize().into();
        if count!=rel.size||digest!=rel.digest{return Err(HASH_ERR.into());}
        f.sync_all().map_err(|_|"Cannot save the verified update.")?;drop(f);
        verify_asset(&path,rel)
    })();
    if let Err(e)=result {let _=fs::remove_file(&path);return Err(e);}
    Ok(VerifiedUpdate{stage,release:rel.clone()})
}

#[derive(Debug,PartialEq,Eq)]
enum Ack{Accepted,Refused,Ignore}
fn parse_ack(raw:&str,nonce:&str)->Ack{
    let raw=raw.trim_end_matches(['\r','\n']);
    if raw==format!("OK\t{nonce}"){Ack::Accepted}
    else if raw.strip_prefix(&format!("ERROR\t{nonce}\t")).is_some(){Ack::Refused}
    else{Ack::Ignore}
}
#[cfg(windows)]
mod portable {
    use super::*;
    use std::{ffi::OsString,os::windows::ffi::{OsStrExt,OsStringExt},thread};
    use windows_sys::Win32::{
        Foundation::{CloseHandle,HANDLE,WAIT_OBJECT_0},
        Storage::FileSystem::MoveFileW,
        System::Threading::{OpenProcess,QueryFullProcessImageNameW,WaitForSingleObject,PROCESS_QUERY_LIMITED_INFORMATION,PROCESS_SYNCHRONIZE},
    };
    struct Handle(HANDLE);
    impl Drop for Handle{fn drop(&mut self){unsafe{CloseHandle(self.0);}}}
    const BAD:&str="The portable FragLight launcher update session is invalid. No executable was changed.";
    fn wide(p:&Path)->Vec<u16>{p.as_os_str().encode_wide().chain(Some(0)).collect()}
    fn ordinary(p:&Path)->String{
        let text=p.to_string_lossy();
        if let Some(s)=text.strip_prefix(r"\\?\") && s.as_bytes().get(1)==Some(&b':'){return s.to_owned();}
        text.into_owned()
    }
    fn parent_process(pid:u32)->Result<(Handle,PathBuf),String>{
        if pid==0||pid==std::process::id(){return Err(BAD.into());}
        let h=unsafe{OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION|PROCESS_SYNCHRONIZE,0,pid)};
        if h.is_null(){return Err(BAD.into());}
        let handle=Handle(h);
        let mut b=vec![0u16;32768];let mut len=b.len() as u32;
        if unsafe{QueryFullProcessImageNameW(h,0,b.as_mut_ptr(),&mut len)}==0{return Err(BAD.into());}
        b.truncate(len as usize);
        let path=PathBuf::from(OsString::from_wide(&b));plain_file(&path)?;
        Ok((handle,fs::canonicalize(path).map_err(|_|BAD)?))
    }
    pub(super) fn request(update:&VerifiedUpdate)->Result<bool,String>{
        let fields=["FRAGLIGHT_SELF_UPDATE_EXE","FRAGLIGHT_SELF_UPDATE_PARENT_PID","FRAGLIGHT_SELF_UPDATE_REQUEST","FRAGLIGHT_SELF_UPDATE_NONCE"].map(std::env::var_os);
        if fields.iter().all(Option::is_none){return Ok(false);}
        let [Some(exe),Some(pid),Some(request),Some(nonce)]=fields else {return Err(BAD.into());};
        let outer=PathBuf::from(exe);plain_file(&outer)?;
        let outer=fs::canonicalize(&outer).map_err(|_|BAD)?;
        let pid=pid.to_str().and_then(|s|s.parse::<u32>().ok()).ok_or(BAD)?;
        let (parent,actual)=parent_process(pid)?;
        if actual!=outer{return Err(BAD.into());}
        // Never allow the immutable native application cache to be a target.
        let cache=PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(BAD)?).join("FragLightPortable");
        let cache=plain_dir(&cache)?;
        if outer.starts_with(&cache){return Err(BAD.into());}
        let session_root=plain_dir(&cache.join("updates"))?;
        if session_root.parent()!=Some(cache.as_path()){return Err(BAD.into());}
        let request=PathBuf::from(request);
        if !local_absolute(&request)||request.file_name().and_then(|n|n.to_str())!=Some("request.tsv"){return Err(BAD.into());}
        let session=plain_dir(request.parent().ok_or(BAD)?)?;
        let name=session.file_name().and_then(|n|n.to_str()).and_then(|n|n.strip_prefix("session-")).ok_or(BAD)?;
        if session.parent()!=Some(session_root.as_path()) || !name.bytes().all(|b|b.is_ascii_hexdigit()||b==b'-') || name.bytes().filter(u8::is_ascii_hexdigit).count()!=32 {return Err(BAD.into());}
        let nonce=nonce.to_str().filter(|n|n.len()==64&&n.bytes().all(|b|b.is_ascii_hexdigit())).ok_or(BAD)?;
        let target=session.join("request.tsv");let ack=session.join("ack.tsv");let tmp=session.join("request.tsv.tmp");
        if target.exists()||ack.exists()||tmp.exists(){return Err(BAD.into());}
        update.verify()?;
        let asset=ordinary(&update.path());
        if asset.chars().any(|c|c.is_control()){return Err(BAD.into());}
        let tag=update.tag();let filename=asset_name(tag);let sha=update.digest_hex();
        let body=format!("FRAGLIGHT-UPDATE-V1\nnonce\t{nonce}\nrepo\tsemmiarchive/FragLight\ntag\t{tag}\nasset\t{filename}\nsha256\t{sha}\nsize\t{}\npath\t{asset}\n",update.size());
        let mut f=fs::OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(|_|BAD)?;
        if f.write_all(body.as_bytes()).and_then(|()|f.sync_all()).is_err(){drop(f);let _=fs::remove_file(&tmp);return Err(BAD.into());}
        drop(f);
        // Same-dir atomic move, with no overwrite if any competing command exists.
        if unsafe{MoveFileW(wide(&tmp).as_ptr(),wide(&target).as_ptr())}==0 {let _=fs::remove_file(&tmp);return Err(BAD.into());}
        let start=Instant::now();
        while start.elapsed()<Duration::from_secs(120){
            if unsafe{WaitForSingleObject(parent.0,0)}==WAIT_OBJECT_0{return Err(BAD.into());}
            if let Ok(meta)=plain_file(&ack) && meta.len()<=1024
                && let Ok(raw)=fs::read_to_string(&ack){
                match parse_ack(&raw,nonce) {
                    Ack::Accepted=>{
                        let mut commit=fs::OpenOptions::new().write(true).create_new(true).open(session.join("commit.tsv")).map_err(|_|BAD)?;
                        commit.write_all(format!("COMMIT\t{nonce}\n").as_bytes()).and_then(|()|commit.sync_all()).map_err(|_|BAD)?;
                        return Ok(true);
                    },
                    Ack::Refused=>return Err("The launcher refused the replacement. The original FragLight executable is unchanged.".into()),
                    Ack::Ignore=>{},
                }
            }
            thread::sleep(Duration::from_millis(150));
        }
        Err("The FragLight launcher did not confirm replacement. The app remains open.".into())
    }
}

// The app runs an inner native executable from the portable launcher's
// immutable, hash-verified cache, not the outer portable EXE itself. Replacing
// current_exe would corrupt that cache. Deliver the verified new one-file
// portable download to Downloads instead, never execute /S or silently launch.
fn downloads_dir()->Result<PathBuf,String>{
    let home=std::env::var("USERPROFILE").map_err(|_|"Cannot locate your Downloads folder.")?;
    #[cfg(windows)]
    if let Some(p)=crate::steam::reg(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders","{374DE290-123F-4565-9164-39C4925E467B}") {
        let p=PathBuf::from(p.replace("%USERPROFILE%",&home));
        if p.is_dir(){return plain_dir(&p);}
    }
    plain_dir(&Path::new(&home).join("Downloads"))
}
fn deliver_to(stage:&Path,rel:&Release,dir:&Path)->Result<PathBuf,String>{
    let stage=valid_stage(stage,&rel.tag)?;
    let asset=stage.join("asset.exe");
    verify_asset(&asset,rel)?;
    let dir=plain_dir(dir)?;
    let name=asset_name(&rel.tag);
    let stem=name.strip_suffix(".exe").ok_or(INVALID_ERR)?;
    for n in 0..100 {
        let path=dir.join(if n==0{name.clone()}else{format!("{stem} ({n}).exe")});
        if path.exists(){
            // Never replace an unrelated user file. An already verified
            // identical copy is useful and can be returned as-is.
            if verify_asset(&path,rel).is_ok(){return Ok(path);}
            continue;
        }
        let mut target=match fs::OpenOptions::new().write(true).create_new(true).open(&path){
            Ok(f)=>f,
            Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>continue,
            Err(_)=>return Err("Cannot save the FragLight update in Downloads.".into()),
        };
        let copied=(||->Result<(),String>{
            let mut source=fs::File::open(&asset).map_err(|_|HASH_ERR)?;
            if std::io::copy(&mut source,&mut target).and_then(|_|target.sync_all()).is_err(){return Err("Cannot save the FragLight update in Downloads.".into());}
            Ok(())
        })();
        drop(target);
        if copied.is_err()||verify_asset(&path,rel).is_err(){
            let _=fs::remove_file(&path);return Err("The update could not be saved and verified in Downloads.".into());
        }
        return Ok(path);
    }
    Err("Too many files with the same FragLight update name in Downloads.".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn metadata(tag:&str,digest:Option<&str>)->serde_json::Value{
        serde_json::json!({"tag_name":tag,"draft":false,"prerelease":false,
          "html_url":format!("{REPO}/releases/tag/{tag}"),
          "assets":[{"id":7,"name":asset_name(tag),"size":4096,"state":"uploaded","digest":digest,
            "browser_download_url":asset_url(tag),"url":format!("{API}/assets/7")}]})
    }
    const HASH:&str="sha256:bf54091eeec08abbe42241820b7a9f1e412f9c61631bb0d48c31fe3db839664d";
    fn f(v:&serde_json::Value)->CheckResult{filter_latest(&serde_json::to_vec(v).unwrap(),"v0.32.1-R11")}
    #[test]fn versions_and_actual_release(){
        assert_eq!(parse_ver("v0.32.1-R11"),Some(Version(0,32,1,11)));
        assert!(newer("v0.32.1-R12","v0.32.1-R11"));assert!(newer("v0.32.10-R12","v0.32.2-R99"));
        assert!(!newer("v0.32.0-R99","v0.32.1-R11"));
        assert!(!newer("v0.32.1-R11","v0.32.1-R11"));
        for bad in ["0.32.1","v0.32.1","v0.32.1-R0","v0.32.01-R11","v0.32.1-R12/../x","v0.32.1-beta","v0.32.1-R01","v0.32.1-R12+meta"]{assert!(parse_ver(bad).is_none());}
        assert!(f(&metadata("v0.32.2-R12",Some(HASH))).unwrap().is_some());
        assert!(f(&metadata("v0.32.1-R11",Some(HASH))).unwrap().is_none());
        assert!(f(&metadata("v0.32.0-R10",Some(HASH))).unwrap().is_none());
    }
    #[test]fn rejects_bad_releases(){
        let mut v=metadata("v0.32.2-R12",None);assert!(f(&v).is_err());
        v=metadata("v0.32.2-R12",Some("sha256:invalid"));assert!(f(&v).is_err());
        v=metadata("v0.32.2-R12",Some(HASH));v["draft"]=true.into();assert!(f(&v).unwrap().is_none());
        v["draft"]=false.into();v["prerelease"]=true.into();assert!(f(&v).unwrap().is_none());
        v["prerelease"]=false.into();v["assets"][0]["browser_download_url"]="https://example.com/FragLight.exe".into();assert!(f(&v).is_err());
        v=metadata("v0.32.2-R12",Some(HASH));v["html_url"]="https://github.com/Other/FragLight/releases/tag/v0.32.2-R12".into();assert!(f(&v).is_err());
        v=metadata("v0.32.2-R12",Some(HASH));v["assets"][0]["size"]=u64::MAX.into();assert!(f(&v).is_err());
    }
    #[test]fn redirects_are_exact_hosts(){
        assert!(approved_redirect("https://release-assets.githubusercontent.com/github-production-release-asset/1/a?x=1"));
        assert!(approved_redirect("https://objects.githubusercontent.com/github-production-release-asset-2e65be/1/a"));
        for url in ["http://release-assets.githubusercontent.com/github-production-release-asset/1",
            "https://release-assets.githubusercontent.com.evil.example/github-production-release-asset/1","https://release-assets.githubusercontent.com@evil.example/github-production-release-asset/1",
            "https://github.com/other/repo","https://example.com/x","//release-assets.githubusercontent.com/github-production-release-asset/1","https://release-assets.githubusercontent.com:8080/github-production-release-asset/1"]{
            assert!(!approved_redirect(url),"{url}");
        }
    }
    #[test]fn verifies_file_digest_and_size(){
        let p=std::env::temp_dir().join(format!("fraglight-updater-fixture-{}.exe",SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        let mut data=vec![0u8;128];data[..2].copy_from_slice(b"MZ");
        let mut file=fs::OpenOptions::new().create_new(true).write(true).open(&p).unwrap();file.write_all(&data).unwrap();drop(file);
        let rel=Release{version:"0.32.2-R12".into(),notes:String::new(),tag:"v0.32.2-R12".into(),digest:Sha256::digest(&data).into(),size:data.len() as u64,source:Source::Public};
        assert!(verify_asset(&p,&rel).is_ok());
        data[127]^=1;fs::write(&p,&data).unwrap();assert!(verify_asset(&p,&rel).is_err());let _=fs::remove_file(p);
    }
    #[test]fn metadata_status_and_no_downgrades(){
        assert_eq!(metadata_status(200).unwrap(),HttpMetadata::Public);
        assert_eq!(metadata_status(404).unwrap(),HttpMetadata::TryPrivate);
        for status in [301,302,401,403,429,500,503]{assert!(metadata_status(status).is_err());}
        // R10 has exactly this repository tag and SHA-256 from the owner's
        // authorized read-only metadata; it cannot be offered to R11.
        let mut old=metadata("v0.32.0-R10",Some(HASH));
        old["assets"][0]["id"]=979000582.into();
        old["assets"][0]["url"]=format!("{API}/assets/979000582").into();
        old["assets"][0]["size"]=95285760.into();
        assert!(f(&old).unwrap().is_none());
        let release=parse_release(&serde_json::to_vec(&old).unwrap()).unwrap().unwrap();
        assert_eq!(release.size,95285760);
        let mut future=metadata("v0.32.2-R12",Some(HASH));
        let duplicate=future["assets"][0].clone();
        future["assets"].as_array_mut().unwrap().push(duplicate);
        assert!(f(&future).is_err());
    }
    #[test]fn acknowledgement_requires_matching_token_and_exact_success(){
        let nonce="0123456789abcdef".repeat(4);
        assert_eq!(parse_ack(&format!("OK\t{nonce}\r\n"),&nonce),Ack::Accepted);
        assert_eq!(parse_ack(&format!("ERROR\t{nonce}\tinvalid"),&nonce),Ack::Refused);
        assert_eq!(parse_ack("OK\tbad",&nonce),Ack::Ignore);
        assert_eq!(parse_ack(&format!("OK\t{nonce}\textra"),&nonce),Ack::Ignore);
    }
    #[test]fn verification_of_historical_upstream_installer_is_unchanged(){
        assert!(verify(b"invalid","invalid").is_err());
    }
}


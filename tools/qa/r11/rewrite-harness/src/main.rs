// Isolated structural acceptance harness. Includes the real application rewrite implementation;
// no game startup, network, player account mutation, or original demo writes.
#![allow(dead_code)]
macro_rules! t { ($s:literal) => { $s }; }
#[path = "../../../../../core/src/skins.rs"] mod skins;
#[path = "../../../../../core/src/skins_legacy.rs"] mod skins_legacy;
use std::{path::{Path,PathBuf}, fs};
use serde::Deserialize;
#[derive(Deserialize)] struct Repro {steamid:String,ranges:Vec<(u32,u32)>, #[serde(flatten)] plan:skins::Plan}
fn main()->Result<(),String>{
 let a:Vec<String>=std::env::args().skip(1).collect();if a.len()<5{return Err("usage: <input> <output> <plan JSON> <full|none|knife|variant1479> <seek comma list or -> [no-end]".into())}
 let input=Path::new(&a[0]).canonicalize().map_err(|e|e.to_string())?;let q=input.parent().ok_or("input has no parent")?;let tmp=std::env::temp_dir().canonicalize().map_err(|e|e.to_string())?;
 if !q.starts_with(&tmp)||!q.file_name().unwrap_or_default().to_string_lossy().starts_with("fraglight-r11-rewrite-")||input.extension().and_then(|v|v.to_str())!=Some("dem"){return Err("use the guarded disposable demo folder only".into())}
 let output=PathBuf::from(&a[1]);let outq=output.parent().ok_or("output has no parent")?.canonicalize().map_err(|e|e.to_string())?;if outq!=q||output.exists()||output.extension().and_then(|v|v.to_str())!=Some("dem"){return Err("output must be new disposable .dem in the same folder".into())}
 let plan_path=Path::new(&a[2]).canonicalize().map_err(|e|e.to_string())?;if plan_path.parent()!=Some(q){return Err("plan must be inside the test folder".into())}
 let mut r:Repro=serde_json::from_slice(&fs::read(plan_path).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
 let plan=match a[3].as_str(){"full"=>Some(r.plan),"none"=>None,"knife"=>{r.plan.weapons.clear();r.plan.gloves=None;Some(r.plan)},"variant1479"=>{if let Some(k)=r.plan.knife.as_mut(){if let Some(f)=k.finish.as_mut(){f.paint=1479;}}Some(r.plan)},_=>return Err("unknown mode".into())};
 let seeks=if a[4]=="-"{Vec::new()}else{a[4].split(',').map(|x|x.parse::<u32>().map_err(|_|"invalid seek".to_string())).collect::<Result<Vec<_>,_>>()?};
 let result=skins::rewrite_demo(input.to_string_lossy().into_owned(),output.to_string_lossy().into_owned(),skins::Rewrite{steamid:r.steamid,ranges:r.ranges,plan,no_end:a.get(5).is_some_and(|x|x=="no-end"),seeks,right_hand:false})?;
 println!("rewrite complete: changed={}, output_bytes={}",result.changed,fs::metadata(&output).map_err(|e|e.to_string())?.len());Ok(())
}
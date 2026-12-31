"""Prepare private R10 release stage from an accepted native compile and previously
packaged local resource inventory. Never writes R9, downloads nothing, never runs
recording tools. Use only after release lead accepts the native Windows build.
"""
from pathlib import Path
import argparse, hashlib, os, shutil, stat, json, subprocess, re
from build_portable_v3 import ROOT, PROJECT, RELEASES, safe_name, plain, file_hash

BASE=Path(r'C:\Users\000\Documents\ChatGPT\FragLight Custom\Standalone Basket R9')
R9_MANIFEST=Path(r'C:\Users\000\Documents\ChatGPT\FragLight Portable Builder\R9-final\manifest.txt')
RESOURCE_DIRS=('csgo','licenses','parser','pixel','pov','sky','ue')
R9_EXE='FragLight Custom Basket 0.31.0-R9.exe'
AUDIO_DIRS=('pixel/sounds/','pixel/preview/')
MUSIC_EXT={'.mp3','.flac','.ogg','.m4a','.aac','.mid','.midi','.opus','.aiff'}

def sha(path):
    with path.open('rb') as f: return file_hash(f)

def old_catalog():
    lines=R9_MANIFEST.read_text('utf-8-sig').splitlines()
    assert lines[0]=='FRAGLIGHT-PORTABLE-V3' and lines[1]=='version\t0.31.0-R9'
    count=int(lines[6].split('\t')[1]); rows={}
    for line in lines[7:]:
        digest,length,name=line.split('\t');rows[safe_name(name)]=(digest,int(length))
    assert len(rows)==count
    return rows

def approved_source_files():
    plain(BASE,True);catalog=old_catalog();plan={}
    for dirname in RESOURCE_DIRS:
        folder=BASE/dirname;plain(folder,True)
        for current,dirs,files in os.walk(folder,followlinks=False):
            parent=Path(current);plain(parent,True)
            for d in dirs: plain(parent/d,True)
            for f in files:
                src=parent/f;plain(src,False);rel=safe_name(src.relative_to(BASE).as_posix())
                assert rel in catalog, f'Not in audited R9 resource inventory: {rel}'
                expected=catalog[rel];actual=(sha(src),src.stat().st_size)
                assert actual==expected, f'R9 resource changed since known package: {rel}'
                # Local effect WAVs were in R9. Do not copy optional downloaded
                # music, videos, playlists, user caches or broad profile folders.
                assert src.suffix.lower() not in MUSIC_EXT, f'Music-like extension: {rel}'
                if src.suffix.lower()=='.wav': assert rel.startswith(AUDIO_DIRS),rel
                if rel.startswith('parser/scripts/'):
                    continue
                plan[rel]=src
    for n in ('LICENSE.txt',):
        src=BASE/n;plain(src,False);assert (sha(src),src.stat().st_size)==catalog[n];plan[n]=src
    script_dir=PROJECT/'scripts';plain(script_dir,True)
    fresh={p.name for p in script_dir.glob('*.cjs') if p.name!='bundle-parser.cjs'}
    prior={Path(n).name for n in catalog if n.startswith('parser/scripts/')}
    assert fresh==prior,(fresh-prior,prior-fresh)
    for n in sorted(fresh):
        src=script_dir/n;plain(src,False);plan['parser/scripts/'+n]=src
    return plan

def prepare(native:Path,stage_name="stage-r10"):
    native=native.resolve(strict=True);plain(native,False)
    assert native.suffix.lower()=='.exe' and native.stat().st_size>1048576
    with native.open('rb') as f: assert f.read(2)==b'MZ','Not Windows PE'
    assert re.fullmatch(r"[a-zA-Z0-9._-]+",stage_name) and stage_name not in (".","..")
    release=RELEASES['R10'];stage=ROOT/stage_name
    assert not stage.exists(),f'Stage already exists; preserve it and create a fresh package under a distinct stage name.'
    plan=approved_source_files()
    plan[release.app]=native
    stage.mkdir(exist_ok=False)
    for rel,src in sorted(plan.items()):
        dst=stage/safe_name(rel);dst.parent.mkdir(parents=True,exist_ok=True)
        original=sha(src);length=src.stat().st_size;shutil.copy2(src,dst)
        assert (sha(dst),dst.stat().st_size)==(original,length) and src.stat().st_size==length,rel
    readme='''FragLight Custom 0.32.0-R10 (private local release)\n\nOne portable EXE is delivered; do not move the inner executable out of its\nverified extracted package. Node and JavaScript/native parser dependencies\nare included. The initial local extraction uses standard Windows .NET\nFramework and %LOCALAPPDATA%\\FragLightPortable. No optional music or user\nprofile/cache files are added. Existing R9 recording/preview support resources\nare retained under their original directories and notices. Normal recording\nfeatures still require the appropriate separately installed game/recording\ncomponents. The wrapper does not download these or bypass protections.\n'''
    (stage/'README-CUSTOM-RU.txt').write_text(readme,encoding='utf-8',newline='\n')
    # Verify parser schema and exact Node/native dependencies locally without
    # any network. The app resolver expects the established R9 parser schema.
    runtime=stage/'parser';node=runtime/'node.exe'
    assert (runtime/'fraglight-parser-r9').read_text('utf-8-sig').strip()=='FragLight parser schema R9'
    env=os.environ.copy();env['PATH']=str(Path(env['WINDIR'])/'System32')+';'+env['WINDIR'];env.pop('NODE_PATH',None);env.pop('NODE_OPTIONS',None)
    ver=subprocess.check_output([str(node),'--version'],cwd=ROOT,env=env,text=True,timeout=20).strip()
    assert ver=='v24.22.1',ver
    addon=runtime/'node_modules'/'@laihoe'/'demoparser2'
    js='const x=require(process.argv[1]); if(typeof x.parseEvent!=="function" && typeof x.parseTicks!=="function") throw new Error("Native demo addon invalid"); console.log(JSON.stringify(Object.keys(x).sort()));'
    keys=subprocess.check_output([str(node),'-e',js,str(addon)],cwd=ROOT,env=env,text=True,timeout=30).strip()
    print('Bundled Node',ver,'exports',keys)
    print('Stage:',stage,'files:',len(plan)+1,'native SHA256:',sha(native))

if __name__=='__main__':
    p=argparse.ArgumentParser();p.add_argument('native',type=Path,nargs='?');p.add_argument('--inventory-only',action='store_true');p.add_argument('--stage-name',default='stage-r10');a=p.parse_args()
    if a.inventory_only:
        plan=approved_source_files();print('Verified R9 resource inventory + current scripts:',len(plan),'files; total',sum(p.stat().st_size for p in plan.values()),'bytes')
    else:
        if a.native is None:p.error('Accepted native executable required')
        prepare(a.native,a.stage_name)

"""Prepare R13 release stage from an accepted native compile and previously
packaged local resource inventory. Never writes the prior R12 inputs, downloads nothing, never runs
recording tools. Use only after release lead accepts the native Windows build.
"""
from pathlib import Path
import argparse, hashlib, os, shutil, stat, json, subprocess, re
from build_portable_v3 import ROOT, PROJECT, RELEASES, safe_name, plain, file_hash

# Current consolidated project; prior R12 stage/manifest remain immutable.
# Callers can explicitly pass the approved extracted stage and exact manifest.
PREVIOUS=PROJECT/"packaging/r12"
DEFAULT_STAGE=PREVIOUS/"stage-r12"
DEFAULT_MANIFEST=PREVIOUS/"release-r12-reshade/manifest.txt"
APPROVED_MANIFEST_SHA="59164a466a06afb1bcce121d35c87a623688212e08c37291819dffc6dc6b6a9f"
RESOURCE_DIRS=('csgo','licenses','parser','pixel','pov','sky','ue')
AUDIO_DIRS=('pixel/sounds/','pixel/preview/')
MUSIC_EXT={'.mp3','.flac','.ogg','.m4a','.aac','.mid','.midi','.opus','.aiff'}

def sha(path):
    with path.open('rb') as f: return file_hash(f)

def old_catalog(manifest:Path):
    plain(manifest,False)
    assert sha(manifest)==APPROVED_MANIFEST_SHA, "Unrecognized R12 release manifest."
    lines=manifest.read_text('utf-8-sig').splitlines()
    assert lines[0]=='FRAGLIGHT-PORTABLE-V3' and lines[1]=='version\t0.32.2-R12'
    count=int(lines[6].split('\t')[1]); rows={}
    for line in lines[7:]:
        digest,length,name=line.split('\t');rows[safe_name(name)]=(digest,int(length))
    assert len(rows)==count
    return rows

def approved_source_files(base:Path=DEFAULT_STAGE, manifest:Path=DEFAULT_MANIFEST):
    plain(base,True);base=base.resolve(strict=True);catalog=old_catalog(manifest);plan={}
    for dirname in RESOURCE_DIRS:
        folder=base/dirname;plain(folder,True)
        for current,dirs,files in os.walk(folder,followlinks=False):
            parent=Path(current);plain(parent,True)
            for d in dirs: plain(parent/d,True)
            for f in files:
                src=parent/f;plain(src,False);rel=safe_name(src.relative_to(base).as_posix())
                assert rel in catalog, f'Not in audited R12 resource inventory: {rel}'
                expected=catalog[rel];actual=(sha(src),src.stat().st_size)
                assert actual==expected, f'R12 resource changed since accepted package: {rel}'
                # Local effect WAVs were in R9. Do not copy optional downloaded
                # music, videos, playlists, user caches or broad profile folders.
                assert src.suffix.lower() not in MUSIC_EXT, f'Music-like extension: {rel}'
                if src.suffix.lower()=='.wav': assert rel.startswith(AUDIO_DIRS),rel
                plan[rel]=src
    for n in ('LICENSE.txt',):
        src=base/n;plain(src,False);assert (sha(src),src.stat().st_size)==catalog[n];plan[n]=src
    wanted={name for name in catalog if name.split('/')[0] in RESOURCE_DIRS}|{'LICENSE.txt'}
    assert set(plan)==wanted, (wanted-set(plan),set(plan)-wanted)
    # All font notices are already in the immutable approved R12 inventory.
    for n in ('LICENSE-Inter-OFL.txt','LICENSE-JetBrainsMono-OFL.txt','LICENSE-Unbounded-OFL.txt'):
        notice=PROJECT/'fonts'/n;plain(notice,False)
        assert notice.read_text('utf-8-sig')==plan['licenses/'+n].read_text('utf-8-sig'), f'R13 font notice text changed: {n}'
    script_dir=PROJECT/'scripts';plain(script_dir,True)
    fresh={p.name for p in script_dir.glob('*.cjs') if p.name!='bundle-parser.cjs'}
    prior={Path(n).name for n in catalog if n.startswith('parser/scripts/')}
    assert fresh==prior,(fresh-prior,prior-fresh)
    for n in sorted(fresh):
        src=script_dir/n;plain(src,False)
        prior_src=plan['parser/scripts/'+n]
        assert src.read_text('utf-8-sig')==prior_src.read_text('utf-8-sig'), f'Unexpected parser change since accepted R12: {n}'
    # The licensed Cinema shader source is already embedded in native; the
    # portable archive must additionally carry these exact three text notices.
    cinema=PROJECT/'core/src/rec/cinema_sweetfx';plain(cinema,True)
    notices={
        'LICENSE-SweetFX-MIT.txt':'9b2e0b3ff53493f211e39390947716cd16ee559303dac0713ad4b12228dbce51',
        'LICENSE-ReShade-CC0.txt':'a2010f343487d3f7618affe54f789f5487602331c0a8d03f49e9a7c547cf0499',
        'NOTICE.txt':'4bd9cf3fd6b78b27a5eca7f5f2a56e5e49b3927f3452d709675b57d48d0c16c0',
    }
    for n,want in notices.items():
        src=cinema/n;plain(src,False);assert sha(src)==want,n
        target='licenses/'+n;assert target not in plan;plan[target]=src
    assert len(plan)==208
    return plan

def prepare(native:Path,stage_name="stage-r13",previous_stage:Path=DEFAULT_STAGE,previous_manifest:Path=DEFAULT_MANIFEST):
    native=native.resolve(strict=True);plain(native,False)
    assert native.suffix.lower()=='.exe' and native.stat().st_size>1048576
    with native.open('rb') as f: assert f.read(2)==b'MZ','Not Windows PE'
    assert re.fullmatch(r"[a-zA-Z0-9._-]+",stage_name) and stage_name not in (".","..")
    release=RELEASES['R13'];stage=ROOT/stage_name
    assert not stage.exists(),f'Stage already exists; preserve it and create a fresh package under a distinct stage name.'
    plan=approved_source_files(previous_stage,previous_manifest)
    plan[release.app]=native
    stage.mkdir(exist_ok=False)
    for rel,src in sorted(plan.items()):
        dst=stage/safe_name(rel);dst.parent.mkdir(parents=True,exist_ok=True)
        original=sha(src);length=src.stat().st_size;shutil.copy2(src,dst)
        assert (sha(dst),dst.stat().st_size)==(original,length) and src.stat().st_size==length,rel
    readme='''FragLight Custom 0.32.3-R13 (approved portable release)\n\nOne portable EXE is delivered; do not move the inner executable out of its\nverified extracted package. Node and JavaScript/native parser dependencies\nare included. The initial local extraction uses standard Windows .NET\nFramework and %LOCALAPPDATA%\\FragLightPortable. No optional music or user\nprofile/cache files are added. Existing accepted recording/preview support resources\nare retained under their original directories and notices, including OFL\nnotices for Inter, JetBrains Mono and Unbounded, and the complete SweetFX MIT\n/ReShade CC0 Cinema notices. Cinema shader source is embedded in the native app.\nNormal recording\nfeatures still require the appropriate separately installed game/recording\ncomponents. The wrapper does not download these or bypass protections.\n\nUpdates: the app checks only the configured owner GitHub release channel.\nThe explicit Update button verifies its release digest and requests the local\nwrapper handoff; the trusted wrapper replaces only its originating EXE after\na clean exit, retaining the previous-version backup. Reopen the updated EXE\nwhen notified. For private release access use the user's authenticated GitHub\nCLI if needed. A direct native build without the verified wrapper can save\nthe validated update to Downloads instead.\n'''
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
    p=argparse.ArgumentParser();p.add_argument('native',type=Path,nargs='?');p.add_argument('--inventory-only',action='store_true');p.add_argument('--stage-name',default='stage-r13');p.add_argument('--previous-stage',type=Path,default=DEFAULT_STAGE);p.add_argument('--previous-manifest',type=Path,default=DEFAULT_MANIFEST);a=p.parse_args()
    if a.inventory_only:
        plan=approved_source_files(a.previous_stage,a.previous_manifest);print('Verified exact R12 resource inventory + equivalent R13 scripts and Cinema notices:',len(plan),'files; total',sum(p.stat().st_size for p in plan.values()),'bytes')
    else:
        if a.native is None:p.error('Accepted native executable required')
        prepare(a.native,a.stage_name,a.previous_stage,a.previous_manifest)

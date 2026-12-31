"""Verify the R13 single launcher from an otherwise empty directory. Tests only
local integrity and parser loading with a synthetic invalid demo (no game/UI,
recording, online services or user profile reads/writes)."""
from pathlib import Path
import hashlib, json, os, shutil, subprocess, sys, tempfile, time
from build_portable_v3 import ROOT,safe_name,plain,file_hash

def digest(p):
    with p.open('rb') as f:return file_hash(f)

def check_tree(root,records):
    seen=set()
    plain(root,True)
    for folder,dirs,files in os.walk(root,followlinks=False):
        parent=Path(folder);plain(parent,True)
        for d in dirs:plain(parent/d,True)
        for name in files:
            p=parent/name;plain(p,False);rel=safe_name(p.relative_to(root).as_posix())
            assert rel in records and rel not in seen,rel
            seen.add(rel);h,n=records[rel];assert p.stat().st_size==n and digest(p)==h,rel
    assert seen==set(records)

def cache_path(manifest):
    lines=manifest.read_text('utf-8-sig').splitlines()
    assert lines[0]=='FRAGLIGHT-PORTABLE-V3'
    metadata=dict(x.split('\t',1) for x in lines[1:7]);records={}
    for line in lines[7:]:
        sha,length,name=line.split('\t');records[safe_name(name)]=(sha,int(length))
    assert len(records)==int(metadata['files']) and metadata['version']=='0.32.3-R13'
    return metadata,records

def run(package:Path, integrity_only=False):
    package=package.resolve(strict=True);plain(package,False)
    meta,records=cache_path(package.parent/'manifest.txt')
    expected=Path(os.environ['LOCALAPPDATA'])/'FragLightPortable'/(meta['version']+'-'+meta['archiveSha256'])
    smoke=Path(tempfile.mkdtemp(prefix='r13-smoke-',dir=ROOT));launch=smoke/'one-file-only';launch.mkdir()
    executable=launch/package.name;shutil.copy2(package,executable)
    env=os.environ.copy();env['PATH']=str(Path(env['WINDIR'])/'System32')+';'+env['WINDIR']
    env.pop('NODE_PATH',None);env.pop('NODE_OPTIONS',None);env['CLIPFORGE_DATA']=str(smoke/'isolated-data')
    def call(args,timeout=180):
        return subprocess.run([str(executable),*args],cwd=launch,env=env,capture_output=True,text=True,timeout=timeout,creationflags=subprocess.CREATE_NO_WINDOW)
    r=call(['--extract-only']);assert r.returncode==0,(r.returncode,r.stdout,r.stderr)
    if r.stdout.strip():assert Path(r.stdout.strip()).resolve()==expected.resolve(),r.stdout
    check_tree(expected,records)
    native=expected/meta['app'];parser=expected/'parser';node=parser/'node.exe'
    ver=None;keys=[];synthetic_rejected=False
    if not integrity_only:
        ver=subprocess.check_output([str(node),'--version'],cwd=launch,env=env,text=True,timeout=20,creationflags=subprocess.CREATE_NO_WINDOW).strip()
        assert ver=='v24.22.1',ver
        js='const x=require(process.argv[1]); if(typeof x.parseEvent!=="function" && typeof x.parseTicks!=="function") throw new Error("Native demo addon invalid"); console.log(JSON.stringify(Object.keys(x).sort()));'
        keys=json.loads(subprocess.check_output([str(node),'-e',js,str(parser/'node_modules'/'@laihoe'/'demoparser2')],cwd=launch,env=env,text=True,timeout=30,creationflags=subprocess.CREATE_NO_WINDOW))
        # Native diagnostic first resolves both bundled parsers, then rejects this
        # deliberately invalid synthetic .dem. The input is never a real local demo.
        fake=smoke/'synthetic invalid input.dem';fake.write_bytes(b'Not a Counter-Strike demo; synthetic offline acceptance.\n');before=digest(fake)
        report=smoke/'synthetic result.json';r=call(['--check-demo',str(fake),str(report)])
        assert r.returncode==1 and report.is_file(),(r.returncode,r.stdout,r.stderr)
        result=json.loads(report.read_text('utf-8-sig'));err=result.get('error','')
        assert result.get('ok') is False and err and not any(w in err.lower() for w in ['parser is missing','parser missing','couldn\'t start node','cannot find module','node.exe is missing']),result
        assert digest(fake)==before
        synthetic_rejected=True
    stamps={p:p.stat().st_mtime_ns for p in (native,node)}
    r=call(['--extract-only']);assert r.returncode==0,(r.returncode,r.stderr)
    assert all(p.stat().st_mtime_ns==stamp for p,stamp in stamps.items()),'Cache unexpectedly overwritten'
    check_tree(expected,records)
    assert list(launch.iterdir())==[executable]
    evidence={'version':meta['version'],'wrapperSha256':digest(executable),'nativeSha256':digest(native),'wrapperBytes':executable.stat().st_size,'manifestFiles':len(records),'verifiedCache':str(expected),'node':ver,'nativeAddonExports':keys,'syntheticDemoRejected':synthetic_rejected,'packageIntegrityOnly':integrity_only,'nativeDiagnosticRun':not integrity_only,'cacheReusedUnmodified':True,'launchDirectoryOnlyExe':True,'noSystemNodeOnPath':True}
    out=smoke/'verified.json';out.write_text(json.dumps(evidence,indent=2,ensure_ascii=False),encoding='utf-8')
    print(json.dumps(evidence,ensure_ascii=False,indent=2));print('Evidence:',out)
    return out

if __name__=='__main__':
    import argparse
    p=argparse.ArgumentParser();p.add_argument('package',type=Path);p.add_argument('--integrity-only',action='store_true');a=p.parse_args();run(a.package,a.integrity_only)

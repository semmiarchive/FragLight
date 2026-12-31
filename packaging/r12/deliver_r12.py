"""Final handoff only after release lead + isolated GUI/packaging acceptance.
Create exactly one new-version EXE, never replace a previously existing file."""
from pathlib import Path
import hashlib, json, shutil, sys, os
from build_portable_v3 import plain,file_hash,ROOT

def digest(p):
    with p.open('rb') as f:return file_hash(f)

def deliver(package:Path,evidence:Path,desktop:Path):
    package=package.resolve(strict=True);plain(package,False)
    metadata=json.loads(evidence.read_text('utf-8-sig'))
    assert metadata['version']=='0.32.2-R12' and metadata['launchDirectoryOnlyExe'] and metadata['cacheReusedUnmodified'] and (metadata.get('syntheticDemoRejected') or metadata.get('packageIntegrityOnly'))
    assert package.name=='FragLight Custom ReShade 0.32.2-R12.exe'
    sha=digest(package);assert sha==metadata['wrapperSha256'] and package.stat().st_size==metadata['wrapperBytes']
    desktop=desktop.resolve(strict=True);plain(desktop,True);target=desktop/package.name
    if target.exists():
        plain(target,False)
        if target.stat().st_size==package.stat().st_size and digest(target)==sha:
            print('Previously copied identical approved release:',target);return
        raise FileExistsError('Refusing to overwrite existing Desktop R12 release: '+str(target))
    created=False
    try:
        with target.open('xb') as out,package.open('rb') as src:
            created=True;shutil.copyfileobj(src,out,1024*1024);out.flush();os.fsync(out.fileno())
        assert target.stat().st_size==package.stat().st_size and digest(target)==sha
    except Exception:
        # Only the single new file created by this invocation may be removed.
        if created and target.is_file() and not target.is_symlink():target.unlink()
        raise
    print('Desktop:',target);print('Bytes:',target.stat().st_size);print('SHA256:',sha)

if __name__=='__main__':deliver(*[Path(s) for s in sys.argv[1:4]])

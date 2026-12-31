#!/usr/bin/env python3
"""Build a conventional single-file portable launcher from a read-only stage."""
import argparse
import hashlib
import json
from dataclasses import dataclass, replace
import os
from pathlib import Path
import re
import stat
import subprocess
import zipfile

ROOT = Path(__file__).resolve().parent
PROJECT = ROOT.parents[1]
C_SC = Path(os.environ["WINDIR"]) / r"Microsoft.NET\Framework64\v4.0.30319\csc.exe"
LIC = ROOT / "licenses"

@dataclass(frozen=True)
class Release:
    stage: Path
    app: str
    version: str
    assembly_version: str
    product_name: str
    supports_cache_check: bool
    supports_archive_bulk_check: bool
    fixture: bool = False

RELEASES = {
    "R13": Release(ROOT / "stage-r13", "FragLight Custom 0.32.3-R13.exe", "0.32.3-R13",
                    "0.32.3.13", "FragLight Custom ReShade", True, True),
}
FIXTURE = Release(ROOT / "fixture-stage-v3", "FixtureV3.exe", "fixture-0.3",
                  "0.0.0.3", "FragLight Portable Fixture", True, True, True)

def plain(path: Path, folder: bool) -> None:
    st = path.lstat()
    if path.is_symlink() or st.st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT:
        raise ValueError(f"Refusing link/reparse point: {path}")
    if folder and not stat.S_ISDIR(st.st_mode):
        raise ValueError(f"Not a directory: {path}")
    if not folder and not stat.S_ISREG(st.st_mode):
        raise ValueError(f"Not a regular file: {path}")

def safe_name(name: str) -> str:
    if name.startswith("/") or "\\" in name or len(name) > 200:
        raise ValueError(f"Unsafe name: {name}")
    for part in name.split("/"):
        if (not part or part in (".", "..") or len(part) > 150 or part.endswith((".", " "))
            or any(ord(c) < 32 or c in '<>:"|?*' for c in part)
            or re.fullmatch(r"CON|PRN|AUX|NUL|COM[1-9¹²³]|LPT[1-9¹²³]|CONIN\$|CONOUT\$", part.split(".")[0].rstrip().upper())):
            raise ValueError(f"Unsafe package path {name}")
    return name

def inventory(release: Release):
    stage, fixture = release.stage, release.fixture
    plain(stage, True)
    stage = stage.resolve(strict=True)
    data = {}
    seen = set()
    allowed_dirs = {"csgo","parser","pixel","pov","sky","ue","licenses"}
    allowed_files = {release.app, "LICENSE.txt", "README-CUSTOM-RU.txt", "THIRD-PARTY-NOTICES.txt", "NOTICE.txt"}
    for folder, dirs, filenames in os.walk(stage, followlinks=False):
        parent = Path(folder)
        plain(parent, True)
        if not fixture and parent == stage:
            unexpected = set(dirs) - allowed_dirs
            unknown = set(filenames) - allowed_files
            if unexpected or unknown:
                raise ValueError(f"Unexpected top-level stage entries: {unexpected | unknown}")
        for d in dirs:
            plain(parent / d, True)
        for f in filenames:
            p = parent / f
            plain(p, False)
            name = safe_name(p.relative_to(stage).as_posix())
            if name.casefold() in seen:
                raise ValueError(f"Case-insensitive duplicate: {name}")
            seen.add(name.casefold())
            # No file formats outside the existing resource stage are added.
            data[name] = p
    if not fixture:
        # Official license documents only, matching the versions in stage.
        expected = ["NODE-v24.22.1-LICENSE.txt", "DEMOPARSER-v0.42.0-LICENSE.txt",
                    "DEMOPARSER-v0.42.2-LICENSE.txt"]
        for name in expected:
            source = LIC / name
            plain(source, False)
            target = "licenses/" + name
            # R3.1 stage already has the exact notice; verify it and retain a
            # single copy at the original path.
            if target not in data or data[target].read_bytes() != source.read_bytes():
                raise ValueError(f"Missing/mismatching exact stage license: {target}")
        notice = (
            "FRAGLIGHT CUSTOM RESHADE\n"
            f"Version: {release.version}\n\n"
            "This executable wraps the existing local FragLight stage in a standard ZIP.\n"
            "On launch it verifies SHA-256 digests and extracts the packaged app/resources to\n"
            "%LOCALAPPDATA%\\FragLightPortable\\<version>-<archive SHA-256>.\n"
            "The launcher itself makes no network requests, registry changes, administrator\n"
            "requests, or autostart changes. On an explicit Update in the app, the local\n"
            "verified handoff can replace only this original portable EXE and retain a backup.\n"
            "It uses Windows .NET Framework and does not auto-run the downloaded EXE.\n"
            "If a cached file is changed, the launcher refuses to run it. Rename the reported\n"
            "cache folder and run again; the old folder is never overwritten or deleted.\n"
            "Application settings remain in the application's ordinary data directory.\n\n"
            "Diagnostic options (no application UI):\n"
            "  --extract-only\n"
            "  --check-demo <original .dem> <new report.json>\n"
            + ("  --check-demo-cache <A.dem> <B.dem> <new report.json>\n" if release.supports_cache_check else "")
            + ("  --check-archive-bulk <A.dem> <B.dem> <new report.json>\n" if release.supports_archive_bulk_check else "")
            + "\nOriginal app license: LICENSE.txt (MIT). Other supplied resource notices remain\n"
            "at their existing locations, including csgo/LICENSE and pov/LICENSE-HLAE.txt.\n"
            "Exact third-party notices bundled in licenses/:\n"
            "  Node.js 24.22.1: https://github.com/nodejs/node/blob/v24.22.1/LICENSE\n"
            "  @laihoe/demoparser2 0.42.0: https://github.com/LaihoE/demoparser/blob/v0.42.0/LICENSE\n"
            "  @laihoe/demoparser2-win32-x64-msvc 0.42.2: https://github.com/LaihoE/demoparser/blob/v0.42.2/LICENSE\n"
            "  Inter, JetBrains Mono and Unbounded: full SIL Open Font License notices in licenses/.\n"
            "  Cinema: SweetFX MIT and ReShade header CC0-1.0; exact notices in licenses/ (including NOTICE.txt).\n"
            "No full game installation, additional HLAE installation, or newly downloaded runtime is included.\n"
            "Previously approved local recording/preview support resources remain in this approved bundle.\n"
            "The packaged app retains its original functionality and may require the user's\n"
            "existing recording dependencies. The archive hashes verify package integrity, not a\n"
            "publisher signature. This build is unsigned.\n"
        ).encode("utf-8")
        data["PORTABLE-README.txt"] = notice
    return data

def build(release: Release, out_dir: Path):
    app, version, fixture = release.app, release.version, release.fixture
    # All generated files must remain strictly in this builder workspace.
    out_dir = out_dir.resolve()
    out_dir.relative_to(ROOT)
    out_dir.mkdir(exist_ok=False)
    files = inventory(release)
    if app not in files:
        raise FileNotFoundError(f"Verified application missing from stage: {app}")
    rows = []
    zip_path = out_dir / "payload.zip"
    with zipfile.ZipFile(zip_path, "x", compression=zipfile.ZIP_DEFLATED, compresslevel=6,
                         allowZip64=True) as z:
        for name, source in sorted(files.items(), key=lambda p:p[0].casefold()):
            info = zipfile.ZipInfo(safe_name(name), date_time=(2020,1,1,0,0,0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.create_system = 3
            info.external_attr = (stat.S_IFREG | 0o644) << 16
            digest = hashlib.sha256()
            length = 0
            with z.open(info, "w") as dst:
                if isinstance(source, bytes):
                    dst.write(source);digest.update(source);length = len(source)
                else:
                    plain(source, False)
                    before = source.stat()
                    with source.open("rb") as src:
                        while chunk := src.read(1024*1024):
                            dst.write(chunk);digest.update(chunk);length += len(chunk)
                    after = source.stat()
                    if (before.st_size != length or after.st_size != length or
                        before.st_mtime_ns != after.st_mtime_ns):
                        raise RuntimeError(f"Source changed while packaging: {source}")
            rows.append(f"{digest.hexdigest()}\t{length}\t{name}")
    with zip_path.open("rb") as f:
        archive_sha = hashlib.file_digest(f, "sha256").hexdigest() if hasattr(hashlib, "file_digest") else file_hash(f)
    manifest_path = out_dir / "manifest.txt"
    manifest_path.write_text("\n".join(["FRAGLIGHT-PORTABLE-V3", f"version\t{version}",
        f"app\t{app}", f"archiveSha256\t{archive_sha}",
        f"cacheCheck\t{int(release.supports_cache_check)}",
        f"archiveBulkCheck\t{int(release.supports_archive_bulk_check)}", f"files\t{len(rows)}"] + rows) + "\n",
        encoding="utf-8", newline="\n")
    output = out_dir / ("Fixture Portable V3.exe" if fixture else f"{release.product_name} {version}.exe")
    # Keep wrapper metadata versioned with the selected release.
    assembly_info = out_dir / "AssemblyInfo.cs"
    metadata = {
        "AssemblyTitle": release.product_name,
        "AssemblyProduct": release.product_name,
        "AssemblyDescription": f"Local portable wrapper for {app}",
        "AssemblyVersion": release.assembly_version,
        "AssemblyFileVersion": release.assembly_version,
        "AssemblyInformationalVersion": version,
    }
    assembly_info.write_text("using System.Reflection;\n" + "\n".join(
        f"[assembly: {name}({json.dumps(value)})]" for name, value in metadata.items()
    ) + "\n", encoding="utf-8", newline="\n")
    win_manifest = out_dir / "launcher.manifest"
    old_manifest = (ROOT / "launcher.manifest").read_text(encoding="utf-8")
    win_manifest.write_text(old_manifest.replace('version="1.0.0.0" name="FragLightPortableLauncher"',
        f'version="{release.assembly_version}" name="FragLightPortableLauncher"'),
        encoding="utf-8", newline="\n")
    fw = C_SC.parent
    args = [str(C_SC), "/nologo", "/target:winexe", "/platform:x64", "/optimize+",
            f"/win32manifest:{win_manifest}",
            f"/reference:{fw / 'System.IO.Compression.dll'}",
            f"/reference:{fw / 'System.IO.Compression.FileSystem.dll'}",
            f"/reference:{fw / 'System.Windows.Forms.dll'}",
            f"/out:{output}",
            f"/resource:{zip_path},FragLight.Payload.zip",
            f"/resource:{manifest_path},FragLight.Manifest.txt", str(ROOT / "LauncherV3.cs"), str(ROOT / "UpdateHandoff.cs"), str(assembly_info)]
    if not fixture:
        icon = PROJECT / "assets" / "icon.ico"
        plain(icon, False)
        args.insert(1, f"/win32icon:{icon}")
    subprocess.run(args, check=True, cwd=ROOT)
    print(f"Output: {output}")
    print(f"Packaged files: {len(rows)}, archive SHA-256: {archive_sha}")
    print(f"EXE size: {output.stat().st_size} bytes")
    return output

def file_hash(stream) -> str:
    h = hashlib.sha256()
    while chunk := stream.read(1024*1024): h.update(chunk)
    return h.hexdigest()

if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--fixture", action="store_true")
    p.add_argument("--release", choices=sorted(RELEASES), default="R13")
    p.add_argument("--stage-name", default="stage-r13", help="New immutable R13 stage folder basename")
    p.add_argument("out_name")
    args = p.parse_args()
    if not re.fullmatch(r"[a-zA-Z0-9._-]+", args.out_name) or args.out_name in (".",".."):
        raise ValueError("Invalid builder output folder")
    if not re.fullmatch(r"[a-zA-Z0-9._-]+", args.stage_name) or args.stage_name in (".",".."):
        raise ValueError("Invalid stage folder")
    release = FIXTURE if args.fixture else replace(RELEASES[args.release], stage=ROOT/args.stage_name)
    build(release, ROOT / args.out_name)

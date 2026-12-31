// Demo parsing scripts (scripts/*.cjs) on Node + @laihoe/demoparser2.
// Use one resolver for the Demo tab, analysis, recording and 3D preview. A
// released executable must not silently run an incomplete checkout with system Node.
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParserInvocation {
    pub node: PathBuf,
    pub script: PathBuf,
}

fn dependencies_present(root: &Path) -> bool {
    let dir = root.join("node_modules").join("@laihoe");
    let js = dir.join("demoparser2");
    let native = dir.join("demoparser2-win32-x64-msvc");
    js.join("index.js").is_file() && js.join("package.json").is_file()
        && native.join("package.json").is_file()
        && native.join("demoparser2.win32-x64-msvc.node").is_file()
}

const PARSER_SCHEMA: &str = "FragLight parser schema R9";

fn script_set_present(dir: &Path, script: &str) -> bool {
    if !dir.join(script).is_file() { return false; }
    let camera_present=||std::fs::read_to_string(dir.join("thumbcam.cjs"))
        .is_ok_and(|s|s.contains("FRAGLIGHT_THUMB_CAMERA_R9"));
    if script=="thumbcam.cjs" { return camera_present(); }
    script!="parse.cjs" || (
        ["fixdemo.cjs", "demofix.cjs", "highlights.cjs", "defuse-spans.cjs"].iter().all(|name| dir.join(name).is_file())
            && camera_present()
            && std::fs::read_to_string(dir.join(script))
                .is_ok_and(|s| s.contains("FRAGLIGHT_ARCHIVE_READ_ONLY_R6") && s.contains("FRAGLIGHT_DEFUSE_SPANS_R7") && s.contains("FRAGLIGHT_FRAG_SCORE_R8"))
    )
}

fn bundled(dir: &Path, name: &str) -> Option<ParserInvocation> {
    let node = dir.join("node.exe");
    let scripts = dir.join("scripts");
    let script = scripts.join(name);
    let schema = std::fs::read_to_string(dir.join("fraglight-parser-r9"))
        .is_ok_and(|s| s.trim() == PARSER_SCHEMA);
    (schema && node.is_file() && script_set_present(&scripts, name) && dependencies_present(dir))
        .then_some(ParserInvocation { node, script })
}

fn resolve(exe_dir: Option<&Path>, source: &Path, script: &str, development: bool) -> Result<ParserInvocation, String> {
    // All entrypoints prefer a complete runtime alongside the application,
    // regardless of current working directory or a system Node installation.
    let adjacent = exe_dir.map(|dir| dir.join("parser"));
    if let Some(invoke) = adjacent.as_deref().and_then(|dir| bundled(dir, script)) {
        return Ok(invoke);
    }
    // A native developer build or a user who moved the exe out of its release
    // folder can still use the explicitly assembled runtime in this checkout.
    // Preserve all previously shipped fallback runtimes. R6 explicitly
    // requires the read-only parser support so an old script cannot repair
    // archived source files when the bulk operation is requested.
    let versioned_bundle = source.join("res").join("parser-r9");
    let source_bundle = source.join("res").join("parser");
    if let Some(invoke) = bundled(&versioned_bundle, script).or_else(|| bundled(&source_bundle, script)) {
        return Ok(invoke);
    }
    // Keep source editing convenient, but only for development builds whose
    // local npm dependencies actually exist (no incomplete runtime fallback).
    if development && dependencies_present(source) {
        let scripts = source.join("scripts");
        let path = scripts.join(script);
        if script_set_present(&scripts, script) {
            return Ok(ParserInvocation { node: PathBuf::from("node"), script: path });
        }
    }
    let location = adjacent.as_deref().unwrap_or(&source_bundle).display();
    Err(t!("Demo parser is missing or incomplete at {location}. Restore the parser folder next to FragLight.exe or use the complete portable version.", location).to_string())
}

fn source_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

pub fn invocation(script: &str) -> Result<ParserInvocation, String> {
    let executable = std::env::current_exe().ok();
    resolve(executable.as_deref().and_then(Path::parent), &source_root(), script, cfg!(debug_assertions))
}

pub fn run(script: &str, args: &[&str]) -> Result<String, String> {
    let invoke = invocation(script)?;
    let mut cmd = Command::new(&invoke.node);
    cmd.arg(&invoke.script).args(args);
    crate::util::no_window(&mut cmd);
    let out = cmd.output().map_err(|e| t!("Couldn't start node: {e}", e))?;
    if !out.status.success() {
        let detail = String::from_utf8_lossy(&out.stderr);
        return Err(format!("{} ({})\n{}", invoke.script.display(), out.status, detail.trim()));
    }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}

/// Node for our own auxiliary scripts outside scripts/ (bodycam/music).
/// The parser-specific entrypoints above require the complete runtime.
pub fn exe() -> Command {
    if let Ok(invoke) = invocation("parse.cjs") {
        return Command::new(invoke.node);
    }
    Command::new("node")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "fraglight-parser-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    fn file(root: &Path, path: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "fixture").unwrap();
    }
    fn deps(root: &Path) {
        for p in [
            "node_modules/@laihoe/demoparser2/index.js",
            "node_modules/@laihoe/demoparser2/package.json",
            "node_modules/@laihoe/demoparser2-win32-x64-msvc/package.json",
            "node_modules/@laihoe/demoparser2-win32-x64-msvc/demoparser2.win32-x64-msvc.node",
        ] { file(root, p); }
    }
    fn bundle(root: &Path) {
        deps(root);
        file(root, "node.exe");
        file(root, "scripts/parse.cjs");
        fs::write(root.join("scripts/parse.cjs"), "// FRAGLIGHT_ARCHIVE_READ_ONLY_R6 FRAGLIGHT_DEFUSE_SPANS_R7 FRAGLIGHT_FRAG_SCORE_R8").unwrap();
        file(root, "scripts/info.cjs");
        file(root, "scripts/fixdemo.cjs");
        file(root, "scripts/demofix.cjs");
        file(root, "scripts/highlights.cjs");
        file(root, "scripts/defuse-spans.cjs");
        fs::write(root.join("scripts/thumbcam.cjs"), "// FRAGLIGHT_THUMB_CAMERA_R9").unwrap();
        fs::write(root.join("fraglight-parser-r9"), PARSER_SCHEMA).unwrap();
    }

    #[test]
    fn parser_runtime_prefers_complete_adjacent_for_all_builds() {
        let f = Fixture::new();
        let exe = f.0.join("release");
        let source = f.0.join("source");
        bundle(&exe.join("parser"));
        bundle(&source.join("res/parser"));
        deps(&source);
        file(&source, "scripts/parse.cjs");
        for debug in [false, true] {
            for script in ["parse.cjs", "info.cjs"] {
                let found = resolve(Some(&exe), &source, script, debug).unwrap();
                assert_eq!(found.node, exe.join("parser/node.exe"));
                assert_eq!(found.script, exe.join("parser/scripts").join(script));
            }
        }
    }

    #[test]
    fn parser_runtime_uses_complete_source_bundle_if_moved() {
        let f = Fixture::new();
        let exe = f.0.join("release");
        let source = f.0.join("source");
        file(&exe, "parser/node.exe");
        file(&exe, "parser/scripts/parse.cjs"); // intentionally missing module
        bundle(&source.join("res/parser"));
        let found = resolve(Some(&exe), &source, "parse.cjs", false).unwrap();
        assert_eq!(found.node, source.join("res/parser/node.exe"));
    }

    #[test]
    fn parser_runtime_does_not_fall_back_to_incomplete_development_dependencies() {
        let f = Fixture::new();
        let exe = f.0.join("release");
        let source = f.0.join("source");
        file(&source, "scripts/parse.cjs");
        assert!(resolve(Some(&exe), &source, "parse.cjs", true).is_err());
        deps(&source);
        fs::write(source.join("scripts/parse.cjs"), "// FRAGLIGHT_ARCHIVE_READ_ONLY_R6 FRAGLIGHT_DEFUSE_SPANS_R7 FRAGLIGHT_FRAG_SCORE_R8").unwrap();
        for name in ["fixdemo.cjs", "demofix.cjs", "highlights.cjs", "defuse-spans.cjs"] {
            file(&source, &format!("scripts/{name}"));
        }
        fs::write(source.join("scripts/thumbcam.cjs"), "// FRAGLIGHT_THUMB_CAMERA_R9").unwrap();
        assert!(resolve(Some(&exe), &source, "parse.cjs", false).is_err());
        let found = resolve(Some(&exe), &source, "parse.cjs", true).unwrap();
        assert_eq!(found.node, PathBuf::from("node"));
    }
    #[test]
    fn parser_runtime_rejects_stale_and_non_read_only_bundle() {
        let f = Fixture::new();
        let exe = f.0.join("release");
        let source = f.0.join("source");
        bundle(&exe.join("parser"));
        fs::remove_file(exe.join("parser/fraglight-parser-r9")).unwrap();
        bundle(&source.join("res/parser-r9"));
        let found = resolve(Some(&exe), &source, "parse.cjs", false).unwrap();
        assert_eq!(found.node, source.join("res/parser-r9/node.exe"));
        fs::write(exe.join("parser/fraglight-parser-r9"), PARSER_SCHEMA).unwrap();
        fs::write(exe.join("parser/scripts/parse.cjs"), "// stale script without R6 read-only capability").unwrap();
        let found = resolve(Some(&exe), &source, "parse.cjs", false).unwrap();
        assert_eq!(found.node, source.join("res/parser-r9/node.exe"));
        fs::write(exe.join("parser/scripts/parse.cjs"), "// FRAGLIGHT_ARCHIVE_READ_ONLY_R6 FRAGLIGHT_DEFUSE_SPANS_R7").unwrap();
        let found = resolve(Some(&exe), &source, "parse.cjs", false).unwrap();
        assert_eq!(found.node, source.join("res/parser-r9/node.exe"));
        fs::write(exe.join("parser/scripts/parse.cjs"), "// FRAGLIGHT_ARCHIVE_READ_ONLY_R6 FRAGLIGHT_DEFUSE_SPANS_R7 FRAGLIGHT_FRAG_SCORE_R8").unwrap();
        fs::write(exe.join("parser/scripts/thumbcam.cjs"), "// unknown camera script").unwrap();
        let found = resolve(Some(&exe), &source, "parse.cjs", false).unwrap();
        assert_eq!(found.node, source.join("res/parser-r9/node.exe"));
        fs::write(exe.join("parser/scripts/thumbcam.cjs"), "// FRAGLIGHT_THUMB_CAMERA_R9").unwrap();
        fs::remove_file(exe.join("parser/scripts/highlights.cjs")).unwrap();
        let found = resolve(Some(&exe), &source, "parse.cjs", false).unwrap();
        assert_eq!(found.node, source.join("res/parser-r9/node.exe"));
    }

}

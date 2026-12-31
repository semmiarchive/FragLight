// Process-local parsed demo cache. Cache only successful immutable snapshots;
// the actual demo parser and its packaged runtime are unchanged.
use super::{Fixed, Parsed};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Condvar, Mutex, OnceLock,
    },
    time::SystemTime,
};

const MAX_DEMOS: usize = 12;
const MAX_PARALLEL_PARSERS: usize = 2;
const MAX_MODEL_BYTES: usize = 64 * 1024 * 1024;

/// Canonical source identity and metadata fingerprint. Canonicalizing resolves
/// aliases without conflating different paths merely because the names match.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DemoStamp {
    pub canonical: PathBuf,
    pub size: u64,
    pub modified: SystemTime,
    pub created: Option<SystemTime>,
}

pub fn source_stamp(path: &str) -> Option<DemoStamp> {
    let canonical = fs::canonicalize(path).ok()?;
    let metadata = fs::metadata(&canonical).ok()?;
    if !metadata.is_file() { return None; }
    Some(DemoStamp {
        canonical, size: metadata.len(), modified: metadata.modified().ok()?,
        created: metadata.created().ok(),
    })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ParseCacheStats {
    /// Real calls to the parse.cjs backend (including attempts which fail).
    pub parser_runs: u64,
    pub info_parser_runs: u64,
    pub cache_hits: u64,
    pub inflight_waits: u64,
    pub cached_entries: usize,
    /// Approximate heap footprint of retained parsed models; raw JSON isn't retained.
    pub estimated_bytes: usize,
    pub evictions: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Padding(u64, u64);
impl Padding {
    fn new(before: f64, after: f64) -> Self { Self(before.to_bits(), after.to_bits()) }
}

struct Entry {
    stamp: DemoStamp,
    padding: Padding,
    value: Arc<Parsed>,
    bytes: usize,
}

#[derive(Clone)]
enum Outcome {
    Ready(DemoStamp, Arc<Parsed>),
    Failed(String),
    Changed,
}

struct Flight {
    stamp: DemoStamp,
    padding: Padding,
    outcome: Mutex<Option<Outcome>>,
    done: Condvar,
    invalidated: AtomicBool,
}
impl Flight {
    fn new(stamp: DemoStamp, padding: Padding) -> Self {
        Self {
            stamp, padding, outcome: Mutex::new(None), done: Condvar::new(),
            invalidated: AtomicBool::new(false),
        }
    }

    fn wait(&self) -> Outcome {
        let v = self.outcome.lock().unwrap_or_else(|e| e.into_inner());
        let v = self.done.wait_while(v, |v| v.is_none()).unwrap_or_else(|e| e.into_inner());
        v.as_ref().expect("flight is finished").clone()
    }

    fn finish(&self, outcome: Outcome) {
        *self.outcome.lock().unwrap_or_else(|e| e.into_inner()) = Some(outcome);
        self.done.notify_all();
    }
}

#[derive(Default)]
struct State {
    // LRU: most recently opened model is at the back.
    entries: VecDeque<Entry>,
    bytes: usize,
    // At most one parser per canonical file, even if a different padding is
    // requested concurrently. A failed parse is shared only with current waiters.
    running: HashMap<PathBuf, Arc<Flight>>,
}
impl State {
    fn discard_stale(&mut self, current: &DemoStamp) {
        self.entries.retain(|e| e.stamp.canonical != current.canonical || e.stamp == *current);
        self.bytes = self.entries.iter().map(|e| e.bytes).sum();
    }

    fn lookup(&mut self, stamp: &DemoStamp, padding: Padding) -> Option<Arc<Parsed>> {
        self.discard_stale(stamp);
        let i = self.entries.iter().position(|e| e.stamp == *stamp && e.padding == padding)?;
        let item = self.entries.remove(i)?;
        let value = item.value.clone();
        self.entries.push_back(item);
        Some(value)
    }

    fn remove_path(&mut self, canonical: &Path) -> bool {
        let n = self.entries.len();
        self.entries.retain(|e| e.stamp.canonical != canonical);
        self.bytes = self.entries.iter().map(|e| e.bytes).sum();
        let mut removed = n != self.entries.len();
        if let Some(flight) = self.running.get(canonical) {
            flight.invalidated.store(true, Ordering::SeqCst);
            removed = true;
        }
        removed
    }
}

struct Cache {
    state: Mutex<State>,
    slots: Mutex<usize>,
    slot_ready: Condvar,
    max_entries: usize,
    max_bytes: usize,
    parser_runs: AtomicU64,
    info_parser_runs: AtomicU64,
    cache_hits: AtomicU64,
    inflight_waits: AtomicU64,
    evictions: AtomicU64,
}
impl Cache {
    fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            state: Mutex::new(State::default()), slots: Mutex::new(0), slot_ready: Condvar::new(),
            max_entries, max_bytes,
            parser_runs: AtomicU64::new(0), info_parser_runs: AtomicU64::new(0), cache_hits: AtomicU64::new(0),
            inflight_waits: AtomicU64::new(0), evictions: AtomicU64::new(0),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn permit(&self) -> ParsePermit<'_> {
        let n = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let mut n = self.slot_ready.wait_while(n, |n| *n >= MAX_PARALLEL_PARSERS)
            .unwrap_or_else(|e| e.into_inner());
        *n += 1;
        ParsePermit(self)
    }

    fn stats(&self) -> ParseCacheStats {
        let state = self.lock();
        ParseCacheStats {
            parser_runs: self.parser_runs.load(Ordering::Relaxed),
            info_parser_runs: self.info_parser_runs.load(Ordering::Relaxed),
            cache_hits: self.cache_hits.load(Ordering::Relaxed),
            inflight_waits: self.inflight_waits.load(Ordering::Relaxed),
            evictions: self.evictions.load(Ordering::Relaxed),
            cached_entries: state.entries.len(), estimated_bytes: state.bytes,
        }
    }

    fn put(&self, state: &mut State, stamp: DemoStamp, padding: Padding, value: Arc<Parsed>) {
        state.discard_stale(&stamp);
        let bytes = model_bytes(&value);
        if bytes > self.max_bytes || self.max_entries == 0 { return; }
        if let Some(i) = state.entries.iter().position(|e| e.stamp == stamp && e.padding == padding) {
            if let Some(old) = state.entries.remove(i) { state.bytes -= old.bytes; }
        }
        while state.entries.len() >= self.max_entries || state.bytes.saturating_add(bytes) > self.max_bytes {
            let Some(old) = state.entries.pop_front() else { break };
            state.bytes -= old.bytes;
            self.evictions.fetch_add(1, Ordering::Relaxed);
        }
        state.bytes += bytes;
        state.entries.push_back(Entry { stamp, padding, value, bytes });
    }

    fn prune_unavailable(&self) {
        // Only on a missing/unresolvable request, not the normal hot cache path.
        // Keep a valid canonical target if merely an alias was removed.
        let paths: Vec<PathBuf> = {
            let state = self.lock();
            state.entries.iter().map(|e| e.stamp.canonical.clone())
                .chain(state.running.keys().cloned()).collect()
        };
        let unavailable: Vec<_> = paths.into_iter().filter(|p| {
            fs::metadata(p).map_or(true, |m| !m.is_file())
        }).collect();
        if unavailable.is_empty() { return; }
        let mut state = self.lock();
        for path in unavailable {
            // An active leader releases its own waiters. Invalidate it rather
            // than remove its flight early and permit a second parser.
            state.remove_path(&path);
        }
    }

    fn cached(&self, path: &str, before: f64, after: f64) -> Option<Parsed> {
        let Some(stamp) = source_stamp(path) else { self.prune_unavailable(); return None };
        let value = self.lock().lookup(&stamp, Padding::new(before, after))?;
        let result = for_caller(path, &value);
        // The metadata may have changed while cloning a large model.
        if source_stamp(path).as_ref() != Some(&stamp) { return None; }
        self.cache_hits.fetch_add(1, Ordering::Relaxed);
        Some(result)
    }

    fn parse_with(
        &self, path: &str, before: f64, after: f64,
        load: impl Fn(&str, f64, f64) -> Result<Parsed, String>,
    ) -> Result<Parsed, String> {
        let padding = Padding::new(before, after);
        let mut changes = 0;
        let mut repair: Option<Fixed> = None;
        loop {
            let Some(stamp) = source_stamp(path) else {
                self.prune_unavailable();
                return Err(t!("The demo file is missing or unreadable").into());
            };
            let (cached, flight, leader) = {
                let mut state = self.lock();
                if let Some(cached) = state.lookup(&stamp, padding) {
                    (Some(cached), None, false)
                } else if let Some(flight) = state.running.get(&stamp.canonical) {
                    (None, Some(flight.clone()), false)
                } else {
                    let flight = Arc::new(Flight::new(stamp.clone(), padding));
                    state.running.insert(stamp.canonical.clone(), flight.clone());
                    (None, Some(flight), true)
                }
            };
            if let Some(value) = cached {
                let result = for_caller(path, &value);
                if source_stamp(path).as_ref() == Some(&stamp) {
                    self.cache_hits.fetch_add(1, Ordering::Relaxed);
                    return Ok(result);
                }
            } else if let Some(flight) = flight {
                if !leader {
                    self.inflight_waits.fetch_add(1, Ordering::Relaxed);
                    let outcome = flight.wait();
                    // A different-padding caller waits for the file to become idle,
                    // then starts/gets its own keyed model. Do not serve its result.
                    if flight.padding != padding { continue; }
                    match outcome {
                        Outcome::Ready(stable, value) => {
                            let result = for_caller(path, &value);
                            if source_stamp(path).as_ref() == Some(&stable) {
                                self.cache_hits.fetch_add(1, Ordering::Relaxed);
                                return Ok(result);
                            }
                        }
                        Outcome::Failed(error) => {
                            if source_stamp(path).as_ref() == Some(&flight.stamp) { return Err(error); }
                        }
                        Outcome::Changed => {}
                    }
                } else {
                    let loaded = {
                        // Different files may parse in parallel, but don't launch
                        // an unbounded pile of heavyweight demo parsers.
                        let _permit = self.permit();
                        if flight.invalidated.load(Ordering::SeqCst) || source_stamp(path).as_ref() != Some(&stamp) {
                            None
                        } else {
                            self.parser_runs.fetch_add(1, Ordering::Relaxed);
                            // A panic must not strand waiters.
                            Some(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| load(path, before, after)))
                                .unwrap_or_else(|_| Err(t!("The demo parser failed unexpectedly").into())))
                        }
                    };
                    let outcome = if loaded.is_none() || source_stamp(path).as_ref() != Some(&stamp) {
                        // The existing parser may repair a demo and replace it. Re-read
                        // the stable version rather than cache a potentially stale result.
                        if let Some(Ok(p)) = &loaded {
                            if let Some(note) = p.fixed.as_ref().filter(|n| n.error.is_none()) {
                                repair = Some(note.clone());
                            }
                        }
                        Outcome::Changed
                    } else {
                        match loaded.expect("stable parse result") {
                            Ok(mut value) => {
                                value.source_stamp = Some(stamp.clone());
                                if value.fixed.is_none() { value.fixed = repair.take(); }
                                Outcome::Ready(stamp.clone(), Arc::new(value))
                            }
                            Err(error) => Outcome::Failed(error),
                        }
                    };
                    let outcome = {
                        let mut state = self.lock();
                        let result = if flight.invalidated.load(Ordering::SeqCst) { Outcome::Changed } else { outcome };
                        if let Outcome::Ready(stable, value) = &result {
                            self.put(&mut state, stable.clone(), padding, value.clone());
                        }
                        state.running.remove(&stamp.canonical);
                        flight.finish(result.clone());
                        result
                    };
                    match outcome {
                        Outcome::Ready(stable, value) => {
                            let result = for_caller(path, &value);
                            if source_stamp(path).as_ref() == Some(&stable) { return Ok(result); }
                        }
                        Outcome::Failed(error) => {
                            if source_stamp(path).as_ref() == Some(&stamp) { return Err(error); }
                        }
                        Outcome::Changed => {}
                    }
                }
            }
            changes += 1;
            if changes >= 4 {
                return Err(t!("The demo changed while it was being parsed; open it again").into());
            }
        }
    }
}

pub(super) struct ParsePermit<'a>(&'a Cache);
impl Drop for ParsePermit<'_> {
    fn drop(&mut self) {
        let mut slots = self.0.slots.lock().unwrap_or_else(|e| e.into_inner());
        *slots -= 1;
        self.0.slot_ready.notify_one();
    }
}

fn for_caller(path: &str, value: &Parsed) -> Parsed {
    let mut result = value.clone();
    // Existing reel/selection logic continues seeing exactly the caller's path,
    // even if the cached model was originally parsed via a canonical alias.
    result.path = path.into();
    result
}

fn model_bytes(p: &Parsed) -> usize {
    use std::mem::size_of;
    fn vec_bytes<T>(v: &Vec<T>) -> usize { v.capacity().saturating_mul(size_of::<T>()) }
    fn clip_bytes(c: &super::Clip) -> usize {
        c.steamid.capacity() + c.name.capacity() + c.kind.capacity()
            + vec_bytes(&c.tags) + c.tags.iter().map(String::capacity).sum::<usize>()
            + vec_bytes(&c.kill_ticks) + vec_bytes(&c.raw_ticks) + vec_bytes(&c.victims)
            + c.victims.iter().map(String::capacity).sum::<usize>()
            + vec_bytes(&c.hs_ticks) + vec_bytes(&c.shot_ticks)
            + c.defuse_spans.as_ref().map_or(0, vec_bytes)
            + c.frag_score.as_ref().map_or(0, |s| vec_bytes(&s.reasons) + s.reasons.iter().map(String::capacity).sum::<usize>())
    }
    size_of::<Parsed>() + p.path.capacity()
        + vec_bytes(&p.players) + p.players.iter().map(|v| v.id.capacity() + v.name.capacity()).sum::<usize>()
        + vec_bytes(&p.roster) + p.roster.iter().map(|v| v.id.capacity() + v.name.capacity()).sum::<usize>()
        + vec_bytes(&p.clips) + p.clips.iter().map(clip_bytes).sum::<usize>()
        + vec_bytes(&p.defuse_badges) + p.defuse_badges.iter().map(clip_bytes).sum::<usize>()
        + vec_bytes(&p.single_kills) + p.single_kills.iter().map(|k|
            k.id.victim.capacity() + k.victim_name.capacity() + k.weapon.capacity() + clip_bytes(&k.clip)).sum::<usize>()
        + vec_bytes(&p.hurts) + p.hurts.iter().map(|h| h.steamid.capacity() + h.victim.capacity()).sum::<usize>()
        + p.fixed.as_ref().map_or(0, |f| f.error.as_ref().map_or(0, String::capacity)
            + vec_bytes(&f.crash) + f.crash.iter().map(String::capacity).sum::<usize>()
            + f.text.as_ref().map_or(0, String::capacity))
}

fn global() -> &'static Cache {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE.get_or_init(|| Cache::new(MAX_DEMOS, MAX_MODEL_BYTES))
}

pub(super) fn parser_permit() -> ParsePermit<'static> { global().permit() }
pub(super) fn note_info_parse() { global().info_parser_runs.fetch_add(1, Ordering::Relaxed); }

pub fn cached_parse(path: &str, before: f64, after: f64) -> Option<Parsed> {
    global().cached(path, before, after)
}

pub fn invalidate_parse(path: &str) -> bool {
    let Ok(canonical) = fs::canonicalize(path) else { return false };
    global().lock().remove_path(&canonical)
}

pub fn parse_cache_stats() -> ParseCacheStats { global().stats() }

pub(super) fn parse(path: &str, before: f64, after: f64) -> Result<Parsed, String> {
    global().parse_with(path, before, after, super::parse_uncached)
}

/// Same bounded cache and single-flight slots; the only distinction is the
/// loader used on a cold archive source (read-only, no repair-in-place).
pub(super) fn parse_readonly(path: &str, before: f64, after: f64) -> Result<Parsed, String> {
    global().parse_with(path, before, after, super::parse_uncached_readonly)
}



#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::{atomic::{AtomicUsize, Ordering}, Barrier}, thread, time::Duration};

    struct Fixture {
        root: PathBuf,
        files: Vec<PathBuf>,
        dirs: Vec<PathBuf>,
    }
    impl Fixture {
        fn new() -> Self {
            static N: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "fraglight_parse_cache_{}_{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir(&root).unwrap();
            Self { root, files: vec![], dirs: vec![] }
        }
        fn file(&mut self, subdir: &str, contents: &[u8]) -> String {
            let dir = self.root.join(subdir);
            fs::create_dir(&dir).unwrap();
            let file = dir.join("same-name.dem");
            fs::write(&file, contents).unwrap();
            self.dirs.push(dir);
            self.files.push(file.clone());
            file.to_string_lossy().into_owned()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            for file in &self.files { let _ = fs::remove_file(file); }
            for dir in self.dirs.iter().rev() { let _ = fs::remove_dir(dir); }
            let _ = fs::remove_dir(&self.root);
        }
    }

    fn fake(path: &str, _before: f64, _after: f64) -> Result<Parsed, String> {
        let raw = fs::read(path).map_err(|e| e.to_string())?;
        let name = String::from_utf8_lossy(&raw).into_owned();
        Ok(Parsed {
            path: path.into(), size: raw.len() as u64,
            clips: vec![crate::demo::Clip { steamid: "1".into(), name, round: 1,
                kill_ticks: vec![123], ..Default::default() }],
            ..Default::default()
        })
    }

    #[test]
    fn parse_cache_two_unchanged_demos_and_alias_reuse_independent_models() {
        let mut f = Fixture::new();
        let a = f.file("a",b"alpha");
        let b = f.file("b",b"bravo");
        let alias = f.root.join("a").join("..").join("a").join("same-name.dem").to_string_lossy().into_owned();
        let c = Cache::new(12, MAX_MODEL_BYTES);
        let mut parsed = c.parse_with(&a,1.5,2.0,fake).unwrap();
        assert_eq!(parsed.clips[0].name,"alpha");
        parsed.clips.clear(); // editing an owned result cannot change the cache
        assert_eq!(c.parse_with(&b,1.5,2.0,fake).unwrap().clips[0].name,"bravo");
        assert_ne!(source_stamp(&a),source_stamp(&b));
        assert_eq!(source_stamp(&a),source_stamp(&alias));
        assert_eq!(c.parse_with(&alias,1.5,2.0,fake).unwrap().path,alias);
        let hit = c.parse_with(&a,1.5,2.0,fake).unwrap();
        assert_eq!(hit.clips[0].kill_ticks,vec![123]);
        assert_eq!(hit.source_stamp,source_stamp(&a));
        assert_eq!(c.cached(&b,1.5,2.0).unwrap().clips[0].name,"bravo");
        assert_eq!(c.stats().parser_runs,2);
        assert_eq!(c.stats().cache_hits,3);
        assert!(c.cached(&a,2.0,2.0).is_none());
        c.parse_with(&a,2.0,2.0,fake).unwrap();
        assert_eq!(c.stats().parser_runs,3);
    }

    #[test]
    fn parse_cache_size_mtime_invalidates_and_deleted_file_never_hits() {
        let mut f = Fixture::new();
        let a = f.file("a",b"abc");
        let c = Cache::new(12,MAX_MODEL_BYTES);
        c.parse_with(&a,1.5,2.0,fake).unwrap();
        let old = source_stamp(&a).unwrap();
        fs::write(&a,b"def").unwrap(); // same length; force distinct mtime even on coarse filesystems
        fs::File::options().write(true).open(&a).unwrap().set_times(
            fs::FileTimes::new().set_modified(old.modified + Duration::from_secs(10))).unwrap();
        assert!(c.cached(&a,1.5,2.0).is_none());
        assert_eq!(c.parse_with(&a,1.5,2.0,fake).unwrap().clips[0].name,"def");
        fs::write(&a,b"longer").unwrap();
        assert!(c.cached(&a,1.5,2.0).is_none());
        assert_eq!(c.parse_with(&a,1.5,2.0,fake).unwrap().size,6);
        fs::remove_file(&a).unwrap();
        assert!(c.cached(&a,1.5,2.0).is_none());
        assert_eq!(c.stats().cached_entries,0);
        assert!(c.parse_with(&a,1.5,2.0,fake).is_err());
        assert_eq!(c.stats().parser_runs,3);
        fs::write(&a,b"new file").unwrap();
        assert_eq!(c.parse_with(&a,1.5,2.0,fake).unwrap().size,8);
        assert_eq!(c.stats().parser_runs,4);
    }

    #[test]
    fn parse_cache_singleflight_waiters_and_failure_not_cached() {
        let mut f = Fixture::new();
        let a = f.file("a",b"shared");
        let c = Cache::new(12,MAX_MODEL_BYTES);
        let barrier = Barrier::new(4);
        thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    barrier.wait();
                    let p = c.parse_with(&a,1.5,2.0,|p,b,a| {
                        thread::sleep(Duration::from_millis(100));
                        fake(p,b,a)
                    }).unwrap();
                    assert_eq!(p.clips[0].name,"shared");
                });
            }
        });
        assert_eq!(c.stats().parser_runs,1);
        assert_eq!(c.stats().cache_hits,3);
        assert!(c.stats().inflight_waits > 0);
        c.lock().remove_path(&source_stamp(&a).unwrap().canonical);
        assert!(c.parse_with(&a,1.5,2.0,|_,_,_| Err("failed once".into())).is_err());
        assert!(c.cached(&a,1.5,2.0).is_none());
        assert!(c.parse_with(&a,1.5,2.0,|_,_,_| panic!("fixture panic")).is_err());
        assert!(c.cached(&a,1.5,2.0).is_none());
        assert!(c.parse_with(&a,1.5,2.0,fake).is_ok());
        assert_eq!(c.stats().parser_runs,4);
        assert!(c.lock().running.is_empty());
    }

    #[test]
    fn parse_cache_source_changed_during_parse_returns_only_new_version() {
        let mut f = Fixture::new();
        let a = f.file("a",b"old");
        let c = Cache::new(12,MAX_MODEL_BYTES);
        let attempts = AtomicUsize::new(0);
        let p = c.parse_with(&a,1.5,2.0,|p,b,a| {
            let read = fake(p,b,a)?;
            if attempts.fetch_add(1,Ordering::Relaxed) == 0 { fs::write(p,b"replaced").unwrap(); }
            Ok(read)
        }).unwrap();
        assert_eq!(p.clips[0].name,"replaced");
        assert_eq!(c.stats().parser_runs,2);
        assert_eq!(c.cached(&a,1.5,2.0).unwrap().clips[0].name,"replaced");
    }

    #[test]
    fn parse_cache_lru_byte_budget_and_global_parser_bound() {
        let mut f = Fixture::new();
        let paths: Vec<_> = (0..4).map(|i| f.file(&i.to_string(),b"source")).collect();
        let c = Cache::new(2,MAX_MODEL_BYTES);
        c.parse_with(&paths[0],1.5,2.0,fake).unwrap();
        c.parse_with(&paths[1],1.5,2.0,fake).unwrap();
        assert!(c.cached(&paths[0],1.5,2.0).is_some());
        c.parse_with(&paths[2],1.5,2.0,fake).unwrap();
        assert!(c.cached(&paths[1],1.5,2.0).is_none());
        assert!(c.cached(&paths[0],1.5,2.0).is_some());
        assert_eq!(c.stats().cached_entries,2);
        assert_eq!(c.stats().evictions,1);
        let tiny = Cache::new(12,1);
        tiny.parse_with(&paths[0],1.5,2.0,fake).unwrap();
        assert_eq!(tiny.stats().cached_entries,0);

        let c = Cache::new(12,MAX_MODEL_BYTES);
        let concurrent = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let barrier = Barrier::new(paths.len());
        thread::scope(|s| {
            for path in &paths {
                let barrier = &barrier; let c = &c; let concurrent = &concurrent; let peak = &peak;
                s.spawn(move || {
                    barrier.wait();
                    c.parse_with(path,1.5,2.0,|p,b,a| {
                        let n = concurrent.fetch_add(1,Ordering::SeqCst)+1;
                        peak.fetch_max(n,Ordering::SeqCst);
                        thread::sleep(Duration::from_millis(60));
                        let result = fake(p,b,a);
                        concurrent.fetch_sub(1,Ordering::SeqCst);
                        result
                    }).unwrap();
                });
            }
        });
        assert_eq!(c.stats().parser_runs,4);
        assert!(peak.load(Ordering::SeqCst) <= MAX_PARALLEL_PARSERS);
        assert_eq!(*c.slots.lock().unwrap(),0);
    }
}


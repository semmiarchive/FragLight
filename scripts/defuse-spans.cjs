// Defuse spans are tick intervals [start,end), attributed to the recorded POV.
const EVENTS = ["bomb_begindefuse", "bomb_abortdefuse", "bomb_defused",
  "bomb_exploded", "round_end", "round_start"];
const START = "bomb_begindefuse", ABORT = "bomb_abortdefuse", FINISH = "bomb_defused";
const RESET = new Set(["bomb_exploded", "round_end", "round_start"]);
const MAX_SCAN_TICKS = 704; // 64-tick CS2: 10 s + 1 s sampling margin, never an inferred endpoint
const idOf = value => {
  if (value == null) return null;
  const s = String(value).trim();
  return s && s !== "0" && s !== "undefined" && s !== "null" ? s : null;
};
const validTick = t => Number.isSafeInteger(t) && t >= 0;
const priority = name => name === FINISH || name === ABORT ? 0
  : name === "player_death" || RESET.has(name) ? 1 : 2;

function readDefuseEvents(file, parseEvents, parseEvent) {
  try {
    if (typeof parseEvents !== "function") throw new Error("Missing combined event reader");
    const result = parseEvents(file, EVENTS, [], []);
    if (!Array.isArray(result)) throw new Error("Unexpected event reader result");
    return result;
  } catch {
    // Older parser builds or unsupported event kinds must not hide valid known events.
    const all = [];
    for (const event_name of EVENTS) {
      try {
        for (const row of parseEvent(file, event_name, [], [])) all.push({ ...row, event_name });
      } catch {}
    }
    return all;
  }
}

function collectDefuseSpans(raw, deaths = [], readStates = () => []) {
  const events = raw.filter(e => e && validTick(e.tick) && EVENTS.includes(e.event_name))
    .concat(deaths.filter(e => e && validTick(e.tick)).map(e => ({ ...e, event_name: "player_death" })))
    .sort((a,b) => a.tick-b.tick || priority(a.event_name)-priority(b.event_name));
  const active = new Map(), pending = [], spans = [];
  const finish = (id, tick, kind) => {
    const attempt = active.get(id);
    if (!attempt) return;
    active.delete(id);
    if (tick <= attempt.start) return;
    const duration = tick-attempt.start;
    const expected = attempt.haskit === true ? [320] : attempt.haskit === false ? [640] : [320,640];
    // Successful completion of the expected length or an explicit abort is exact.
    // Defuse events alone sometimes omit aborted attempts: a subsequent begin,
    // a death/reset, or an unusually timed completion is verified from tick-state.
    // A hard upper bound protects against malformed cross-round event pairings.
    const direct = (kind === ABORT && duration <= 642)
      || (kind === FINISH && expected.some(n => Math.abs(n-duration) <= 2));
    if (direct) spans.push({ id, start: attempt.start, end: tick });
    else pending.push({ ...attempt, end: tick, boundary: kind });
  };
  for (const e of events) {
    const id = idOf(e.user_steamid), kind = e.event_name;
    if (kind === START && id) {
      if (active.get(id)?.start === e.tick) continue; // exact duplicate begin
      if (active.has(id)) finish(id,e.tick,START);
      active.set(id,{ id, start:e.tick, haskit:e.haskit });
    } else if (kind === FINISH && id) {
      finish(id,e.tick,kind);
      // A completion ends every other outstanding attempt; never attribute
      // its completion to another actor.
      for (const other of [...active.keys()]) finish(other,e.tick,"reset");
    } else if ((kind === ABORT || kind === "player_death") && id) {
      finish(id,e.tick,kind);
    } else if (RESET.has(kind)) {
      for (const actor of [...active.keys()]) finish(actor,e.tick,kind);
    }
  }
  for (const attempt of active.values()) pending.push({ ...attempt, end: attempt.start+MAX_SCAN_TICKS, boundary:"unknown" });

  // One bounded, sparse tick scan for unresolved starts only. It also recovers
  // aborted attempts when demos omit bomb_abortdefuse. Missing state is unknown,
  // never treated as false and never filled with an assumed five/ten seconds.
  if (pending.length) {
    const ticks = new Set(), needed = new Set(pending.map(a=>a.id));
    const intervals = pending.map(a => ({ ...a, limit:Math.min(a.end,a.start+MAX_SCAN_TICKS) }));
    for (const a of intervals) for (let t=a.start;t<=a.limit;t++) ticks.add(t);
    const rowsById = new Map();
    try {
      for (const row of readStates(["is_defusing"], [...ticks].sort((a,b)=>a-b))) {
        const id = idOf(row?.steamid);
        if (!needed.has(id) || !ticks.has(row.tick) || typeof row.is_defusing !== "boolean") continue;
        if (!rowsById.has(id)) rowsById.set(id,new Map());
        const rows = rowsById.get(id);
        if (rows.has(row.tick) && rows.get(row.tick)!==row.is_defusing) rows.set(row.tick,null);
        else rows.set(row.tick,row.is_defusing);
      }
    } catch {}
    for (const a of intervals) {
      const rows = rowsById.get(a.id);
      if (!rows) continue;
      let first = null;
      for (let t=a.start;t<=a.limit;t++) {
        const state = rows.get(t);
        if (first === null) {
          if (t>a.start+2 || state==null) break; // tolerate only a measured short event/state lag
          if (state === true) first=t;
          continue;
        }
        if (state === false) {
          if (t>first) spans.push({ id:a.id,start:first,end:t });
          break;
        }
        if (state==null) {
          // A player can disappear on a confirmed death/round reset. Accept its
          // endpoint only if the state was continuous until the previous tick.
          if (t===a.end && (RESET.has(a.boundary) || a.boundary==="player_death") && t>first) {
            spans.push({ id:a.id,start:first,end:t });
          }
          break;
        }
      }
    }
  }
  // Deterministic output; duplicate spans and overlapping observations cannot
  // create repeated cuts. Adjacent spans need not be merged.
  spans.sort((a,b)=>a.id.localeCompare(b.id) || a.start-b.start || a.end-b.end);
  const merged=[];
  for (const s of spans) {
    const last=merged[merged.length-1];
    if (last && last.id===s.id && s.start<last.end) last.end=Math.max(last.end,s.end);
    else merged.push({...s});
  }
  return merged.sort((a,b)=>a.start-b.start || a.end-b.end || a.id.localeCompare(b.id));
}
module.exports = { readDefuseEvents, collectDefuseSpans };

// Conservative highlight classification on offline demo evidence only.
// A missing/ambiguous observation is never converted into a positive tag.
"use strict";

const RATE = 64;
const MATCH_TICKS = 2;            // hitscan fire -> hurt/death association
const SINGLE_WINDOW = RATE;       // one preceding second, including misses
const FLICK_LOOKBACK = 12;         // 187.5 ms of actual recorded view samples
const FLICK_MAX_TICKS = 8;         // <= 125 ms
const FLICK_LAST_TICKS = 3;        // motion ends within 46.9 ms of lethal shot
const FLICK_MIN_ANGLE = 25;        // degrees of real 3D view direction
// 25 degrees in <=125 ms is already >=200 deg/s average. The peak
// threshold of 350 deg/s catches a real short snap even when the demo
// samples/interpolates the view between ticks, while rejecting steady track.
const FLICK_PEAK_SPEED = 350;      // degrees/second, not just tracking
const FLICK_COHERENCE = 0.8;
const MAX_TICK_SAMPLES = 24000;    // bounded cold-parse memory for unusual demos
const FLAGS = "CCSPlayerPawn.m_fFlags";

// Explicit known CS2 firearm event names. Unknown names can never supply
// a positive lethal shot; unknown prior fires are treated as ambiguous.
const SHOTGUN = new Set(["nova", "xm1014", "mag7", "sawedoff"]);
const FIREARM = new Set([
  "ak47", "m4a1", "m4a1_silencer", "m4a1_silencer_off", "famas", "galilar", "aug", "sg556",
  "awp", "ssg08", "scar20", "g3sg1", "mac10", "mp9", "mp7", "mp5sd", "ump45", "p90", "bizon",
  "deagle", "elite", "fiveseven", "glock", "hkp2000", "usp_silencer", "usp_silencer_off",
  "p250", "tec9", "cz75a", "revolver", "m249", "negev", ...SHOTGUN,
]);
const weaponName = (w) => typeof w === "string" ? w.toLowerCase().replace(/^weapon_/, "") : "";
const knownNonFirearm = (w) => /^(?:knife.*|bayonet.*|hegrenade|flashbang|smokegrenade|molotov|incgrenade|decoy|c4|healthshot|taser|inferno|melee|world|worldspawn)$/.test(w);
const possibleFirearm = (w) => !knownNonFirearm(weaponName(w));

function number(v) {
  if (typeof v === "number") return Number.isFinite(v) ? v : null;
  if (typeof v !== "string" || !v.trim()) return null;
  const n = Number(v);
  return Number.isFinite(n) ? n : null;
}
function tick(v) {
  const n = number(v);
  return Number.isSafeInteger(n) && n >= 0 ? n : null;
}
function id(v) {
  // Unsafely rounded JS numeric account IDs cannot be associated reliably.
  if (typeof v === "number" && !Number.isSafeInteger(v)) return "";
  if (typeof v !== "string" && typeof v !== "bigint" && typeof v !== "number") return "";
  const s = String(v);
  return /^\d+$/.test(s) && !/^0+$/.test(s) ? s : "";
}
function yes(v) { return v === true || v === 1 || v === "1" || v === "true"; }
function validEnemyDeath(d) {
  if (!d || typeof d !== "object") return false;
  const a = id(d.attacker_steamid), v = id(d.user_steamid);
  const ta = number(d.attacker_team_num), tv = number(d.user_team_num);
  return a && v && a !== v && (ta === 2 || ta === 3) && (tv === 2 || tv === 3) && ta !== tv;
}

function indexed(list, key) {
  const result = new Map();
  for (const e of Array.isArray(list) ? list : []) {
    if (!e || tick(e.tick) === null) continue;
    const k = id(e[key]);
    if (!k) continue;
    if (!result.has(k)) result.set(k, []);
    result.get(k).push(e);
  }
  for (const es of result.values()) es.sort((a, b) => Number(a.tick) - Number(b.tick));
  return result;
}
function range(list, lo, hi) {
  // Binary search and slice only a short event window.
  let a = 0, b = list.length;
  while (a < b) {
    const m = (a + b) >>> 1;
    if (Number(list[m].tick) < lo) a = m + 1;
    else b = m;
  }
  const out = [];
  for (let i = a; i < list.length && Number(list[i].tick) <= hi; i++) out.push(list[i]);
  return out;
}
const hasDamage = (h) => (number(h.dmg_health) ?? 0) > 0;
const lethal = (h) => hasDamage(h) && number(h.health) === 0;
const stamp = (e) => Number(e.tick);

function roundStarts(rounds) {
  const starts = new Map();
  for (const r of Array.isArray(rounds) ? rounds : []) {
    if (!r) continue;
    const n = number(r.round), t = tick(r.start);
    if (Number.isSafeInteger(n) && n > 0 && t !== null) {
      // An ambiguous duplicate round snapshot is not trusted.
      if (starts.has(n) && starts.get(n) !== t) starts.set(n, null);
      else if (!starts.has(n)) starts.set(n, t);
    }
  }
  return starts;
}
function liveRoundStart(d, starts) {
  const n = number(d.total_rounds_played);
  return Number.isSafeInteger(n) && n >= 0 ? starts.get(n + 1) ?? null : null;
}

// A unique observed firearm event for this attacker, a positive lethal
// damage event for this exact victim/weapon, and its death all agree within
// the two-tick hitscan window. No inference from headshot or distance.
function associate(death, fireIndex, hurtIndex, starts) {
  if (!validEnemyDeath(death)) return null;
  const d = tick(death.tick), weapon = weaponName(death.weapon);
  if (d === null || !FIREARM.has(weapon)) return null;
  const attacker = id(death.attacker_steamid), victim = id(death.user_steamid);
  const roundStart = liveRoundStart(death, starts);
  if (roundStart !== null && d < roundStart) return null;
  const allFires = fireIndex.get(attacker) || [];
  const allHurts = hurtIndex.get(attacker) || [];
  const candidates = range(allFires, Math.max(d - MATCH_TICKS, roundStart ?? 0), d)
    .filter((f) => possibleFirearm(f.weapon));
  // Multiple same-tick fires, unknown weapon, or multiple plausible shots
  // are ambiguous rather than an excuse to choose the nearest.
  if (candidates.length !== 1 || weaponName(candidates[0].weapon) !== weapon) return null;
  const shot = stamp(candidates[0]);
  const hits = range(allHurts, shot, d)
    .filter((h) => id(h.user_steamid) === victim && weaponName(h.weapon) === weapon && lethal(h)
      && d - stamp(h) <= 1);
  if (hits.length !== 1) return null;
  return { death, attacker, victim, weapon, d, shot, hurt: hits[0], allFires, allHurts, roundStart };
}

function singleLethalEvent(a, deathIndex) {
  const nearHits = range(a.allHurts, a.shot, a.d + MATCH_TICKS).filter(hasDamage);
  const nearbyDeaths = range(deathIndex.get(a.attacker) || [], a.shot, a.d + MATCH_TICKS);
  return nearHits.length === 1 && nearHits[0] === a.hurt &&
    nearbyDeaths.length === 1 && nearbyDeaths[0] === a.death;
}

function previousBoundary(a, verifiedByPlayer) {
  const samePlayer = verifiedByPlayer.get(a.attacker) || [];
  // A prior unambiguous lethal enemy event in this live round closes the
  // previous engagement. A later miss is still in the new engagement.
  for (let i = samePlayer.length - 1; i >= 0; i--) {
    const prev = samePlayer[i];
    if (prev.roundStart === a.roundStart && prev.d < a.shot) return prev.d + 1;
  }
  return 0;
}

function oneShotKill(a, deathIndex, verifiedByPlayer) {
  // Single-projectile firearms only. Shotgun pellet aggregation and other
  // multi-hit/penetration/collateral outcomes are intentionally unlabelled.
  if (SHOTGUN.has(a.weapon) || a.roundStart === null) return false;
  const lower = Math.max(a.roundStart, a.shot - SINGLE_WINDOW, previousBoundary(a, verifiedByPlayer));
  if (range(a.allFires, lower, a.d).filter((f) => possibleFirearm(f.weapon)).length !== 1) return false;
  // Do not call a finishing shot a one-shot frag if this shooter previously
  // damaged the same target in the live round. Other attackers' damage is not
  // counted: this is one shot by the killer, NOT necessarily a full-HP one-tap.
  if (range(a.allHurts, a.roundStart, a.shot - 1).some((h) => hasDamage(h) && id(h.user_steamid) === a.victim)) return false;
  return singleLethalEvent(a, deathIndex);
}

const wrap = (v) => ((v % 360 + 540) % 360) - 180;
const deg = Math.PI / 180;
function angle(a, b) {
  // Angle between view directions, with yaw wrapped at +/-180 rather than
  // treating a 179 -> -179° change as a 358° flick.
  const p = wrap(a.pitch) * deg, q = wrap(b.pitch) * deg;
  const delta = wrap(b.yaw - a.yaw) * deg;
  const dot = Math.sin(p) * Math.sin(q) + Math.cos(p) * Math.cos(q) * Math.cos(delta);
  return Math.acos(Math.max(-1, Math.min(1, dot))) / deg;
}
function angleSample(row) {
  if (!row || !yes(row.is_alive)) return null;
  const t = tick(row.tick), yaw = number(row.yaw), pitch = number(row.pitch);
  if (t === null || yaw === null || pitch === null || Math.abs(wrap(pitch)) > 90) return null;
  return { tick: t, yaw, pitch };
}
function flickEvidence(a, rows) {
  const lower = Math.max(0, a.roundStart ?? 0, a.shot - FLICK_LOOKBACK);
  const samples = range(rows, lower, a.shot).map(angleSample);
  let best = null;
  // A positive may use a short continuous sequence; a negative requires
  // near-complete observation across the full eligible look-back.
  const valid = samples.filter(Boolean);
  const observed = valid.length >= Math.max(3, Math.ceil((a.shot-lower+1)*0.75)) &&
    valid[0].tick <= lower+1 && valid[valid.length-1].tick === a.shot &&
    valid.every((sample,i) => i === 0 || sample.tick-valid[i-1].tick <= 2);
  for (let i = 0; i < samples.length; i++) {
    const first = samples[i];
    if (!first) continue;
    let travelled = 0, peak = 0;
    for (let j = i + 1; j < samples.length; j++) {
      const prev = samples[j - 1], last = samples[j];
      if (!prev || !last) break;
      const dt = last.tick - prev.tick, span = last.tick - first.tick;
      if (dt < 1 || dt > 2 || span > FLICK_MAX_TICKS) break;
      const step = angle(prev, last);
      travelled += step;
      peak = Math.max(peak, step * RATE / dt);
      if (j - i < 2 || span < 2 || a.shot - last.tick > FLICK_LAST_TICKS) continue;
      const net = angle(first, last);
      if (net >= FLICK_MIN_ANGLE && peak >= FLICK_PEAK_SPEED &&
          travelled > 0 && net / travelled >= FLICK_COHERENCE &&
          !range(a.allFires, first.tick - 2, a.shot - 1).some((f) => possibleFirearm(f.weapon))) {
        const quality = net + peak / 30;
        if (!best || quality > best.quality) best = { angle: net, peak, duration: span / RATE, quality };
      }
    }
  }
  if (best) return { detected: true, angle: best.angle, peak: best.peak, duration: best.duration };
  return observed ? { detected: false } : null;
}
function airborneAtShot(a, rows) {
  const rs = range(rows, a.shot, a.shot);
  if (rs.length !== 1 || !yes(rs[0].is_alive)) return null;
  const flags = number(rs[0][FLAGS]), moveType = number(rs[0].move_type);
  // FL_ONGROUND = bit 0 (same engine field as csgo.cjs). Only normal
  // movement, not ladder/noclip/observer, and no fabricated height test.
  return Number.isInteger(flags) && flags >= 0 && moveType === 2 ? (flags & 1) === 0 : null;
}

function sampleRows(associations, readTicks) {
  const wanted = new Map(), ticks = new Set();
  for (const a of associations) {
    if (!wanted.has(a.attacker)) wanted.set(a.attacker, new Set());
    const set = wanted.get(a.attacker);
    const from = Math.max(0, a.roundStart ?? 0, a.shot - FLICK_LOOKBACK);
    for (let t = from; t <= a.shot; t++) {
      if (!ticks.has(t) && ticks.size >= MAX_TICK_SAMPLES) continue;
      ticks.add(t); set.add(t);
    }
  }
  if (!ticks.size) return new Map();
  const times = [...ticks].sort((a, b) => a - b);
  let rows;
  try {
    rows = readTicks(["pitch", "yaw", "is_alive", FLAGS, "move_type"], times);
  } catch {
    // Older parser/demo versions may not expose flags. Angle samples still
    // work if genuinely present, while supplemental airborne is unavailable.
    try { rows = readTicks(["pitch", "yaw", "is_alive"], times); }
    catch { return new Map(); }
  }
  const by = new Map();
  for (const r of Array.isArray(rows) ? rows : []) {
    if (!r) continue;
    const p = id(r.steamid), t = tick(r.tick);
    if (t === null || !wanted.get(p)?.has(t)) continue;
    if (!by.has(p)) by.set(p, new Map());
    const player = by.get(p);
    if (!player.has(t)) player.set(t, r);
    // Duplicate observations at one tick are ambiguous; never interpolate
    // across one. Preserve a placeholder so flick continuity breaks.
    else player.set(t, { tick: t, is_alive: false });
  }
  return new Map([...by].map(([p, rows]) => [p, [...rows.values()].sort((a, b) => stamp(a) - stamp(b))]));
}

// Count only recorded gunfire within the contiguous, bounded final engagement.
// This is an observable proxy, not a claim about a player's aiming intent.
// Single fire may cause several damage events (shotgun/penetration): count it
// once. Uncertain timing/weapon attribution does not become a miss.
function engagementEvidence(a, deathIndex) {
  if (a.roundStart === null) return null;
  const previous = range(deathIndex.get(a.attacker) || [], a.roundStart, a.shot - 1);
  const boundary = previous.length ? stamp(previous[previous.length - 1]) + 1 : a.roundStart;
  const lower = Math.max(a.roundStart, boundary, a.shot - 3 * RATE);
  const prior = range(a.allFires, lower, a.shot).filter(f => possibleFirearm(f.weapon));
  // Gap applies differently to bolt-action weapons; a pause starts a new
  // engagement and does not drag in unrelated earlier shots in the round.
  const gap = ['awp','ssg08'].includes(a.weapon) ? 2 * RATE : Math.round(1.25 * RATE);
  let miss = 0, shots = 1, hits = 1, last = a.shot;
  for (let i = prior.length - 2; i >= 0; i--) {
    const f = prior[i], t = stamp(f), w = weaponName(f.weapon);
    if (last - t > gap || (FIREARM.has(w) && w !== a.weapon)) break;
    if (w !== a.weapon || last - t <= MATCH_TICKS) return null;
    const damage = range(a.allHurts, t, t + MATCH_TICKS).filter(hasDamage);
    // If clearly engaging another opponent, don't classify that shot or
    // earlier shots as misses against this target.
    if (damage.some(h => id(h.user_steamid) !== a.victim)) {
      if (damage.some(h => id(h.user_steamid) === a.victim)) return null;
      break;
    }
    if (damage.some(h => weaponName(h.weapon) !== w)) return null;
    if (damage.length) hits++; else miss++;
    shots++; last = t;
  }
  // Previous target damage outside the bounded engagement is still not
  // another confirmed shot in this engagement; do not identify full-HP taps.
  return { shots, hits, misses: miss };
}

/// Attach small evidence booleans to the original event objects. Existing
/// attackerinair is handled by Rust independently; this only supplements it
/// with an explicitly observed off-ground lethal shot.
function markHighlights(events, hurts, fires, rounds, readTicks) {
  for (const d of Array.isArray(events) ? events : []) {
    if (d && typeof d === "object") { delete d.fraglight_highlight; delete d.fraglight_score; }
  }
  const fireIndex = indexed(fires, "user_steamid");
  const hurtIndex = indexed(hurts, "attacker_steamid");
  const deathIndex = indexed(events, "attacker_steamid");
  const starts = roundStarts(rounds);
  const associations = (Array.isArray(events) ? events : [])
    .map((d) => associate(d, fireIndex, hurtIndex, starts)).filter(Boolean);
  const verifiedByPlayer = new Map();
  for (const a of associations) {
    if (a.roundStart === null || !singleLethalEvent(a, deathIndex)) continue;
    if (!verifiedByPlayer.has(a.attacker)) verifiedByPlayer.set(a.attacker, []);
    verifiedByPlayer.get(a.attacker).push(a);
  }
  for (const verified of verifiedByPlayer.values()) verified.sort((a, b) => a.d - b.d);
  const rows = sampleRows(associations, readTicks);
  const counts = { associated: associations.length, flick: 0, airborne: 0, oneShotOneKill: 0 };
  for (const a of associations) {
    const player = rows.get(a.attacker) || [];
    const motion = flickEvidence(a, player);
    const airObserved = airborneAtShot(a, player);
    const flick = motion?.detected === true;
    const airborne = airObserved === true;
    const one = oneShotKill(a, deathIndex, verifiedByPlayer);
    const exact = range(player, a.shot, a.shot);
    const view = exact.length === 1 ? angleSample(exact[0]) : null;
    a.death.fraglight_score = { engagement: engagementEvidence(a, deathIndex), motion, airborne: airObserved, view };
    if (flick) counts.flick++;
    if (airborne) counts.airborne++;
    if (one) counts.oneShotOneKill++;
    if (flick || airborne || one) {
      a.death.fraglight_highlight = { flick, airborne, oneShotOneKill: one };
    }
  }
  return counts;
}

module.exports = { markHighlights, angle, FLAGS };

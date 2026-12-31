// Pure offline fixtures; no demo parser module, game, or external data.
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const { markHighlights, angle, FLAGS } = require("../highlights.cjs");

const round = { round: 1, start: 100 };
const death = (extra = {}) => ({ tick: 200, total_rounds_played: 0,
  attacker_steamid: "11", attacker_team_num: 2, user_steamid: "22", user_team_num: 3,
  weapon: "ak47", ...extra });
const shot = (tick = 200, weapon = "weapon_ak47") => ({ tick, user_steamid: "11", weapon });
const hurt = (extra = {}) => ({ tick: 200, attacker_steamid: "11", user_steamid: "22",
  weapon: "ak47", dmg_health: 100, health: 0, ...extra });
const row = (tick, yaw, extra = {}) => ({ tick, steamid: "11", yaw, pitch: 0,
  is_alive: true, [FLAGS]: 1, move_type: 2, ...extra });
function classify({ events = [death()], hurts = [hurt()], fires = [shot()], rows = [], rounds = [round] } = {}) {
  const result = markHighlights(events, hurts, fires, rounds, () => rows);
  return { tags: events.map((d) => d.fraglight_highlight || {}), result };
}

test("isolated lethal firearm shot is one shot one kill, not generic headshot", () => {
  const { tags, result } = classify();
  assert.equal(tags[0].oneShotOneKill, true);
  assert.equal(tags[0].flick, false);
  assert.equal(result.associated, 1);
  assert.equal(classify({ events: [death({ headshot: true })], hurts: [] }).tags[0].oneShotOneKill, undefined);
});
test("prior miss, ambiguous same-tick fire, or weapon mismatch cannot qualify", () => {
  assert.notEqual(classify({ fires: [shot(160), shot()] }).tags[0].oneShotOneKill, true);
  assert.equal(classify({ fires: [shot(), shot()] }).result.associated, 0);
  assert.equal(classify({ fires: [shot(200, "weapon_deagle")] }).result.associated, 0);
  assert.notEqual(classify({ fires: [shot(150, "unrecognized"), shot()] }).tags[0].oneShotOneKill, true);
});
test("past own target damage, unknown lethal health, collateral or shotgun cannot qualify", () => {
  assert.notEqual(classify({ hurts: [hurt({ tick: 110, dmg_health: 30, health: 70 }), hurt()] }).tags[0].oneShotOneKill, true);
  assert.equal(classify({ hurts: [hurt({ health: null })] }).result.associated, 0);
  const collateral = classify({ events: [death(), death({ user_steamid: "33" })],
    hurts: [hurt(), hurt({ user_steamid: "33" })] });
  assert.equal(collateral.result.associated, 2);
  assert.ok(collateral.tags.every((t) => t.oneShotOneKill !== true));
  assert.notEqual(classify({ events: [death({ weapon: "nova" })], fires: [shot(200, "nova")],
    hurts: [hurt({ weapon: "nova" })] }).tags[0].oneShotOneKill, true);
  assert.notEqual(classify({ rounds: [] }).tags[0].oneShotOneKill, true);
});
test("teammate damage or an unrelated old shot outside the window do not claim full-health", () => {
  const { tags } = classify({ fires: [shot(120), shot()], hurts: [hurt({ tick: 150,
    attacker_steamid: "44", dmg_health: 90, health: 10 }), hurt({ dmg_health: 10 })] });
  assert.equal(tags[0].oneShotOneKill, true);
});
test("fast angular sweep across wrap immediately preceding lethal shot is flick", () => {
  const rows = [row(195, 160), row(196, 170), row(197, -176), row(198, -166), row(199, -160), row(200, -160)];
  assert.equal(classify({ rows }).tags[0].flick, true);
  assert.ok(angle({ yaw: 179, pitch: 0 }, { yaw: -179, pitch: 0 }) < 2.01);
});
test("small wrap, gradual turn, missing/dead samples, post-shot motion, earlier fire are not flicks", () => {
  assert.notEqual(classify({ rows: [row(198, 178), row(199, 179), row(200, -179)] }).tags[0].flick, true);
  const gradual = Array.from({length: 13}, (_, i) => row(188+i, 4*i));
  assert.notEqual(classify({ rows: gradual }).tags[0].flick, true);
  assert.notEqual(classify({ rows: [row(193, 0), row(198, 40), row(200, 80)] }).tags[0].flick, true);
  assert.notEqual(classify({ rows: [row(198, 0), row(199, 30, { is_alive: false }), row(200, 60)] }).tags[0].flick, true);
  assert.notEqual(classify({ rows: [row(198, 0), row(199, 0), row(200, 0), row(201, 60)] }).tags[0].flick, true);
  assert.notEqual(classify({ rows: [row(195, 0), row(196, 20), row(197, 50), row(198, 50), row(199, 50)],
    fires: [shot(195), shot()] }).tags[0].flick, true);
});
test("airborne needs exact alive normal movement off-ground flags, not Z or missing fields", () => {
  assert.equal(classify({ rows: [row(200, 0, { [FLAGS]: 0 })] }).tags[0].airborne, true);
  assert.equal(classify({ rows: [row(200, 0, { Z: 9999 })] }).tags[0].airborne, false);
  assert.equal(classify({ rows: [row(200, 0, { [FLAGS]: null })] }).tags[0].airborne, false);
  assert.equal(classify({ rows: [row(200, 0, { [FLAGS]: 0, move_type: 9 })] }).tags[0].airborne, false);
  assert.equal(classify({ rows: [row(199, 0, { [FLAGS]: 0 })] }).tags[0].airborne, false);
});
test("missing tick parser fields or failed reads never invent view or ground facts", () => {
  const d = death();
  markHighlights([d], [hurt()], [shot()], [round], () => { throw new Error("old demo"); });
  assert.equal(d.fraglight_highlight.oneShotOneKill, true);
  assert.equal(d.fraglight_highlight.flick, false);
  assert.equal(d.fraglight_highlight.airborne, false);
});
test("unknown IDs and team deaths do not get new evidence tags", () => {
  assert.equal(classify({ events: [death({ user_steamid: "0" })] }).result.associated, 0);
  assert.equal(classify({ events: [death({ user_team_num: 2 })] }).result.associated, 0);
});

test("adjacent tick association works; still requires a genuine lethal hurt", () => {
  const x = classify({ fires: [shot(199)], rows: [row(199, 0, { [FLAGS]: 0 })] });
  assert.equal(x.tags[0].oneShotOneKill, true);
  assert.equal(x.tags[0].airborne, true);
  assert.equal(classify({ fires: [shot(197)] }).result.associated, 0);
  assert.equal(classify({ hurts: [hurt({ health: 1 })] }).result.associated, 0);
});

test("two rapid verified one-taps are independent, but a miss after previous kill rejects second", () => {
  const events = [death({ tick: 180 }), death({ user_steamid: "33" })];
  const hurts = [hurt({ tick: 180 }), hurt({ user_steamid: "33" })];
  const pair = classify({ events, hurts, fires: [shot(180), shot(200)] });
  assert.deepEqual(pair.tags.map((t) => t.oneShotOneKill),[true,true]);
  const miss = classify({ events, hurts, fires: [shot(180), shot(190), shot(200)] });
  assert.equal(miss.tags[0].oneShotOneKill,true);
  assert.notEqual(miss.tags[1].oneShotOneKill,true);
});
test("prior ambiguous collateral is not a boundary; prior own damage still rejects finishing shot", () => {
  const events = [death({ tick: 180 }), death({ tick: 180, user_steamid: "44" }), death({ user_steamid: "33" })];
  const hurts = [hurt({ tick: 180 }), hurt({ tick: 180, user_steamid: "44" }), hurt({ user_steamid: "33" })];
  assert.notEqual(classify({ events, hurts, fires: [shot(180), shot(200)] }).tags[2].oneShotOneKill,true);
  const twoEvents = [death({ tick: 180 }), death({ user_steamid: "33" })];
  const taggedEarlier = [hurt({ tick: 110, user_steamid: "33", health: 70, dmg_health: 30 }), ...[hurts[0],hurts[2]]];
  assert.notEqual(classify({ events: twoEvents, hurts: taggedEarlier, fires: [shot(180),shot(200)] }).tags[1].oneShotOneKill,true);
});

test("a sampled rapid snap of >=25 degrees with peak >=350 dps qualifies, ordinary tracking does not", () => {
  // 25.0 degrees in eight ticks, with peak 5.7 degrees/tick = 364.8 dps.
  const steps = [0,2,5,9,14.7,18.9,21.9,23.9,25.1];
  assert.equal(classify({ rows: steps.map((yaw,i)=>row(192+i,yaw)) }).tags[0].flick,true);
  // Same net angle over the same time but a uniform ~201 dps movement.
  const steady = Array.from({length:9},(_,i)=>row(192+i,i*25.1/8));
  assert.notEqual(classify({ rows: steady }).tags[0].flick,true);
  // A fast but tiny corrective movement does not meet the displacement test.
  assert.notEqual(classify({ rows:[row(198,0),row(199,8),row(200,15)] }).tags[0].flick,true);
  // Real-like runner-up displacement 17.8 degrees remains negative even
  // with a fast angular step, rather than lowering the net-angle criterion.
  const short = [0,0,1,2,8,16,17.8,17.8,17.8];
  assert.notEqual(classify({ rows: short.map((yaw,i)=>row(192+i,yaw)) }).tags[0].flick,true);
});

test("Frag Score observes shot events rather than pellet count and misses only in bounded engagement", () => {
  const d=death();
  markHighlights([d], [hurt({tick:160,dmg_health:30,health:70}),hurt()], [shot(140),shot(160),shot(180),shot()], [round], ()=>[]);
  assert.deepEqual(d.fraglight_score.engagement,{shots:4,hits:2,misses:2});
  const pellets=death({weapon:"nova"});
  markHighlights([pellets], [hurt({weapon:"nova",tick:160,dmg_health:6,health:94}),hurt({weapon:"nova",tick:160,dmg_health:10,health:84}),hurt({weapon:"nova"})],
      [shot(160,"nova"),shot(200,"nova")],[round],()=>[]);
  assert.deepEqual(pellets.fraglight_score.engagement,{shots:2,hits:2,misses:0});
  const noRound=death();
  markHighlights([noRound],[hurt()],[shot()],[],()=>[]);
  assert.equal(noRound.fraglight_score.engagement,null);
});
test("Frag Score resets at earlier kill, other victim and gaps; ambiguous shots unknown",()=>{
  const early=death({tick:160}),later=death({user_steamid:"33"});
  markHighlights([early,later],[hurt({tick:160}),hurt({user_steamid:"33"})],
    [shot(140),shot(160),shot(180),shot()],[round],()=>[]);
  assert.deepEqual(later.fraglight_score.engagement,{shots:2,hits:1,misses:1});
  const targetSwitch=death();
  markHighlights([targetSwitch],[hurt({tick:175,user_steamid:"33",health:80,dmg_health:20}),hurt()],
    [shot(140),shot(175),shot()],[round],()=>[]);
  assert.deepEqual(targetSwitch.fraglight_score.engagement,{shots:1,hits:1,misses:0});
  const gap=death({tick:400});
  markHighlights([gap],[hurt({tick:400})],[shot(250),shot(400)],[round],()=>[]);
  assert.deepEqual(gap.fraglight_score.engagement,{shots:1,hits:1,misses:0});
  const uncertain=death();
  markHighlights([uncertain],[hurt()],[shot(160),shot(161),shot()],[round],()=>[]);
  assert.equal(uncertain.fraglight_score.engagement,null);
});
test("Frag Score known negative motion requires full lookback; sparse positive flick remains supported",()=>{
  const d=death(), full=Array.from({length:13},(_,i)=>row(188+i,0));
  markHighlights([d],[hurt()],[shot()],[round],()=>full);
  assert.deepEqual(d.fraglight_score.motion,{detected:false});
  assert.equal(d.fraglight_score.airborne,false);
  assert.equal(d.fraglight_score.view.tick,200);
  markHighlights([d],[hurt()],[shot()],[round],()=>[row(198,0),row(199,0),row(200,0)]);
  assert.equal(d.fraglight_score.motion,null);
  markHighlights([d],[hurt()],[shot()],[round],()=>[row(195,160),row(196,170),row(197,-176),row(198,-166),row(199,-160),row(200,-160)]);
  assert.equal(d.fraglight_score.motion.detected,true);
  assert.ok(d.fraglight_score.motion.angle>=25);
  assert.ok(d.fraglight_score.motion.peak>=350);
});

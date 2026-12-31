// FRAGLIGHT_THUMB_CAMERA_R9: read-only native POV reference samples.
function collect(P, demo, requests) {
  if (!Array.isArray(requests) || !requests.length || requests.length > 96 || requests.some(r => !/^\d{17}$/.test(r.player) || !Number.isSafeInteger(r.tick) || r.tick < 1)) throw Error('Invalid thumbnail requests');
  const deaths = P.parseEvent(demo, 'player_death', [], []);
  const ticks = [...new Set(requests.flatMap(r => Array.from({length:49}, (_, i) => Math.max(0, r.tick+i-24))))].sort((a,b)=>a-b);
  const rows = P.parseTicks(demo, ['X','Y','Z','pitch','yaw','game_time','duck_amount','is_alive'],ticks);
  return requests.map(({player,tick}) => {
    if (!deaths.some(e => e.tick===tick && String(e.attacker_steamid)===player && String(e.user_steamid)!==player)) throw Error('Requested kill is not in this demo');
    const near=rows.filter(r=>Math.abs(r.tick-tick)<=24 && r.is_alive && /^\d{17}$/.test(String(r.steamid)) && [r.X,r.Y,r.Z,r.pitch,r.yaw,r.game_time,r.duck_amount].every(Number.isFinite));
    const ref=near.filter(r=>String(r.steamid)===player && Math.abs(r.tick-tick)<=4);
    if(ref.length<3) throw Error('Missing selected player camera reference');
    const offset=Math.round((ref[0].game_time-ref[0].tick/64)*64)/64;
    if(ref.some(r=>Math.abs(r.game_time-r.tick/64-offset)>0.003)) throw Error('Unstable demo game-time reference');
    return {player,tick,offset,samples:near.map(r=>({player:String(r.steamid),tick:r.tick,eye:[r.X,r.Y,r.Z+64-18*Math.min(1,Math.max(0,r.duck_amount))],pitch:r.pitch,yaw:r.yaw}))};
  });
}
module.exports={collect};
if(require.main===module){try {console.log(JSON.stringify(collect(require('@laihoe/demoparser2'),process.argv[2],JSON.parse(process.argv[3]))));}catch(e){console.error(String(e.message||e));process.exitCode=1;}}

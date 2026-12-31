const {collect}=require('../thumbcam.cjs');
const assert=require('node:assert/strict');
const player='76561198000000000', other='76561198000000001', tick=1000;
const P={parseEvent:()=>[{tick,attacker_steamid:player,user_steamid:other}],parseTicks:(_d,_p,ticks)=>ticks.flatMap(t=>[player,other].map((id,i)=>({steamid:id,tick:t,X:100*i,Y:0,Z:20,pitch:0,yaw:90,game_time:123+t/64,duck_amount:0,is_alive:true})))};
const [proof]=collect(P,'unused',[{player,tick}]);assert.equal(proof.offset,123);assert.equal(proof.samples.length,98);assert.deepEqual(proof.samples[0].eye,[0,0,84]);
assert.throws(()=>collect(P,'unused',[{player:other,tick}]),/not in this demo/);
assert.throws(()=>collect({...P,parseTicks:()=>[]},'unused',[{player,tick}]),/Missing/);
console.log('thumbnail camera reference fixtures passed');

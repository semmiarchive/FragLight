const test=require("node:test");
const assert=require("node:assert/strict");
const {collectDefuseSpans,readDefuseEvents}=require("../defuse-spans.cjs");
const begin=(id,tick,haskit)=>({event_name:"bomb_begindefuse",user_steamid:id,tick,haskit});
const end=(id,tick)=>({event_name:"bomb_defused",user_steamid:id,tick});
const abort=(id,tick)=>({event_name:"bomb_abortdefuse",user_steamid:id,tick});
const state=(id, spans, missing=[]) => (_props,ticks)=>ticks.filter(t=>!missing.includes(t)).map(t=>({
  tick:t,steamid:id,is_defusing:spans.some(([a,b])=>a<=t&&t<b)
}));
const span=(id,start,end)=>({id,start,end});
test("exact 5s and 10s completions (no additional tick scan)",()=>{
  const rows=[begin("a",10,true),end("a",330),begin("b",400,false),end("b",1040)];
  assert.deepEqual(collectDefuseSpans(rows,[],()=>{throw Error("should not scan")}),[span("a",10,330),span("b",400,1040)]);
});
test("explicit abort, duplicate start and later completion",()=>{
  assert.deepEqual(collectDefuseSpans([end("a",420),begin("a",100,true),begin("a",10,true),begin("a",10,true),abort("a",75)]),
    [span("a",10,75),span("a",100,420)]);
});
test("missing aborts: measured state ends before subsequent starts",()=>{
  const rows=[begin("a",71742,true),begin("a",71815,true),begin("a",71913,true),end("a",72233)];
  let calls=0;
  assert.deepEqual(collectDefuseSpans(rows,[],(props,ticks)=>{
    calls++;assert.deepEqual(props,["is_defusing"]);
    return state("a",[[71742,71745],[71815,71822],[71913,72233]])(props,ticks);
  }),[span("a",71742,71745),span("a",71815,71822),span("a",71913,72233)]);
  assert.equal(calls,1);
});
test("unknown state, missing IDs and incomplete starts never create guessed spans",()=>{
  const rows=[end("x",100),begin(null,110,true),begin("0",120,true),abort("0",123),begin("a",200,true)];
  assert.deepEqual(collectDefuseSpans(rows),[]);
  assert.deepEqual(collectDefuseSpans(rows,[],state("b",[[200,520]])),[]);
  assert.deepEqual(collectDefuseSpans(rows,[],state("a",[[200,900]],[220])),[]);
});
test("other player's completion cannot be used as first POV's endpoint",()=>{
  assert.deepEqual(collectDefuseSpans([begin("a",10,true),begin("b",60,true),end("b",380)]),[span("b",60,380)]);
  assert.deepEqual(collectDefuseSpans([begin("a",10,true),begin("b",60,true),end("b",380)],[],state("a",[[10,50]])),
    [span("a",10,50),span("b",60,380)]);
});
test("round boundary/death only cuts an observed continuous attempt",()=>{
  const rows=[begin("a",10,true),{event_name:"round_start",tick:60},begin("a",100,true)];
  const deaths=[{tick:140,user_steamid:"a"}];
  assert.deepEqual(collectDefuseSpans(rows,deaths),[]);
  assert.deepEqual(collectDefuseSpans(rows,deaths,state("a",[[10,60],[100,140]],[60,140])),
    [span("a",10,60),span("a",100,140)]);
});
test("abnormal completion duration requires observed evidence",()=>{
  assert.deepEqual(collectDefuseSpans([begin("a",10,true),end("a",500)]),[]);
  assert.deepEqual(collectDefuseSpans([begin("a",10,true),end("a",500)],[],state("a",[[10,13]])),[span("a",10,13)]);
});
test("unsupported combined reader falls back per event, isolates failures",()=>{
  const actual=readDefuseEvents("fixture",()=>{throw Error("unsupported")},(_file,name)=>{
    if(name==="bomb_begindefuse")return[{tick:10,user_steamid:"a",haskit:true}];
    if(name==="bomb_defused")return[{tick:330,user_steamid:"a"}];
    throw Error("not available");
  });
  assert.deepEqual(collectDefuseSpans(actual),[span("a",10,330)]);
});

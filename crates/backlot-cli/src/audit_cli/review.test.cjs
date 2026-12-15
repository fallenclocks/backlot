// Run with node --test review.test.cjs. No browser or external packages needed.
const assert = require("node:assert/strict");
const test = require("node:test");
const fs = require("node:fs");
const vm = require("node:vm");

function review(buildScenes,reference) {
  const labels=[], points=[], pending=new Set();
  const gradient = {addColorStop(_,color) {
    assert.match(color,/^#(?:[\da-f]{4}|[\da-f]{6})$/i);
  }};
  const ctx = new Proxy({
    createLinearGradient:()=>gradient, createRadialGradient:()=>gradient,
    fillText:t=>labels.push(t), arc:(x,y,r)=>points.push([x,y,r])
  },{get:(o,key)=>o[key] ?? (()=>{})});
  const element = ()=>({
    children:[], style:{}, dataset:{}, classList:{toggle(){}},
    append(e){this.children.push(e)}, replaceChildren(){this.children=[]},
    setAttribute(k,v){this[k]=String(v)}, getAttribute(k){return this[k]},
    querySelector:element, getBoundingClientRect:()=>({bottom:400})
  });
  const nodes = Object.fromEntries([...fs.readFileSync(__dirname+"/review.html","utf8")
    .matchAll(/id="([^"]+)"/g)].map(m=>[m[1],element()]));
  nodes.views.children=Array.from({length:4},element);
  const canvas={clientWidth:390,clientHeight:420,getContext:()=>ctx,getBoundingClientRect:()=>({bottom:420})};
  const actor={p:Array.from({length:17},(_,i)=>[100*i,0,1000*i]),q:Array(5).fill([0,0,0,100000])};
  const frames=[0,1,2].map(tick=>({time:tick,clip:tick?tick-1:null,tick,actors:[actor]}));
  const pass={passed:true,roles:["a"],frames:[frames[1],frames[2]],issues:[],checks:[],flags:[]};
  const check={id:"foot",kind:"plant",unit:"mm",tick:1,measured:100,threshold:5,
    passed:false,issue:"drift",witness_m:[[0,0,0],[.1,0,0]]};
  const fail={...pass,passed:false,frames,issues:["drift"],checks:[check]};
  nodes.data.textContent=JSON.stringify({fps:60,stage1:false,reference,scenes:buildScenes(pass,fail,frames)});
  const sandbox={
    document:{createElement:element,getElementById:id=>nodes[id],querySelector:()=>canvas,querySelectorAll:()=>[],addEventListener(name,fn){nodes[name]=fn}},
    ResizeObserver:class {constructor(fn){this.observe=fn}},devicePixelRatio:1,performance,
    requestAnimationFrame(fn){const id={fn};pending.add(id);return id},
    cancelAnimationFrame:id=>pending.delete(id)
  };
  vm.runInNewContext(fs.readFileSync(__dirname+"/review.js","utf8"),sandbox);
  return {nodes,labels,points,pending,ctx,sandbox};
}

test("review draws the exact failed pose and keeps time across rigs",()=>{
  const {nodes,labels,points,pending}=review((pass,fail)=>[{pairs:[pass]},{pairs:[pass,fail]}]);
  assert.equal(nodes.scene.selectedIndex,1);
  assert.equal(nodes.pair.selectedIndex,1);
  assert.equal(nodes.scrub.value,1);
  assert.equal(nodes.issues.children.length,0);
  assert.ok(labels.includes("100 mm"));
  const [a,b]=points.slice(-2);
  assert.deepEqual([a[2],b[2]],[5,3.5]);
  assert.ok(Math.hypot(a[0]-b[0],a[1]-b[1])>5);
  nodes.prev.onclick();
  assert.match(nodes.time.textContent,/Alignment/);
  nodes.checks.children[0].onclick();
  assert.equal(nodes.scrub.value,1);
  for(const view of nodes.views.children) view.onclick();
  nodes.next.onclick();
  nodes.play.onclick(); nodes.play.onclick(); nodes.play.onclick();
  assert.equal(pending.size,1);
  nodes.scrub.oninput({target:{value:2}});
  nodes.pair.selectedIndex=0; nodes.pair.onchange();
  assert.equal(pending.size,0);
  assert.equal(nodes.scrub.value,1);
  assert.match(nodes.time.textContent,/Clip 1\.000/);
});

test("compare the same contact at clip time before jumping to the other peak",()=>{
  const {nodes,labels,points}=review((pass,fail,frames)=>{
    const gap={id:"reach",kind:"contact",role:"initiator",bone:"SKEL_L_ForeArm",
      other_role:"target",other_bone:"SKEL_RHand",sample_count:12,at_sec:0,
      witness_m:[[0,0,1],[.03,.04,.6585]],passed:false,tick:1,unit:"mm",threshold:80,measured:345.14};
    const other={...gap,passed:true,tick:2,at_sec:1,measured:12,witness_m:[[0,0,1],[0,0,1.012]]};
    return [{pairs:[{...fail,checks:[gap]},{...pass,frames:frames.map(f=>({...f,time:f.time+1})),
      checks:[{...other,id:"other",tick:1},other]}]}];
  });
  const row=nodes.checks.children[0];
  assert.match(row.title,/reach/);
  assert.equal(row.children[0].textContent,"0 s");
  assert.match(row.children[1].textContent,/Initiator · Left forearm ↔ Target · Right hand/);
  assert.match(row.children[2].textContent,/50 mm horizontal · Target 341.5 mm below · 12 samples/);
  nodes.pair.selectedIndex=1;
  nodes.pair.onchange();
  assert.equal(nodes.scrub.value,1);
  const match=nodes.checks.children[1];
  assert.equal(match.getAttribute("aria-pressed"),"true");
  assert.match(match.children[2].textContent,/Target 12 mm above/);
  assert.ok(!labels.includes("12 mm"));
  match.onclick();
  assert.equal(nodes.scrub.value,2);
  assert.ok(labels.includes("12 mm"));
  assert.deepEqual(points.slice(-2).map(p=>p[2]),[5,3.5]);
});

test("scenes without checks use scene time and support stepping",()=>{
  const {nodes}=review((pass,fail,frames)=>[{pairs:[{...pass,frames:frames.map(f=>({...f,clip:null}))}]}]);
  assert.equal(nodes.checkSection.hidden,true);
  nodes.keydown({key:"ArrowRight",target:{matches:()=>false},preventDefault(){}});
  assert.equal(nodes.time.textContent,"Scene 1.000 s");
});

test("solved wrist rotations drive both palms and thumbs independently of elbows",()=>{
  const {sandbox}=review(pass=>[{pairs:[pass]}]);
  const strokes=[];
  sandbox.capture=(a,b,r)=>strokes.push({a,b,r});
  vm.runInNewContext(`
    // Front projection with depth retained. Both forearms point up.
    yaw=0; pitch=0; fit();
    scale=1; offsetX=offsetY=0;
    segment=capture;
    const pose=frames[0].actors[0];
    pose.p[6]=[-1,0,0]; pose.p[7]=[-1,0,.3];
    pose.p[9]=[1,0,0]; pose.p[10]=[1,0,.3];
    // L rotates +90 around Z, R rotates +90 around Y.
    pose.q[3]=[0,0,70711,70711];
    pose.q[4]=[0,70711,0,70711];
    const parts=[];
    mannequin(pose,0,parts);
    parts.forEach(part=>part.paint());
  `,sandbox);
  const ends=r=>strokes.filter(s=>s.r===r).map(s=>Array.from(s.b,n=>+n.toFixed(4)));
  // Screen axes are X, -Z and camera depth -Y.
  assert.deepEqual(ends(.04),[[-1,-.3,-.147],[1,-.447,0]]);
  assert.deepEqual(ends(.018),[[-.955,-.3,-.0838],[1,-.3838,.045]]);
});

function scenes(pass,fail,frames) {
  return [{pack:"p",scene:"s",pairs:[{...fail,a:"A",b:"B",
    frames:[frames[0],{...frames[1],clip:.55},frames[2]]}]}];
}
function previous() {
  const ref=JSON.parse(review(scenes).nodes.data.textContent);
  ref.fps=30;
  const p=ref.scenes[0].pairs[0];
  p.frames=[.1,.24,.54,1].map((clip,tick)=>({...p.frames[1],clip,tick,time:clip}));
  Object.assign(p.checks[0],{measured:3,threshold:4,at_sec:.24});
  return ref;
}
function open(nodes,ref) {
  const html=typeof ref==="string"?ref:'<script id="data" type="application/json">'+JSON.stringify(ref)+'</script><script>throw Error()</script>';
  return nodes.referenceFile.onchange({target:{files:[{name:"local.html",size:html.length,text:async()=>html}]}});
}
test("ghost follows positive clip time across frame rates and leaves transport unchanged",async()=>{
  const {nodes,points,pending}=review(scenes);
  const time=nodes.time.textContent;
  nodes.play.onclick();
  points.length=0;
  await open(nodes,previous());
  assert.match(nodes.ghostTime.textContent,/0\.54 s · nearest/);
  assert.match(nodes.referenceCheck.textContent,/Current peak 100 mm at T1 · limit 5 mm\nReference peak 3 mm at 0.24 s · limit 4 mm/);
  const both=points.length;
  points.length=0;
  const comparison=nodes.referenceCheck.textContent;
  nodes.ghost.onclick();
  assert.equal(nodes.referenceCheck.textContent,comparison);
  assert.ok(points.length>0 && points.length<both);
  assert.equal(nodes.ghostTime.textContent,"");
  nodes.ghost.onclick();
  assert.equal(nodes.time.textContent,time);
  assert.equal(pending.size,1);
  nodes.prev.onclick();
  assert.equal(nodes.ghostTime.textContent,"");
  nodes.clearReference.onclick();
  nodes.next.onclick();
  assert.equal(nodes.ghostTime.textContent,"");
});
test("embedded reference checks ordered identity, duration, and check units",()=>{
  const ref=previous(), s=ref.scenes[0], p=s.pairs[0];
  assert.match(review(scenes,ref).nodes.ghostTime.textContent,/0\.54/);
  p.checks[0].unit="deg";
  assert.match(review(scenes,ref).nodes.referenceCheck.textContent,/No matching/);
  for (const [obj,key,v] of [[ref,"stage1",true],[s,"pack","x"],[s,"scene","x"],[p,"a","B"],[p,"b","A"],[p,"roles",["b"]],[p.frames.at(-1),"clip",1.01]]) {
    const old=obj[key]; obj[key]=v;
    const {nodes}=review(scenes,ref);
    assert.equal(nodes.ghost.hidden,true);
    assert.equal(nodes.ghostTime.textContent,"");
    obj[key]=old;
  }
});
test("rejects missing, oversized, malformed and old reviews while current player stays usable",async()=>{
  const {nodes}=review(scenes);
  let read=false;
  await nodes.referenceFile.onchange({target:{files:[{size:100000000,text(){read=true}}]}});
  assert.equal(read,false);
  await nodes.referenceFile.onchange({target:{files:[]}});
  assert.match(nodes.referenceStatus.textContent,/Choose/);
  for (const bad of ["<script>{}</script>",'<script id="data" type="application/json">{"fps":1e999}</script>',"bad JSON"]) {
    await open(nodes,bad);
    assert.match(nodes.referenceStatus.textContent,/Cannot open/);
  }
  const ref=previous(), f=ref.scenes[0].pairs[0].frames[0];
  for (const [obj,key,v] of [[f,"clip","1"],[f,"actors",[]],[f.actors[0],"p",[]],[f.actors[0],"q",f.actors[0].q.slice(0,3)]]) {
    const old=obj[key]; obj[key]=v;
    await open(nodes,ref);
    assert.match(nodes.referenceStatus.textContent,/Cannot open/);
    obj[key]=old;
  }
  nodes.next.onclick();
  assert.equal(nodes.scrub.value,2);
});

test("hold jumps keep the first witness distinct from the peak and older checks",()=>{
  const {nodes,labels,points}=review((pass,fail)=>{
    const c={...fail.checks[0],tick:2,at_sec:1,window_sec:[0,1],sample_count:10,
      over_limit_samples:3,first_excess:{tick:1,at_sec:.25,measured:8,witness_m:[[0,0,0],[.008,0,0]]}};
    return [{pairs:[{...fail,frames:fail.frames.map(f=>f.tick===1?{...f,clip:.25}:f),checks:[c]},fail]}];
  });
  const [peak,first]=nodes.checks.children;
  assert.match(peak.children[2].textContent,/Worst · Horizontal drift 100 mm · limit 5 mm · Hold 0–1 s · 3 \/ 10 observed over limit/);
  assert.equal(first.children[0].textContent,"0.25 s");
  const distance=()=>Math.hypot(...points.at(-1).slice(0,2).map((v,i)=>v-points.at(-2)[i]));
  const full=distance();
  first.onclick();
  assert.equal(nodes.scrub.value,1);
  assert.equal(first.getAttribute("aria-pressed"),"true");
  assert.equal(peak.getAttribute("aria-pressed"),"false");
  assert.ok(labels.includes("8 mm"));
  assert.ok(Math.abs(distance()/full-.08)<1e-5);
  peak.onclick();
  assert.equal(nodes.scrub.value,2);
  assert.equal(distance(),full);
  nodes.pair.selectedIndex=1;
  nodes.pair.onchange();
  assert.equal(nodes.checks.children.length,1);
  assert.doesNotMatch(nodes.checks.children[0].children[2].textContent,/Hold|Worst|over limit/);
});

test("solver summary separates observed limits, skips and independent checks",()=>{
  const fit={role:"Ana",other_role:"Bo",hold_samples:7,limit_mm:20,cap_samples:2,reach_samples:1,
    skipped_layer:2,skipped_pose:0,skipped_solve:1,worst:{clip_time_sec:.5,reason:"cap_and_reach",
      initial_gap_mm:45,requested_mm:22.5,actual_mm:[20,19],residual_mm:6,reach_limited:[false,true],capped:true}};
  const {nodes}=review(pass=>[{pairs:[{...pass,paired_fit:fit},
    {...pass,paired_fit:{...fit,hold_samples:3,worst:null}},
    {...pass,paired_fit:{...fit,cap_samples:0,reach_samples:0,worst:{...fit.worst,reason:"matched",residual_mm:.0001}}},pass]}]);
  const summary=()=>nodes.fit.children.map(e=>e.textContent).join(" ");
  assert.match(summary(),/Skipped · 2 layer · 1 solve/);
  assert.match(summary(),/4 \/ 7 hold samples solved · Cap and reach limited · 6 mm remaining at 0.5 s/);
  assert.match(summary(),/2 capped at 20 mm per arm · 1 reach limited/);
  assert.match(summary(),/requested 22.5 mm per arm Ana moved 20 mm · Bo moved 19 mm \(reach limit\)/);
  assert.match(nodes.count.textContent,/Independent FK checks/);
  const select=i=>{nodes.pair.selectedIndex=i; nodes.pair.onchange()};
  select(1);
  assert.match(summary(),/No observed hold solves/);
  assert.doesNotMatch(summary(),/0 mm|0 hold solves/);
  select(2);
  assert.match(summary(),/Matched · 0.00010 mm/);
  assert.doesNotMatch(summary(),/requested/);
  select(3);
  assert.equal(nodes.fit.hidden,true);
  assert.equal(summary(),"");
});

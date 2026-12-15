"use strict";
const $ = id => document.getElementById(id);
const data = JSON.parse($("data").textContent);
const canvas = document.querySelector("canvas"), ctx = canvas.getContext("2d");
const colors = ["#62e3d0","#ffac69","#9ab8ff","#df99ff"];
const tint = i => colors[i % colors.length];
const clamp = (v,a,b) => Math.max(a, Math.min(v,b));
const add = (a,b) => a.map((v,i) => v + b[i]);
const mul = (a,n) => a.map(v => v*n);
const mix = (a,b,t) => add(mul(a,1-t),mul(b,t));
const cross = ([a,b,c],[x,y,z]) => [b*z-c*y,c*x-a*z,a*y-b*x];
const dot = (a,b) => a[0]*b[0]+a[1]*b[1]+a[2]*b[2];
function rotate(q,v) {
  const u = mul(q.slice(0,3),.00001);
  const t = mul(cross(u,v),2);
  return add(v,add(mul(t,q[3]*.00001),cross(u,t)));
}
let pair, frames, frame = 0, playing = false, cursor = 0, last = 0;
let yaw = 0, pitch = 0, close = false, w = 0, h = 0, scale = 1;
let right, up, eye, offsetX, offsetY, floorCenter;
const views = Array.from($("views").children);
function preset(i) {
  yaw = [.48,-.94,Math.PI/2,-1.02][i];
  pitch = [.08,.31,.04,.24][i];
  close = i === 3;
  views.forEach((v,j) => v.setAttribute("aria-pressed", i === j));
  fit();
}
views.forEach((button,i) => button.onclick = () => preset(i));
function project(p) {
  return [offsetX+scale*dot(p,right), offsetY-scale*dot(p,up), dot(p,eye)];
}
function fit() {
  if (!frames || w<45 || h<55) return;
  const x = Math.sin(yaw), y = Math.cos(yaw), z = Math.sin(pitch), c = Math.cos(pitch);
  eye = [x*c,-y*c,z];
  right = [y,x,0];
  up = cross(eye,right);
  let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity, center;
  // One fixed fit over the whole take keeps the camera steady across steps.
  for (const f of frames) for (const actor of f.actors) {
    center ??= actor.p[0];
    for (let i=0; i<actor.p.length; i++) {
      if (close && (i < 2 || i > 10)) continue;
      const p = actor.p[i], a = dot(p,right), b = dot(p,up);
      minX = Math.min(minX,a); maxX = Math.max(maxX,a);
      minY = Math.min(minY,b); maxY = Math.max(maxY,b);
    }
  }
  if (center) {
    floorCenter = center.map(v => Math.round(v*2)/2);
    scale = Math.min((w-42)/(maxX-minX+.42),(h-54)/(maxY-minY+.43));
    offsetX = w/2 - scale*(maxX+minX)/2;
    offsetY = h/2 + scale*((maxY+minY)/2+.035)-7;
  }
  draw();
}
function line(a,b,color,width) {
  ctx.beginPath(); ctx.moveTo(a[0],a[1]); ctx.lineTo(b[0],b[1]);
  ctx.strokeStyle = color; ctx.lineWidth = width; ctx.stroke();
}
function floor(actors) {
  const [x,y] = floorCenter;
  for (let i=-24; i<=24; i++) {
    const color = i%2 ? "#bac9e513" : "#bac9e526";
    line(project([x+i/2,y-12,0]),project([x+i/2,y+12,0]),color,1);
    line(project([x-12,y+i/2,0]),project([x+12,y+i/2,0]),color,1);
  }
  for (const actor of actors) {
    for (const i of [13,16]) {
      const [a,b] = project([...actor.p[i].slice(0,2),0]);
      ctx.save(); ctx.translate(a,b); ctx.scale(.27*scale,.06*scale);
      const g = ctx.createRadialGradient(0,0,0,0,0,1);
      g.addColorStop(0,"#0007"); g.addColorStop(1,"#0000");
      ctx.fillStyle=g; ctx.fillRect(-1,-1,2,2); ctx.restore();
    }
  }
}
function shade(color,n) {
  // Shaded joint colors pass back through the lighting code. Keep all colors
  // in six-digit hex, including highlights that saturate a channel.
  return "#" + color.slice(1).match(/../g).map(v =>
    clamp(Math.round(parseInt(v,16)*n),0,255).toString(16).padStart(2,"0")
  ).join("");
}
function ball(p,r,color) {
  const [x,y] = p;
  const g = ctx.createRadialGradient(x-.35*r,y-.42*r,r*.08,x,y,r);
  g.addColorStop(0,shade(color,1.2)); g.addColorStop(.42,color); g.addColorStop(1,shade(color,.48));
  ctx.beginPath(); ctx.arc(x,y,r,0,Math.PI*2);
  ctx.fillStyle=g; ctx.fill();
}
function segment(a,b,r,s,color) {
  const dx=b[0]-a[0], dy=b[1]-a[1], length=Math.hypot(dx,dy);
  if (length < .5) { ball(a,Math.max(r,s),color); return; }
  ctx.save(); ctx.translate(a[0],a[1]); ctx.rotate(Math.atan2(dy,dx));
  const radius = Math.max(r,s);
  const g = ctx.createLinearGradient(0,-radius,0,radius);
  const flip = dx-dy < 0;
  for (const [stop,k] of [[0,.62],[.24,1.12],[.5,.93],[.88,.56],[1,.4]]) {
    g.addColorStop(flip ? 1-stop : stop,shade(color,k));
  }
  ctx.fillStyle=g; ctx.beginPath();
  ctx.ellipse(0,0,r*.53,r,0,Math.PI/2,Math.PI*1.5);
  ctx.ellipse(length,0,s*.53,s,0,-Math.PI/2,Math.PI/2);
  ctx.closePath(); ctx.fill(); ctx.restore();
}
function mannequin(actor,index,queue,opacity=1) {
  const p = actor.p, color = tint(index), joint = shade(color,.56);
  const enqueue = (z,paint) => queue.push({z,paint});
  const limb = (a,b,r,s,c=color) => {
    const u=project(a), v=project(b);
    enqueue((u[2]+v[2])/2,()=>segment(u,v,r*scale,s*scale,c));
  };
  const socket = (a,r,c=joint) => {
    const u=project(a);
    enqueue(u[2]+r*.42,()=>ball(u,r*scale,c));
  };
  // Indices match BONES in review.rs. Only the display geometry extends
  // beyond tracked joints (head, palms and toe caps).
  limb(p[0],p[1],.105,.093,joint);
  limb(p[1],p[2],.106,.146);
  limb(p[2],mix(p[2],p[3],.64),.143,.065);
  limb(p[11],p[14],.087,.087);
  limb(mix(p[5],p[8],.18),mix(p[5],p[8],.82),.087,.087);
  limb(mix(p[2],p[3],.52),p[3],.068,.048,joint);
  limb(p[3],p[4],.046,.045,joint);
  for (let side=0; side<2; side++) {
    const i = 5+side*3, j = 11+side*3;
    socket(p[i],.059);
    limb(mix(p[i],p[i+1],.09),mix(p[i],p[i+1],.9),.056,.041);
    socket(p[i+1],.041);
    limb(mix(p[i+1],p[i+2],.09),mix(p[i+1],p[i+2],.93),.044,.028);
    socket(p[i+2],.031);
    // Scale palms with the rig. Wrist orientation drives the model, while
    // any measured marker uses its own authored hand-local offset.
    const wrist = p[i+2], forearm = Math.hypot(...add(wrist,mul(p[i+1],-1)));
    const length = Math.max(.12,.49*forearm);
    const hand = (t,y=0) => add(wrist,rotate(actor.q[3+side],[(side ? -1 : 1)*length*t,y,0]));
    limb(hand(0),hand(.49),.029,.041);
    limb(hand(.47),hand(1),.04,.024);
    limb(hand(.24),hand(.57,-.045),.018,.014);
    limb(mix(p[j],p[j+1],.07),mix(p[j],p[j+1],.89),.079,.053);
    socket(p[j+1],.052);
    limb(mix(p[j+1],p[j+2],.09),mix(p[j+1],p[j+2],.94),.055,.034);
    socket(p[j+2],.035);
    const foot = v => add(p[j+2],rotate(actor.q[side+1],v));
    limb(foot([0,.025,-.025]),foot([0,-.102,-.043]),.048,.034);
    limb(foot([0,-.093,-.042]),foot([0,-.178,-.05]),.036,.026);
  }
  const head = v => add(p[4],rotate(actor.q[0],v));
  const center = project(head([0,0,.035]));
  enqueue(center[2],()=>{
    const top = project(head([0,0,.07])), chin = project(head([0,-.013,-.019]));
    segment(top,chin,.093*scale,.073*scale,color);
    ball(top,.091*scale,color);
    // Fade each eye independently as it rolls around the silhouette.
    ctx.save();
    for (const side of [-1,1]) {
      const normal = rotate(actor.q[0],[side*.42,-.91,0]);
      ctx.globalAlpha = opacity*clamp(dot(normal,eye)*4,0,1);
      const at = x => project(head([x*side,-.079,.053]));
      segment(at(.018),at(.051),.011*scale,.009*scale,"#19313a");
      ball(at(.034),.005*scale,"#ecffff");
    }
    ctx.globalAlpha = opacity*clamp(dot(rotate(actor.q[0],[0,-1,0]),eye)*3,0,1);
    line(project(head([-.019,-.081,.006])),project(head([.019,-.081,.006])),joint,1.6);
    ctx.restore();
  });
  // Project the solved local -Y axis, including foreshortening during turns.
  const tip = project(head([0,-.31,.035]));
  const dx=tip[0]-center[0], dy=tip[1]-center[1], len=Math.hypot(dx,dy);
  if (len>1) enqueue(center[2]+.15,()=>{
    ctx.save();
    ctx.globalAlpha=opacity*.85*clamp((len/scale-.1)*9,0,1);
    ctx.translate(...center.slice(0,2)); ctx.rotate(Math.atan2(dy,dx));
    line([.096*scale,0],[len,0],color,1.8);
    for (const y of [-4,4]) line([len-7,y],[len,0],color,1.8);
    ctx.restore();
  });
}
const value = n => Number.isFinite(n) ? (n!==0 && Math.abs(n)<.001 ? n.toPrecision(2) : String(+n.toFixed(3))) : "—";
const measure = (c,n) => value(n)+(c.unit==="deg"?"°":" "+c.unit);
let selectedCheck;
function hasWitness(c) {
  return c?.witness_m?.length===2 && c.witness_m.every(p=>p?.length===3 && p.every(Number.isFinite));
}
function witnesses(tick) {
  // Show one dimension at a time when several checks share a pose.
  const visible = c => c?.tick===tick && hasWitness(c);
  const sample = c => visible(c) ? c : visible(c?.first_excess) ? c.first_excess : null;
  const check = sample(selectedCheck) ? selectedCheck : pair.checks.find(c=>!c.passed && sample(c));
  if (!check) return;
  const observed=sample(check);
  const [a,b]=observed.witness_m.map(project);
  const color=check.passed ? "#62e3d0" : "#ffce79";
  line(a,b,"#12171e",5); line(a,b,color,2);
  ball(a,5,color); ball(b,3.5,"#ffffff");
  const x=clamp((a[0]+b[0])/2,55,w-55), y=clamp(Math.min(a[1],b[1])-23,15,h-53);
  ctx.fillStyle="#101317"; ctx.fillRect(x-51,y-11,102,22);
  ctx.textAlign="center"; ctx.font="bold 12px monospace"; ctx.fillStyle=color;
  ctx.fillText(measure(check,observed.measured),x,y+4,96);
}
// Read only the review's JSON island. Never mount the imported document.
const maxReview = 64*1024*1024;
let reference, referenceName, referencePair, ghostVisible=true, request=0;
function parseReview(html) {
  const tag='<script id="data" type="application/'+'json">';
  const start=html.indexOf(tag), end=html.indexOf("</scr"+"ipt>",start+tag.length);
  if (start<0 || end<0 || html.length>maxReview || html.indexOf(tag,start+1)>=0)
    throw Error("Choose a Backlot review HTML with one data block.");
  try { return JSON.parse(html.slice(start+tag.length,end)); }
  catch { throw Error("The review contains invalid JSON."); }
}
function validateReference(ref) {
  const list=(a,max)=>Array.isArray(a) && a.length<=max;
  const name=s=>typeof s==="string" && s.length<=512;
  const vector=(v,n)=>list(v,n) && v.length===n && v.every(x=>Number.isInteger(x) && Math.abs(x)<=2147483647);
  const time=t=>Number.isFinite(t) && t>=0;
  const requireValid=(ok,msg)=>{ if (!ok) throw Error(msg); };
  requireValid(Number.isFinite(ref?.fps) && ref.fps>0 && typeof ref.stage1==="boolean" &&
    list(ref.scenes,512) && ref.scenes.length,"Missing review scenes or simulation settings.");
  let remaining=100000;
  for (const scene of ref.scenes) {
    requireValid(name(scene?.pack) && name(scene.scene) && list(scene.pairs,1024),"Invalid reference scene.");
    for (const p of scene.pairs) {
      requireValid(name(p?.a) && name(p.b) && list(p.roles,32) && p.roles.length && p.roles.every(name)
        && list(p.frames,remaining) && list(p.checks,4096),"Invalid or oversized reference pair.");
      remaining-=p.frames.length;
      for (const f of p.frames) {
        requireValid(time(f?.time) && Number.isSafeInteger(f.tick) && (f.clip===null || time(f.clip))
          && list(f.actors,p.roles.length) && f.actors.length===p.roles.length,"Invalid reference frame or clip time.");
        for (const a of f.actors) {
          requireValid(list(a?.p,17) && a.p.length===17 && a.p.every(v=>vector(v,3)),"Invalid reference joint positions.");
          requireValid(list(a.q,5) && a.q.length===5 && a.q.every(v=>vector(v,4) && Math.abs(Math.hypot(...v)-100000)<100),
            "Expected five valid rotations including wrists. Regenerate this review.");
        }
      }
      for (const c of p.checks) {
        requireValid(name(c?.id) && name(c.kind) && name(c.unit)
          && [c.role,c.bone,c.other_role,c.other_bone].every(v=>v==null || name(v))
          && [c.measured,c.threshold,c.at_sec,c.tick].every(v=>v==null || Number.isFinite(v)),
          "Invalid reference check.");
      }
    }
  }
  return {fps:ref.fps,stage1:ref.stage1,scenes:ref.scenes};
}
function matchReference() {
  referencePair=null;
  $("referenceCheck").textContent="";
  $("ghost").hidden=true;
  $("clearReference").hidden=!reference;
  const status=$("referenceStatus");
  if (!reference) { status.textContent=""; return; }
  const current=data.scenes[$("scene").selectedIndex];
  const scene=reference.scenes.find(s=>s.pack===current.pack && s.scene===current.scene);
  const match=scene?.pairs.find(p=>p.a===pair.a && p.b===pair.b &&
    p.roles.length===pair.roles.length && p.roles.every((r,i)=>r===pair.roles[i]));
  const duration=p=>p.frames.reduce((m,f)=>Math.max(m,f.clip??0),0);
  let reason;
  if (reference.stage1!==data.stage1) reason="Different IK mode.";
  else if (!scene) reason="Pack or scene missing.";
  else if (!match) reason="No matching ordered builds and roles.";
  else if (!duration(match) || !duration(pair)) reason="No positive clip clock.";
  else if (Math.abs(duration(match)-duration(pair))>.0005) reason="Clip durations differ.";
  if (reason) { status.textContent=referenceName+" · "+reason; return; }
  referencePair=match;
  status.textContent=referenceName+" · "+reference.fps+" Hz";
  $("ghost").hidden=false;
  $("ghost").textContent=ghostVisible?"Hide ghost":"Show ghost";
}
function referencePose(current) {
  $("ghostTime").textContent="";
  $("referenceCheck").textContent="";
  if (!referencePair) return;
  if (selectedCheck) {
    const keys=["id","kind","role","bone","other_role","other_bone","unit"];
    const check=referencePair.checks.find(c=>keys.every(k=>c[k]===selectedCheck[k]));
    const metric=c=> (c.kind==="rotation"?"rotation error ":"peak ")+measure(c,c.measured)
      +(Number.isFinite(c.at_sec)?" at "+value(c.at_sec)+" s":Number.isFinite(c.tick)?" at T"+c.tick:"")
      +" · limit "+measure(c,c.threshold);
    $("referenceCheck").textContent=check ? "Current "+metric(selectedCheck)+"\nReference "+metric(check)
      : "No matching reference check.";
  }
  if (!ghostVisible || !(current?.clip>0)) return;
  let best;
  for (const f of referencePair.frames) {
    if (f.clip>0 && (!best || Math.abs(f.clip-current.clip)<Math.abs(best.clip-current.clip))) best=f;
  }
  $("ghostTime").textContent="Reference "+value(best.clip)+" s"+(best.clip===current.clip?"":" · nearest");
  return best.actors.map(decodeActor);
}
function setReference(ref,name,error="") {
  reference=ref;
  referenceName=name;
  ghostVisible=true;
  matchReference();
  if (error) { $("referenceStatus").textContent=error; $("clearReference").hidden=false; }
  if (w>0 && right) draw();
}
$("openReference").onclick=()=>$("referenceFile").click();
$("referenceFile").onchange=async e=>{
  const id=++request, file=e.target.files?.[0];
  e.target.value="";
  try {
    if (!file) throw Error("Choose a local review HTML.");
    if (file.size>maxReview) throw Error("Choose a review no larger than 64 MiB.");
    const html=await file.text();
    if (id===request) setReference(validateReference(parseReview(html)),file.name);
  } catch (err) {
    if (id===request) setReference(null,"","Cannot open reference. "+err.message);
  }
};
$("clearReference").onclick=()=>{ request++; setReference(null); };
$("ghost").onclick=()=>{
  ghostVisible=!ghostVisible;
  $("ghost").textContent=ghostVisible?"Hide ghost":"Show ghost";
  if (w>0 && right) draw();
};
function decodeActor(a) { return {q:a.q,p:a.p.map(v=>mul(v,.0001))}; }
function paintActors(actors,opacity) {
  ctx.save();
  ctx.globalAlpha=opacity;
  const queue = [];
  actors.forEach((a,i)=>mannequin(a,i,queue,opacity));
  queue.sort((a,b)=>a.z-b.z).forEach(part=>part.paint());
  ctx.restore();
}
function draw() {
  const ghost=referencePose(frames?.[frame]);
  ctx.clearRect(0,0,w,h);
  const actors = frames?.[frame]?.actors;
  if (!actors?.length) {
    ctx.fillStyle="#d7e0eb"; ctx.textAlign="center"; ctx.font="16px system-ui";
    ctx.fillText("No poses captured for this pair",w/2,h/2); return;
  }
  floor(actors);
  if (ghost) paintActors(ghost,.32);
  paintActors(actors,1);
  witnesses(frames[frame].tick);
  const origin = [w-49,h-46];
  ctx.textAlign="center"; ctx.font="bold 11px monospace";
  ["X","Y","Z"].forEach((name,i)=>{
    const end = [origin[0]+right[i]*25,origin[1]-up[i]*25];
    ctx.fillStyle = ["#ff9488","#88e5bc","#91baff"][i];
    line(origin,end,ctx.fillStyle,1.7);
    ctx.fillText(name,origin[0]+right[i]*34,origin[1]-up[i]*34+4);
  });
}
new ResizeObserver(()=>{
  const d = Math.min(devicePixelRatio,2);
  w = canvas.clientWidth; h = canvas.clientHeight;
  canvas.width = Math.round(w*d); canvas.height = Math.round(h*d);
  ctx.setTransform(d,0,0,d,0,0); fit();
}).observe(canvas);
let drag;
canvas.onpointerdown = e => {
  canvas.setPointerCapture(e.pointerId);
  drag = [e.clientX,e.clientY,yaw,pitch];
};
canvas.onlostpointercapture = () => drag = null;
canvas.onpointermove = e => {
  if (!drag || !canvas.hasPointerCapture(e.pointerId)) return;
  yaw = drag[2]-(e.clientX-drag[0])*.009;
  pitch = clamp(drag[3]+(e.clientY-drag[1])*.008,.015,1.48);
  views.forEach(v=>v.setAttribute("aria-pressed",false)); fit();
};

function text(parent,tag,content,css="") {
  const el=document.createElement(tag);
  el.textContent=content; el.className=css; parent.append(el); return el;
}
function nearest(tick,key='tick') {
  let index=-1, best=Infinity;
  for (let i=0;i<frames.length;i++) {
    const n=frames[i][key];
    if (!Number.isFinite(n)) continue;
    const distance=Math.abs(n-tick);
    if (distance<best) { best=distance; index=i; }
  }
  return index;
}
function entry(parent,title,detail,tick,check,observation=check) {
  const canJump = frames.length && Number.isFinite(tick);
  const el = text(parent,canJump?"button":"div","","item");
  if (canJump) {
    const idx = nearest(tick);
    text(el,"span",Number.isFinite(observation?.at_sec) ? value(observation.at_sec)+" s" : "T"+tick,"tick");
    el.onclick = () => {
      selectedCheck=check;
      for (const item of $("checks").children) {
        if (item.onclick) item.setAttribute("aria-pressed",item===el);
      }
      if (close && check?.witness_m) preset(1);
      seek(idx);
      if (canvas.getBoundingClientRect().bottom<80) canvas.scrollIntoView({block:"center"});
    };
    el.dataset.index = idx;
    el.title = frames[idx].tick===tick ? "Jump to tick "+tick : "Nearest sampled tick "+frames[idx].tick;
    const mark = text($("marks"),"i","");
    mark.style.left = (100*idx/Math.max(1,frames.length-1))+"%";
  }
  if (check) {
    if (canJump) el.setAttribute("aria-pressed",check===selectedCheck && observation===check);
    el.title=[check.id,el.title,check.issue].filter(Boolean).join(" · ");
    el.classList.toggle("fail",!check.passed);
  }
  text(el,"span",title);
  if (detail) text(el,"small",detail);
  return el;
}
function human(s) {
  return s.replace(/^SKEL_/i,"").replace(/_/g," ").replace(/([a-z])([A-Z])/g,"$1 $2")
    .replace(/^([LR])(?=[A-Z])/,"$1 ").replace(/^L /i,"Left ").replace(/^R /i,"Right ").toLowerCase().replace("fore arm","forearm").replace(/^./,ch=>ch.toUpperCase());
}
function showFit(fit) {
  const panel=$("fit");
  panel.replaceChildren();
  panel.hidden=!fit;
  if (!fit) return;
  text(panel,"h3","Paired fit · solver only");
  const {hold_samples:n,cap_samples:cap,reach_samples:reach,worst}=fit;
  const skipped=[[fit.skipped_layer,"layer"],[fit.skipped_pose,"pose"],[fit.skipped_solve,"solve"]]
    .filter(([count])=>count).map(([count,kind])=>count+" "+kind);
  if (skipped.length) text(panel,"p","Skipped · "+skipped.join(" · "),"fail");
  const observed=n-fit.skipped_layer-fit.skipped_pose-fit.skipped_solve;
  if (observed<=0 || !worst) {
    text(panel,"p","No observed hold solves.");
    return;
  }
  const mm=n=>value(n)+" mm";
  const {reason,actual_mm:actual,reach_limited:limited}=worst;
  const labels={cap_and_reach:"Cap and reach limited",cap:"Correction capped",reach:"Reach limited",
    residual:"Gap remains",matched:"Matched"};
  text(panel,"p",observed+" / "+n+" hold samples solved · "+(labels[reason]||"Worst solve")+" · "+mm(worst.residual_mm)
    +" remaining at "+value(worst.clip_time_sec)+" s",reason==="matched"?"":"fail");
  const limit=Number.isFinite(fit.limit_mm)?" at "+mm(fit.limit_mm)+" per arm":"";
  if (cap || reach) text(panel,"p",cap+" capped"+(cap?limit:"")+" · "+reach+" reach limited");
  if (reason!=="matched") {
    text(panel,"p","Initial gap "+mm(worst.initial_gap_mm)+" · requested "+mm(worst.requested_mm)+" per arm");
    text(panel,"p",[fit.role,fit.other_role].map((role,i)=>role+" moved "+mm(actual[i])+
      (limited[i]?" (reach limit)":"")).join(" · "));
  }
}
function loadPair(previous) {
  pause();
  pair = data.scenes[$("scene").selectedIndex].pairs[$("pair").selectedIndex];
  // Convert fixed-point positions once, leaving the exported payload untouched.
  frames = pair.frames.map(f=>({...f,actors:f.actors.map(decodeActor)}));
  frame=0;
  matchReference();
  for (const id of ["roles","marks","checks","issues","flags"]) $(id).replaceChildren();
  pair.roles.forEach((role,i)=>text($("roles"),"span",role).style.color=tint(i));
  $("result").textContent = pair.passed ? "Passed" : "Failed";
  $("result").className = pair.passed ? "" : "fail";
  $("source").textContent = [data.fps+" Hz simulation",data.stage1?"Stage 1 IK":"Offline IK",frames.length+" frames"].join(" · ");
  showFit(pair.paired_fit);
  $("count").textContent = (pair.paired_fit?"Independent FK checks · ":"Motion checks · ")+pair.checks.filter(c=>c.passed).length+" / "+pair.checks.length+" passed";
  $("checkSection").hidden = pair.checks.length===0;
  const subject = (role,bone) => [role,bone].filter(Boolean).map(human).join(" · ");
  const checks = [...pair.checks].sort((a,b)=>Number(a.passed)-Number(b.passed));
  selectedCheck=previous ? checks.find(c=>c.id===selectedCheck?.id)
    : checks.find(c=>!c.passed && Number.isFinite(c.tick));
  for (const c of checks) {
    const name = [subject(c.role,c.bone),subject(c.other_role,c.other_bone)].filter(Boolean).join(" ↔ ");
    const metric = {rotation:"Rotation error",plant:"Horizontal drift",contact:"Contact gap"}[c.kind] || c.kind;
    const target = c.degrees_xyz?.map((n,i)=>n ? "XYZ"[i]+" "+value(n)+"°" : "").filter(Boolean).join(", ");
    const detail = [metric+" "+measure(c,c.measured)+" · limit "+measure(c,c.threshold)];
    if (c.kind==="contact" && hasWitness(c)) {
      const [a,b]=c.witness_m;
      const horizontal=Math.hypot(b[0]-a[0],b[1]-a[1])*1000;
      const dz=1000*(b[2]-a[2]);
      detail.push(value(horizontal)+" mm horizontal");
      detail.push(human(c.other_role || "Second marker")+(dz===0 ? " at same height" :
        " "+value(Math.abs(dz))+" mm "+(dz<0 ? "below" : "above")));
    }
    if (c.kind!=="rotation" && Number.isFinite(c.sample_count)) {
      if (c.window_sec) detail.push("Hold "+c.window_sec.map(value).join("–")+" s");
      if (Number.isInteger(c.over_limit_samples) && c.sample_count>0)
        detail.push(c.over_limit_samples+" / "+c.sample_count+" observed over limit");
      else detail.push(c.sample_count+(c.sample_count===1 ? " sample" : " samples"));
    }
    if (c.degrees_xyz) detail.push("Target "+(target || "0°"));
    if (!Number.isFinite(c.measured) || (c.window_sec && !c.passed && !c.issue?.includes(" exceeds ")))
      detail.push(c.issue);
    if (c.first_excess) detail.unshift("Worst");
    entry($("checks"),(c.passed?"Pass · ":"Fail · ")+(name||c.id),detail.filter(Boolean).join(" · "),c.tick,c);
    const first=c.first_excess;
    if (first) {
      const jump=entry($("checks"),"First over limit · "+measure(c,first.measured),"",first.tick,c,first);
      jump.setAttribute("aria-label",(name||c.id)+" · First over limit at "+value(first.at_sec)+" s · "+measure(c,first.measured));
    }
  }
  for (const issue of new Set(pair.issues)) {
    if (!checks.some(c=>c.issue===issue)) text($("issues"),"p",issue);
  }
  $("flagCount").textContent = "Sample highlights · "+pair.flags.length;
  for (const [tick,title,detail] of pair.flags) entry($("flags"),title.toLowerCase(),detail,tick);
  if (!pair.flags.length) text($("flags"),"p","No sample highlights.");
  $("scrub").max = Math.max(0,frames.length-1);
  for (const id of ["play","scrub","speed","loop"]) $(id).disabled=frames.length<2;
  fit();
  const clipIndex=Number.isFinite(previous?.clip) ? nearest(previous.clip,"clip") : -1;
  if (previous) seek(clipIndex>=0 ? clipIndex : nearest(previous.time,"time"));
  else seek(selectedCheck ? nearest(selectedCheck.tick) : 0);
}
function loadScene() {
  $("pair").replaceChildren();
  const pairs=data.scenes[$("scene").selectedIndex].pairs;
  pairs.forEach((p,i)=>{
    text($("pair"),"option",(p.passed?"✓ ":"✕ ")+String(i+1).padStart(2,"0")+"  ·  "+p.a+(p.roles.length>1?"  /  "+p.b:""));
  });
  $("pair").selectedIndex=Math.max(0,pairs.findIndex(p=>!p.passed));
  loadPair();
}
function display(i) {
  frame=i;
  const f=frames[i];
  $("scrub").value=i;
  const clip = f && Number.isFinite(f.clip);
  $("time").textContent = f ? (clip ? "Clip " + f.clip.toFixed(3) + " s" :
    (frames.some(sample=>Number.isFinite(sample.clip)) ? "Alignment " : "Scene ") + f.time.toFixed(3) + " s") : "—";
  $("frame").textContent=f ? "Frame "+(i+1)+" / "+frames.length : "No frames";
  $("node").textContent=f ? "T"+f.tick+"  ·  "+f.node+"  ·  Scene "+f.time.toFixed(3)+" / "+frames.at(-1).time.toFixed(3)+" s" : "";
  $("prev").disabled=i===0;
  $("next").disabled=i>=frames.length-1;
  for (const item of document.querySelectorAll("[data-index]")) {
    item.classList.toggle("current",+item.dataset.index===frame);
  }
  if (scale>0 && w>0) draw();
}
let raf;
function state(active) {
  playing=active;
  $("play").setAttribute("aria-label",active?"Pause":"Play");
  $("play").querySelector("path").setAttribute("d",active?"M3 1h4v16H3zm8 0h4v16h-4z":"M3 1v16l13-8z");
}
function pause() { cancelAnimationFrame(raf); state(false); }
function seek(i) {
  pause();
  display(Math.max(0,Math.min(i,frames.length-1)));
  cursor=frames[frame]?.time ?? 0;
}
function advance(now) {
  if (!playing) return;
  cursor += (now-last)*.001*Number($("speed").value); last=now;
  let i=frame;
  const end=frames.at(-1).time;
  if (cursor>=end+1/30) {
    if ($("loop").getAttribute("aria-pressed")==="false") { seek(frames.length-1); return; }
    cursor=frames[0].time+(cursor-frames[0].time)%(end+1/30-frames[0].time);
    i=0;
  }
  while (i+1<frames.length && frames[i+1].time<=cursor) i++;
  if (frame!==i) display(i);
  raf=requestAnimationFrame(advance);
}
function toggle() {
  if (frames.length<2) return;
  if (playing) { pause(); return; }
  if (frame===frames.length-1) seek(0);
  state(true); last=performance.now(); raf=requestAnimationFrame(advance);
}
$("play").onclick=toggle;
$("prev").onclick=()=>seek(frame-1);
$("next").onclick=()=>seek(frame+1);
$("loop").onclick=()=> $("loop").setAttribute("aria-pressed",$("loop").getAttribute("aria-pressed")!=="true");
$("scrub").oninput=e=>seek(+e.target.value);
document.addEventListener("keydown",e=>{
  if (e.altKey || e.ctrlKey || e.metaKey || e.target.matches("select")) return;
  if (e.code==="Space") {
    if (e.target.matches("button")) return;
    if (!e.repeat) toggle();
  } else if (e.key==="ArrowLeft") seek(frame-1);
  else if (e.key==="ArrowRight") seek(frame+1);
  else if (e.key==="Home") seek(0);
  else if (e.key==="End") seek(frames.length-1);
  else return;
  e.preventDefault();
});
$("scene").onchange=loadScene;
$("pair").onchange=()=>loadPair(frames[frame]);
const allPairs=data.scenes.flatMap(s=>s.pairs);
$("summary").textContent=allPairs.filter(p=>p.passed).length+" / "+allPairs.length+" pairs passed";
data.scenes.forEach(s=>text($("scene"),"option",s.scene+"  ·  "+s.pack));
$("scene").selectedIndex=Math.max(0,data.scenes.findIndex(s=>s.pairs.some(p=>!p.passed)));
preset(1);
loadScene();
if (data.reference!=null) {
  try { setReference(validateReference(data.reference),"Embedded reference"); }
  catch (err) { setReference(null,"","Cannot open reference. "+err.message); }
}

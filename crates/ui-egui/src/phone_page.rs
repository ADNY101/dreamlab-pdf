//! Self-contained phone UI. No outside scripts, redirects or image requests.
pub(super) const HTML: &str = r##"<!doctype html>
<html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>DreamCapture</title><style>
*{box-sizing:border-box}body{margin:0 auto;max-width:540px;background:#101324;color:#f5f4ff;padding:28px 20px;font:16px/1.5 system-ui}
small{color:#77dfcd;letter-spacing:.15em;font-weight:700}h1{font-size:32px;letter-spacing:-1px;margin:.3em 0}
p{color:#c8cce7}button,label,input{font:inherit;display:block;width:100%;padding:14px 12px;border-radius:14px;border:0;margin:12px 0;text-align:center;background:#343953;color:white}
label,button{font-weight:650;cursor:pointer}.primary{background:#b5a7ff;color:#181337}img,canvas{width:100%;border-radius:12px;background:white;object-fit:contain;max-height:47vh}
canvas{touch-action:none;aspect-ratio:3/1;max-height:none}#note{color:#87e3d7}[hidden]{display:none!important}
#clock{float:right;color:#87e3d7;font-variant-numeric:tabular-nums}#clock.soon{color:#ffd296}
button:disabled{opacity:.6}.tools{display:flex;gap:8px}progress{width:100%;accent-color:#87e3d7}
#pin{font-size:21px;font-variant-numeric:tabular-nums}#pin::placeholder{font-size:15px;color:#d6d5ed}
</style>
<span hidden id="clock"></span><small>DREAMLAB PDF</small><h1>DreamCapture</h1>
<p id="note" role="status">Connecting to the computer…</p>
<progress id="progress" aria-label="Transfer progress" hidden max="100"></progress>
<form id="join" hidden><input id="pin" aria-label="Eight-digit pairing code" placeholder="8-digit code on your PC" maxlength="8" inputmode="numeric" pattern="[0-9]{8}" autocomplete="off" required>
<button class="primary">Pair phone</button></form>
<main hidden id="actions">
<section id="choose">
<label class="primary">Take a photo<input hidden type="file" id="camera" accept="image/*" capture="environment"></label>
<label>Choose a photo<input hidden type="file" id="library" accept="image/*"></label>
<button id="sign">Draw a signature</button>
</section>
<section id="review" hidden>
<img id="preview" hidden alt="Your photo"><canvas hidden id="pad" width="1200" height="400"></canvas>
<div class="tools"><button id="undo" hidden>Undo stroke</button><button id="clear" hidden>Clear signature</button></div>
<button class="primary" id="send">Send to computer</button><button id="back">Choose again</button>
</section></main>
<p id="warn">Use only on your private Wi-Fi or hotspot. Encrypted with TLS 1.3. One transfer, then the connection closes.</p>
<script>
const el=id=>document.getElementById(id),note=s=>el('note').textContent=s;
let key=location.hash.slice(1),blob=null,active=null,expires=0,timer,sending=false,strokes=[];
history.replaceState(null,'','/');
function finish(msg){
clearInterval(timer);key='';clear();if(blob)URL.revokeObjectURL(el('preview').src);el('preview').removeAttribute('src');blob=null;
for(const id of ['actions','warn','clock','progress'])el(id).hidden=true;note(msg);
}
function countdown(){
const left=Math.max(0,Math.ceil((expires-Date.now())/1000)),clock=el('clock');
clock.hidden=false;clock.classList.toggle('soon',left<=30);clock.textContent=Math.floor(left/60)+':'+String(left%60).padStart(2,'0')+' left';
if(!left&&!sending)finish('Session expired. Start a new pairing on your computer.');
}
async function pair(){
const button=el('join').querySelector('button');button.disabled=true;
try{const r=await fetch('/pair',{method:'POST',headers:{'X-DreamLab':key},body:'',cache:'no-store',credentials:'omit'});if(!r.ok)throw Error();
const ms=Number(await r.text());if(!Number.isFinite(ms)||ms<=0)throw Error();
expires=Date.now()+ms;el('pin').value='';el('join').hidden=true;el('actions').hidden=false;note('Paired · Choose one item to send.');timer=setInterval(countdown,1000);countdown();
}catch{note('Check the pairing code or restart pairing on the PC.');el('join').hidden=false;el('pin').select();}finally{button.disabled=false;}}
el('join').onsubmit=e=>{e.preventDefault();key=el('pin').value;pair()};
if(key)pair();else{el('join').hidden=false;note('Enter the code shown in DreamCapture.')}
const pad=el('pad'),ctx=pad.getContext('2d');
function review(sig){el('choose').hidden=true;el('review').hidden=false;pad.hidden=el('undo').hidden=el('clear').hidden=!sig;el('preview').hidden=sig;note(sig?'Sign inside the white area.':'Check the photo before sending.');}
function clear(){ctx.clearRect(0,0,1200,400);strokes=[];active=null;el('undo').disabled=true;}
el('sign').onclick=()=>{clear();review(true)};el('clear').onclick=clear;
const pos=e=>{const r=pad.getBoundingClientRect();return [(e.clientX-r.left)*1200/r.width,(e.clientY-r.top)*400/r.height]};
ctx.lineWidth=6;ctx.lineJoin=ctx.lineCap='round';ctx.strokeStyle='#172441';
function draw(a,b){ctx.beginPath();ctx.moveTo(...a);ctx.lineTo(...b);ctx.stroke();}
pad.onpointerdown=e=>{if(sending||active!==null)return;active=e.pointerId;pad.setPointerCapture(e.pointerId);const a=pos(e);strokes.push([a]);draw(a,a);el('undo').disabled=false;};
pad.onpointermove=e=>{if(active===e.pointerId&&!sending){const stroke=strokes[strokes.length-1],point=pos(e);draw(stroke[stroke.length-1],point);stroke.push(point);}};
pad.onlostpointercapture=pad.onpointercancel=pad.onpointerup=e=>{if(e.pointerId===active)active=null;};
el('undo').onclick=()=>{active=null;strokes.pop();ctx.clearRect(0,0,1200,400);for(const line of strokes)line.forEach((p,i)=>draw(line[Math.max(0,i-1)],p));el('undo').disabled=!strokes.length;};
for(const id of ['camera','library'])el(id).onchange=async e=>{
const file=e.target.files[0];if(!file)return;e.target.value='';note('Preparing photo on this phone…');
const url=URL.createObjectURL(file);
try{const img=new Image();img.src=url;await img.decode();const c=document.createElement('canvas'),s=Math.min(1,3000/Math.max(img.naturalWidth,img.naturalHeight));c.width=Math.round(img.naturalWidth*s);c.height=Math.round(img.naturalHeight*s);
const paint=c.getContext('2d');paint.fillStyle='white';paint.fillRect(0,0,c.width,c.height);paint.drawImage(img,0,0,c.width,c.height);
blob=await new Promise(done=>c.toBlob(done,'image/jpeg',.91));if(!blob||blob.size>12582912)throw Error();
el('preview').src=URL.createObjectURL(blob);review(false);
}catch{note('Choose a smaller photo or a different image.')}finally{URL.revokeObjectURL(url)}};
el('back').onclick=()=>{if(blob)URL.revokeObjectURL(el('preview').src);blob=null;clear();el('review').hidden=true;el('choose').hidden=false;note('Choose one item.')};
el('send').onclick=async()=>{
const sig=!pad.hidden;if(sig&&!strokes.some(line=>line.length>1)){note('Draw a signature first.');return;}
if(sending||Date.now()>=expires)return countdown();
sending=true;for(const id of ['send','back','undo','clear'])el(id).disabled=true;note('Sending…');const meter=el('progress');meter.hidden=false;
try{const data=sig?await new Promise(done=>pad.toBlob(done,'image/png')):blob;
if(!data)throw Error();
await new Promise((ok,fail)=>{const req=new XMLHttpRequest();req.open('POST',sig?'/signature':'/photo');req.timeout=45000;req.setRequestHeader('X-DreamLab',key);
req.upload.onprogress=e=>{if(e.lengthComputable)meter.value=e.loaded*100/e.total;};
req.upload.onload=()=>{meter.removeAttribute('value');note('Checking the image on your computer…');};
req.onload=()=>req.status===200?ok():fail(req.status);req.onerror=req.ontimeout=req.onabort=fail;req.send(data);});
finish('Sent. Review it on your computer. You can close this tab.');
}catch(error){finish(error===422?'Image could not be read. Pair again and choose another image.':'Check your PC. Restart pairing if nothing arrived.')}};
</script></html>"##;

const fs=require('fs'), path=require('path');
const {chromium}=require('playwright');
(async()=>{
const browser=await chromium.launch({executablePath:process.env.VM_EDGE || "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",headless:true,args:['--autoplay-policy=no-user-gesture-required']});
try{
 const page=await browser.newPage({viewport:{width:1366,height:800}});
 page.setDefaultTimeout(5000);
 const errors=[];
 page.on('pageerror',e=>{errors.push(e.message);console.log(e.message)});
 const site=path.resolve(process.env.VM_UI_DIST || 'dist');if(!fs.existsSync(path.join(site,'index.html'))) throw Error('VM_UI_DIST must point to a built UI directory');
 await page.route('**/*',async r=>{
  const u=new URL(r.request().url());
  if(u.origin!=='http://vm.test')return r.abort();
  const p=u.pathname;
  if(p==='/video.mp4'){
   const data=fs.readFileSync('calibration/clip0.mp4'),range=r.request().headers().range;
   const pos=range?Number(range.match(/bytes=(\d+)/)?.[1]||0):0;
   return r.fulfill({status:range?206:200,contentType:'video/mp4',headers:{'Accept-Ranges':'bytes',...(range?{'Content-Range':'bytes '+pos+'-'+(data.length-1)+'/'+data.length}:{})},body:data.subarray(pos)});
  }
  const f=path.resolve(site,p==='/'?'index.html':p.slice(1));
  if(!f.startsWith(site+path.sep)||!fs.existsSync(f))return r.abort();
  return r.fulfill({path:f});
 });
 await page.addInitScript(()=>{
  const clip={id:'clipA',file_name:'校准录像 A.mp4',size:1000000,size_bytes:1000000,duration_ms:33000,status:'ok',time_ms:1700000000000,kills:3,favorite:false,tags:[],agent:'合成样片',map:'960 × 720',media_version:1};
  let c=0;window.calls=[];
  window.__TAURI_EVENT_PLUGIN_INTERNALS__={unregisterListener(){}};
  window.__TAURI_INTERNALS__={metadata:{currentWindow:{label:'main'},currentWebview:{label:'main'}},transformCallback(){return ++c},unregisterCallback(){},convertFileSrc(){return 'http://vm.test/thumb'},invoke:async(cmd,args)=>{
   window.calls.push(cmd);
   if(cmd==='plugin:event|listen')return ++c;
   if(cmd==='bootstrap')return {prefs:{},version:'0.1',sources:[{id:'test',kind:'clip_dir'}],index_version:1,clip_count:1,unfinished_jobs:[],templates:[],suggested_dirs:[],tools_ok:true};
   if(cmd==='search_clips')return {items:[clip],total:1,counts:{all:1,'3':1},hidden_selected:0,next_offset:null,index_version:1,seq:args.query.seq};
   if(cmd==='list_jobs'||cmd==='list_projects')return [];
   if(cmd==='open_clip')return {clip_id:'clipA',seq:args.seq,url:'http://vm.test/video.mp4',media_version:1,probe:{video:{start_pts:0,duration_pts:2970000,width:960,height:720,time_base:[1,90000],fps:[60,1]}},dar:[4,3],direct_play:true,has_proxy:false,note:null};
   if(cmd==='resolve_frame')return {start_pts:'90000',end_pts:'91500'};
   return null;
  }};
 });
 await page.goto('http://vm.test/');
 try{
 await page.locator('.item[role=option] .cap').first().click();
 await page.waitForFunction(()=>document.querySelector('video')?.currentTime>0.3,{},{timeout:4500}).catch(()=>{});
 const capture=async()=>page.evaluate(()=>{const v=document.querySelector('video');return {t:v.currentTime,length:v.duration,playing:!v.paused,width:v.videoWidth,controls:Array.from(document.querySelectorAll('button')).filter(b=>/首帧|末帧|导出这段|暂停|下一帧/.test(b.title+' '+b.innerText)).map(b=>[b.innerText||b.title,b.disabled]),calls:window.calls.slice(-20),displayed:document.querySelector('.ctrl .mono')?.innerText}});
 const results=[await capture()];
 await page.screenshot({path:'library-test.png'});
 await page.locator('input[aria-label="搜索素材"]').focus();
 await page.keyboard.press('Tab');
 await page.waitForTimeout(500);
 results.push(await capture());
 await page.setViewportSize({width:660,height:640});
 await page.locator('.item[role=option] .cap').first().click({button:'right',timeout:1200}).catch(()=>{});
 await page.waitForTimeout(750);results.push(await capture());
 await page.screenshot({path:'library-narrow.png'});
 console.log(JSON.stringify(results));fs.writeFileSync('ui-probe.json',JSON.stringify({results,errors},null,2));
 }catch(err){console.log((await page.locator('body').innerText()).slice(0,500));console.log(await page.evaluate(()=>window.calls));throw err;}
}finally{await browser.close();}
})().catch(e=>{console.error(e.message);process.exitCode=1})

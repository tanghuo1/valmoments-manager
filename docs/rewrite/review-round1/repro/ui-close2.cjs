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
  let c=0;window.calls=[];window.handlers={};window.cb={};
  window.__TAURI_EVENT_PLUGIN_INTERNALS__={unregisterListener(){}};
  window.__TAURI_INTERNALS__={metadata:{currentWindow:{label:'main'},currentWebview:{label:'main'}},transformCallback(fn){window.cb[++c]=fn;return c},unregisterCallback(){},convertFileSrc(){return 'http://vm.test/thumb'},invoke:async(cmd,args)=>{
   window.calls.push(cmd);
   if(cmd==='plugin:event|listen'){window.handlers[args.event]=window.cb[args.handler];return ++c;}
   if(cmd==='new_project'){
    const media=[{id:'m',clip_id:'clipA',time_base:[1,90000],fps:[60,1],duration_pts:2970000,start_pts:0,path:'clip0.mp4',width:960,height:720,sar:[1,1]}];
    const timeline=[{id:'s',media_id:'m',in_pts:0,out_pts:90000,fit:'stretch',speed:[1,1],locked:false,transition:'cut'}];
    return {id:'test-p',revision:1,project:{version:1,name:'合成片段 1 秒',media,timeline,output:{width:1280,height:720,fps:[60,1],sar:[1,1]}},dirty:true,read_only:false,can_undo:false,can_redo:false,total_sec:1,offline:[],warnings:[],plan_error:null};
   }
   if(cmd==='save_project')throw {code:'DISK_FULL',message:'模拟磁盘已满'};
   if(cmd==='waveform')return [];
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

 await page.locator('button.pick').first().click();
 await page.getByText('制作集锦',{exact:true}).first().click();
 await page.locator('.seg').first().dblclick();
 await page.waitForFunction(()=>[...document.querySelectorAll("video")].some(v=>v.currentTime>1.45),{}, {timeout:8000}).catch(()=>{});
 const timeline=await page.evaluate(()=>[...document.querySelectorAll('video')].map(v=>({src:v.src,time:v.currentTime,duration:v.duration,paused:v.paused})));
 const clipscreen=await page.locator('body').innerText();console.log(clipscreen.slice(-380));await page.screenshot({path:'timeline-probe.png'});const probes=[];
 for(const act of ['取消','保存并退出']){
    const start=await page.evaluate(()=>{window.calls=[];const ev=Object.keys(window.handlers).find(k=>k.includes('close-requested'));if(!ev)return Object.keys(window.handlers); window.handlers[ev]({event:ev,id:1,payload:null});return ev});
    console.log(start);
    await page.getByRole('alertdialog').getByText(act,{exact:true}).click();
    await page.waitForTimeout(350);
    probes.push({act,calls:await page.evaluate(()=>window.calls)});
 }
 const result={timeline,probes,errors};
 console.log(JSON.stringify(result));fs.writeFileSync('ui-close.json',JSON.stringify(result,null,2));
 }catch(err){console.log((await page.locator('body').innerText()).slice(0,500));console.log(await page.evaluate(()=>window.calls));throw err;}
}finally{await browser.close();}
})().catch(e=>{console.error(e.message);process.exitCode=1})

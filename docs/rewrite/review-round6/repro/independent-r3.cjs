// Run from desktop/ui. Uses the checked-in headless test fixture and only simulated media.
const {launch,newPage,pickFormat}=require('./harness.cjs');
const fs=require('fs'),path=require('path'),dir=process.argv[2]||'r3-out';
fs.mkdirSync(dir,{recursive:true});
const results=[];
const report=(id,ok,d)=>{results.push({id,ok,...d});fs.writeFileSync(path.join(dir,'observed.json'),JSON.stringify(results,null,2));console.log(id,ok);};
async function open(page){
 page.setDefaultTimeout(4000);
 for(const i of [0,1])await page.locator('button.pick').nth(i).click();
 await page.getByText('制作集锦',{exact:true}).first().click();
 await page.locator('.seg').first().waitFor();
}
(async()=>{
 const r=await launch();if(r.error)throw Error(r.error);const b=r.browser||r;
 try{
  const fmt=await pickFormat(b);
  for(const nullId of [false,true]){
   const {page}=await newPage(b,fmt);
   await page.evaluate(missing=>{
    const M=window.__mock;M.offlineIdx=[1];M.dialogPath='D:/新位置/校准 B.mp4';
    const t=window.__TAURI_INTERNALS__,orig=t.invoke.bind(t);
    t.invoke=async(c,a,...r)=>{
     const v=await orig(c,a,...r);
     if(c==='reconnect_media'&&missing){
       const m=v.project.media.find(q=>q.id===a.mediaId);
       Object.assign(m,{path:M.dialogPath,clip_id:null,media_version:null});
     }
     return v;
    };
   },nullId);
   await open(page);
   await page.locator('.seg').nth(1).click();
   const btn=page.locator('section[aria-label="属性"] button',{hasText:'重新连接'});
   await page.evaluate(()=>window.__trace.length=0);
   await btn.click();await page.waitForTimeout(1000);
   const obs=await page.evaluate(()=>({commands:window.__trace.filter(x=>['reconnect_media','open_clip'].includes(x.cmd)).map(t=>t.cmd),warning:document.body.innerText.includes('素材不在素材库里'),inDisabled:Array.from(document.querySelectorAll('button')).find(x=>x.innerText.includes('I 设首帧'))?.disabled}));
   obs.reconnect=await btn.count();await page.screenshot({path:path.join(dir,nullId?'outside.png':'inside.png')});
   report(nullId?'S4.new_path_no_id':'S4.known_target',obs.commands.includes('open_clip')&&!obs.warning&&obs.inDisabled===false,obs);await page.close();
  }
  const {page}=await newPage(b,fmt);
  await page.evaluate(()=>{
   window.__mock.recovery={key:'p1-1-0',error:null,autosave_path:'x',autosave_ms:2,file_ms:1,segments:3};
   window.__mock.pendingList=[{id:'p1',key:'p1-1-0',name:'测试工程 1',autosave_ms:2,saved_path:null,segments:3,pending:true,readable:true}];
  });
  await open(page);
  await page.getByText('稍后处理',{exact:true}).click();
  await page.locator('.seg').nth(1).click();await page.waitForTimeout(450);
  await page.keyboard.press('Delete');await page.waitForTimeout(400);
  await page.locator('section[aria-label="素材"] button.pend').first().click();await page.waitForTimeout(350);
  await page.getByText('恢复草稿',{exact:true}).click({timeout:1700}).catch(()=>{});
  await page.waitForTimeout(380);
  const calls=await page.evaluate(()=>window.__trace.filter(t=>['new_project','apply_edit','reopen_pending','resolve_recovery','save_project','save_project_as','close_project','archive_draft'].includes(t.cmd)).map(t=>({cmd:t.cmd,action:t.args?.action,edit:t.args?.edit?.op,rev:t.args?.expectedRevision})));
  const edited=calls.some(t=>t.cmd==='apply_edit'),restored=calls.findLastIndex(t=>t.action==='restore');
  const saved=calls.some(t=>t.cmd.startsWith('save_project')||t.cmd==='archive_draft');
  report('S2.dirty_same_id_ui_guard',edited&&(restored<0||saved),{edited,calls,scope:'UI IPC only, disk behavior needs native regression'});
  await page.close();process.exitCode=Number(results.some(x=>!x.ok));
 }finally{await b.close()}
})().catch(e=>{console.error(e);process.exitCode=2})

// Use from desktop/ui. Exercise actual release UI and the checked-in mock. No files saved by the client.
const {launch,newPage,pickFormat}=require('./harness.cjs');
const fs=require('fs'),path=require('path'),dir=process.argv[2]||'independent-r4-out';
fs.mkdirSync(dir,{recursive:true});
const results=[];
function report(id,ok,details){
 results.push({id,ok,...details});
 fs.writeFileSync(path.join(dir,'observed.json'),JSON.stringify(results,null,2));
 console.log(id,ok);
}
(async()=>{
 const r=await launch();if(r.error)throw Error(r.error);const b=r.browser||r;
 try{
  const fmt=await pickFormat(b);
  for(const mode of ['normal','archive_failed','no_clip_id','offline']){
   const {page}=await newPage(b,fmt);page.setDefaultTimeout(4500);
   await page.evaluate(mode=>{
    const T=window.__TAURI_INTERNALS__,old=T.invoke.bind(T),M=window.__mock;
    if(mode==='no_clip_id'||mode==='offline'){M.offlineIdx=[1];M.dialogPath='D:/fixture/B.mp4'}
    T.invoke=async(c,a,...r)=>{
     const v=await old(c,a,...r);
     if(c==='new_project'&&mode==='archive_failed'){
      v.path='D:/fixture/A.vmproj';v.dirty=false;v.read_only=true;
      v.recovery={key:'',error:'无法归档，工程以只读打开以免覆盖它',autosave_path:'fixture',autosave_ms:2,file_ms:1,segments:2};
     }
     if(c==='reconnect_media'&&mode==='no_clip_id'){
      const m=v.project.media.find(q=>q.id===a.mediaId);
      Object.assign(m,{path:M.dialogPath,clip_id:null,media_version:null});
     }
     return v;
    };
   },mode);
   for (const i of [0,1])await page.locator('button.pick').nth(i).click();
   await page.getByText('制作集锦',{exact:true}).first().click();
   await page.locator('.seg').nth(1).click();await page.waitForTimeout(350);
   await page.evaluate(()=>window.__trace.length=0);
   if(mode==='normal'||mode==='archive_failed'){
    const btn=page.getByRole('button',{name:'保存',exact:true}).first();
    const enabled=await btn.isEnabled().catch(()=>false);
    const warning=await page.evaluate(()=>document.body.innerText.includes('只读'));
    await page.keyboard.press('Control+s');await page.waitForTimeout(400);
    const calls=await page.evaluate(()=>window.__trace.filter(x=>x.cmd==='save_project').map(x=>x.args));
    report(mode,mode==='normal'?calls.length===1:warning&&!enabled&&!calls.length,{enabled,warning,calls});
   }else{
    if(mode==='no_clip_id')await page.locator('section[aria-label="属性"] button',{hasText:'重新连接'}).first().click();
    await page.waitForTimeout(500);
    const state=await page.evaluate(()=>({warning:document.body.innerText.includes('素材不在素材库里')||document.body.innerText.includes('暂时不能预览或导出'),retry:[...document.querySelectorAll('button')].some(e=>/登记并重连|重新连接/.test(e.innerText)),exportPossible:[...document.querySelectorAll('button')].some(e=>e.offsetWidth&&e.innerText.trim()==='导出'&&!e.disabled)}));
    if(state.exportPossible)await page.getByRole('button',{name:'导出',exact:true}).last().click().catch(()=>{});
    await page.waitForTimeout(450);
    state.trace=await page.evaluate(()=>window.__trace.filter(x=>['reconnect_media','plan_export','queue_export','open_clip'].includes(x.cmd)).map(x=>x.cmd));
    report(mode,state.retry&&!state.exportPossible&&!state.trace.includes('plan_export'),state);
   }
   await page.close();
  }
  process.exitCode=Number(results.some(x=>!x.ok));
 }finally{await b.close()}
})().catch(e=>{console.error(e);process.exitCode=2});

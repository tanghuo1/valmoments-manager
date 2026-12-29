// 在 desktop/ui 下运行 node e2e/audit-offline.cjs 输出目录。复用随附 harness，只改 new_project 的离线标记。
const { launch,newPage,pickFormat } = require('./harness.cjs');
const fs=require('fs'),path=require('path'),out=process.argv[2]||'audit-offline';
fs.mkdirSync(out,{recursive:true});
(async()=>{
 const r=await launch();const browser=r.browser||r;
 if (r.error) throw new Error(r.error);
 try{
  const fmt=await pickFormat(browser);const results=[];
  for(const key of ['offline','changed']){
   const {page}=await newPage(browser,fmt);
   page.setDefaultTimeout(4500);
   await page.evaluate(k=>{
    const it=window.__TAURI_INTERNALS__,f=it.invoke.bind(it);
    it.invoke=async(cmd,args,...rest)=>{
     const v=await f(cmd,args,...rest);
     if (cmd==='new_project') v[k]=[v.project.media[1].id];
     return v;
    };
   },key);
   for(const i of [0,1])await page.locator('button.pick').nth(i).click();
   await page.getByText('制作集锦',{exact:true}).first().click();
   const seg=page.locator('.seg');
   await seg.first().click();await page.waitForTimeout(600);
   await seg.nth(1).click();await page.waitForTimeout(350);
   const obj=await page.evaluate(()=>({classes:[...document.querySelectorAll('.seg')].map(e=>e.className),reconnect:[...document.querySelectorAll('button')].filter(b=>b.innerText.includes('重新连接')&&b.offsetWidth).length}));
   await page.screenshot({path:path.join(out,key+'.png')});
   await page.evaluate(()=>window.__trace.length=0);
   await page.keyboard.press('Delete');await page.waitForTimeout(280);
   const sent=await page.evaluate(()=>window.__trace.filter(t=>t.cmd==='apply_edit').map(t=>t.args.edit));
   const result={key,clicked:'s2',...obj,sent};results.push(result);console.log(JSON.stringify(result));
   await page.close();
  }
  fs.writeFileSync(path.join(out,'offline.json'),JSON.stringify(results,null,2));
  if(results.some(x=>!x.reconnect||x.sent.some(e=>e.segment_id==='s1')))process.exitCode=1;
 }finally{await browser.close()}
})().catch(e=>{console.error(e);process.exitCode=2});

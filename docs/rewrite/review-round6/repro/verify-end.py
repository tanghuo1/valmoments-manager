"""Compare sample count, last PTS and decoded frames on the audit clips."""
from pathlib import Path
import sys,subprocess,json
probe,work,out=map(Path,sys.argv[1:])
a=[]
for name in ['手动 30 秒.mp4','变化 29 秒.mp4','击杀速剪 18 秒.mp4','同名.mp4','16比10原始.mp4']:
 p=work/'导出 成片'/name
 def get(*opts):
  cmd=[str(probe.resolve()),'-v','error','-select_streams','v:0',*opts,'-of','json',str(p)]
  return json.loads(subprocess.check_output(cmd,creationflags=getattr(subprocess,'CREATE_NO_WINDOW',0)))
 d=get('-threads','1','-count_frames','-show_entries','format=duration:stream=duration,r_frame_rate,avg_frame_rate,nb_read_frames,nb_frames')
 pts=get('-show_entries','packet=pts_time,duration_time,flags')['packets']
 t=sorted(pts,key=lambda v:float(v['pts_time']))
 s=d['streams'][0]
 record=dict(file=name,**d,packets=len(t),tail=t[-3:]);a.append(record)
 print(name,s['r_frame_rate'],s['nb_frames'],s['nb_read_frames'],d['format']['duration'],t[-1],flush=True)
out.write_text(json.dumps(a,ensure_ascii=False,indent=2),encoding='utf8')

"""Read only. Supply ffprobe, the new vmtest media work directory and the output JSON file."""
from pathlib import Path
import sys,subprocess,json
probe,work,out=map(Path,sys.argv[1:])
summary=[]
for p in sorted((work/'导出 成片').glob("*.mp4")):
 if p.name not in ['手动 30 秒.mp4','击杀速剪 18 秒.mp4','变化 29 秒.mp4','同名.mp4','同名 (2).mp4','16比10原始.mp4','非方形原始比例.mp4','旋转.mp4','C 在最前.mp4']:continue
 cmd=[str(probe.resolve()),'-v','error','-show_entries','stream=codec_type,codec_name,width,height,sample_aspect_ratio,display_aspect_ratio,avg_frame_rate,duration,nb_frames,sample_rate,channels','-of','json',str(p)]
 d=json.loads(subprocess.check_output(cmd,creationflags=getattr(subprocess,'CREATE_NO_WINDOW',0)))
 v=next(s for s in d['streams'] if s['codec_type']=='video')
 print(p.name,v['width'],v['height'],v['nb_frames'],v['sample_aspect_ratio'],v['display_aspect_ratio'],v['avg_frame_rate'],v['duration'])
 summary.append(dict(file=p.name,streams=d['streams']))
out.write_text(json.dumps(summary,ensure_ascii=False,indent=2),encoding='utf8')

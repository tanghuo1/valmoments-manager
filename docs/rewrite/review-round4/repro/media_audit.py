from pathlib import Path
import subprocess as sp,sys,json,wave,struct,os
from math import isqrt
out=Path('calibration')
out.mkdir(exist_ok=True)
ff=str(Path('unpacked/ffmpeg/ffmpeg.exe').resolve())
fp=str(Path('unpacked/ffmpeg/ffprobe.exe').resolve())
os.chdir(out)
def cmd(*a):
 return [ff,'-threads','1','-filter_complex_threads','1','-filter_threads','1','-v','error','-nostdin','-y',*a]
def testclip(i,w,h,d):
 name=f'clip{i}.mp4'
 if Path(name).exists() and Path(name).stat().st_size>10000:return
 base=[48,115,175][i]
 pixels=bytearray([base])*(w*h)+bytearray([128])*(w*h//2)
 for x,y in [(10,10),(w-40,10),(10,h-40),(w-40,h-40)]:
  for j in range(y,y+30):pixels[j*w+x:j*w+x+30]=bytes([235])*30
 r=h//6
 for j in range(-r,r+1):
  q=isqrt(r*r-j*j);loc=(h//2+j)*w+w//2
  pixels[loc-q:loc+q+1]=bytes([235])*(q*2+1)
 a=[]
 if i!=2:
  with wave.open(f'pulse{i}.wav','wb') as wav:
   wav.setparams((2,2,48000,0,'NONE','not compressed'))
   wav.writeframes(((struct.pack('<hh',10000,10000)*20+struct.pack('<hh',-10000,-10000)*20)*40+bytes(46400*4))*d)
  a=['-i',f'pulse{i}.wav','-c:a','aac','-b:a','192k']
 with sp.Popen(cmd('-f','rawvideo','-pix_fmt','yuv420p','-s',f'{w}x{h}','-r','60','-i','pipe:0',*a,'-c:v','libx264','-preset','ultrafast','-threads','3','-g','120','-crf','14','-movflags','+faststart',name),stdin=sp.PIPE) as job:
  for frame in range(d*60):
   for line in range(48,70):pixels[w*line+48:w*line+86]=bytes([235 if frame%60<2 else base])*38
   job.stdin.write(pixels)
  job.stdin.close()
  assert job.wait()==0
 print('generated',name)
for i,(w,h,d) in enumerate([(960,720,33),(1440,1080,27),(1920,1080,42)]):testclip(i,w,h,d)
results={}
for name,ranges in [('solo',[(8,10)]),('manual',[(8,10),(6,9),(14,11)]),('template',[(8,6),(7,5),(16,7)]),('modified',[(8,10),(7,8),(14,11)])]:
 args=[];g=[];n=len(ranges)
 for i,(a,d) in enumerate(ranges):
  args+=['-threads','1','-ss',str(a),'-t',str(d+1),'-i',f'clip{i}.mp4']
  g.append(f'[{i}:0]fps=60/1:start_time=0,scale=1280:720:flags=bicubic,setsar=1,format=yuv420p,tpad=stop=-1:stop_mode=clone,trim=end_frame={d*60},setpts=PTS-STARTPTS[v{i}]')
  g.append((f'[{i}:1]aresample=48000:async=1:first_pts=0,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,apad' if i!=2 else 'anullsrc=r=48000:cl=stereo')+f',atrim=end_sample={d*48000},asetpts=PTS-STARTPTS[a{i}]')
 g+=[''.join(f'[v{i}]' for i in range(n))+f'concat=n={n}:v=1:a=0,setpts=N/(60/1)/TB[vout]',''.join(f'[a{i}]' for i in range(n))+f'concat=n={n}:v=0:a=1,asetpts=N/48000/TB[aout]']
 output=name+'.mp4'
 sp.run(cmd(*args,'-filter_complex',';'.join(g),'-map','[vout]','-map','[aout]','-c:v','libx264','-threads','1','-preset','veryfast','-crf','18','-maxrate','9952k','-bufsize','9952k','-pix_fmt','yuv420p','-g','120','-fps_mode','passthrough','-c:a','aac','-b:a','192k','-ar','48000','-ac','2','-map_metadata','-1','-map_chapters','-1','-movflags','+faststart','-f','mp4',output),check=True)
 s=json.loads(sp.check_output([fp,'-v','error','-show_streams','-of','json',output]))['streams']
 v=s[0]
 assert (v['width'],v['height'],v['sample_aspect_ratio'],v['display_aspect_ratio'],s[1]['codec_name'])==(1280,720,'1:1','16:9','aac')
 data=sp.check_output(cmd('-i',output,'-map','0:v:0','-vf','scale=32:18','-pix_fmt','yuv420p','-f','rawvideo','pipe:1'))
 frames=data[32*4+6::864]
 expected=[i for i,(_,d) in enumerate(ranges) for j in range(d*60)]
 actual=[min(range(3),key=lambda k:abs(x-[48,115,175][k])) for x in frames]
 assert actual==expected,(len(actual),len(expected),actual[:3])
 raw=sp.check_output(cmd('-i',output,'-frames:v','1','-pix_fmt','yuv420p','-f','rawvideo','pipe:1'))
 ratio=sum(x>200 for x in raw[360*1280:361*1280])/sum(x>200 for x in raw[640:1280*720:1280])
 assert abs(ratio-4/3)<0.03
 assert min(raw[y*1280+x] for x in [31,1248] for y in [25,695])>200
 results[name]=dict(decoded_frames=len(actual),cuts=[i for i in range(1,len(actual)) if actual[i]!=actual[i-1]],ratio=round(ratio,4),sar=v['sample_aspect_ratio'],four_corners=True)
 print(name,results[name])
 Path('results.json').write_text(json.dumps(results,indent=2))

from pathlib import Path
import subprocess as sp
root=Path('bench-clips')
root.mkdir(exist_ok=True)
for q,c in enumerate("defghijklm"):
 f=root/('bench-'+c+'.mp4')
 if f.exists():continue
 pix=bytearray([36+q*16])*(480*270)+bytearray([70+q*14])*(480*270//2)
 with sp.Popen(['unpacked/ffmpeg/ffmpeg.exe','-v','error','-f','rawvideo','-pix_fmt','yuv420p','-s','480x270','-r','60','-i','pipe:0','-t','10','-i','calibration/pulse0.wav','-vf','scale=1920:1080:flags=neighbor,setsar=1','-c:v','libx264','-threads','4','-preset','ultrafast','-pix_fmt','yuv420p','-g',str(30 if q%2==0 else 300),'-c:a','aac','-t','10','-movflags','+faststart',str(f)],stdin=sp.PIPE) as p:
  for i in range(600):
   v=0xa00000|((q+4)<<16)|i
   row=b''.join(bytes([235 if v&(1<<j) else 16])*16 for j in range(24))
   for y in range(207,225):pix[480*y+48:480*y+432]=row
   x=480*100+i%400
   pix[x:x+24]=bytes([220])*24
   p.stdin.write(pix)
  p.stdin.close()
  assert p.wait()==0
 print(f,f.stat().st_size)

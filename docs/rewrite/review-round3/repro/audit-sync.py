"""Run in the same directory as media_audit.py after it generates manual.mp4."""
from pathlib import Path
import json, subprocess, array
def decode(*args):
 return subprocess.check_output(['unpacked/ffmpeg/ffmpeg.exe','-v','error','-nostdin','-threads','1','-filter_threads','1','-i','calibration/manual.mp4',*args,'pipe:1'])
a=array.array('h',decode('-map','0:a:0','-ac','1','-ar','48000','-f','s16le'))
v=decode('-map','0:v:0','-vf','scale=320:180','-pix_fmt','yuv420p','-f','rawvideo')
fl=[]
for i in range(19*60):
 x,y=(21,14) if i<600 else (14,9)
 if v[i*86400+y*320+x]>182 and (not fl or i-fl[-1]>10):fl.append(i)
pulses=[]
for t in range(19):
 start=max(0,t*48000-12000)
 end=t*48000+12000
 pulses.append(next(j for j in range(start,end) if abs(a[j])>3500))
deltas=[round(abs(pos/48-i*1000/60),3) for pos,i in zip(pulses,fl)]
tail=max(map(abs,a[19*48000:30*48000]))
stereo=array.array('h',decode('-map','0:a:0','-ac','2','-ar','48000','-f','s16le'))
middle=max(map(abs,stereo[(19*48000+4800)*2:(30*48000-4800)*2]))
r=dict(flash_frames=fl,pulse_samples=pulses,absolute_ms=deltas,maximum_ms=max(deltas),mono_boundary_peak=tail,extra_strict_full_boundary_under100=tail<100,mono_after_250_samples_peak=max(map(abs,a[19*48000+250:30*48000])),stereo_inner_peak_100ms=middle,samples=len(a))
print(r)
Path('av-audit.json').write_text(json.dumps(r,indent=1))
assert len(fl)==len(pulses)==19 and max(deltas)<=40 and middle<100

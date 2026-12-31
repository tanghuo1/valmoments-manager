import shutil,sys,os
src='/workspace/projects/12a20d23-139d-4091-98fc-1b0513ac02a9/ValMoments/desktop/ui'; dst='/workspace/.tools/uibuild'
os.makedirs(dst,exist_ok=True)
for n in os.listdir(dst):
    if n in ('node_modules',): continue
    p=os.path.join(dst,n); shutil.rmtree(p) if os.path.isdir(p) else os.remove(p)
for n in os.listdir(src):
    if n in ('node_modules','dist'): continue
    s=os.path.join(src,n); d=os.path.join(dst,n)
    shutil.copytree(s,d) if os.path.isdir(s) else shutil.copy2(s,d)
print('synced')
os.path.islink('/workspace/.tools/tests') or os.symlink(src+'/../tests','/workspace/.tools/tests')

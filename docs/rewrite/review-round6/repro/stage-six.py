"""python stage-six.py <clean desktop source> <new temporary directory>. Copies selected source only."""
from pathlib import Path
import shutil,sys
src,dst=map(Path,sys.argv[1:])
dst.mkdir(parents=True,exist_ok=False)
for n in ('Cargo.toml','Cargo.lock','rust-toolchain.toml','rustfmt.toml'):shutil.copyfile(src/n,dst/n)
for n in ('crates','tools','tests','src-tauri','ffmpeg-bin','ui/dist'):
 if (src/n).exists():shutil.copytree(src/n,dst/n,ignore=shutil.ignore_patterns('target','node_modules'))
for n,patches in [('crates/library/src/workspace.rs',['w6-save.rs','w6-volume.rs','w6-rollback.rs']),('crates/library/src/reconnect.rs',['w6-sample.rs']),('src-tauri/src/commands.rs',['w6-reconnect.rs'])]:
 f=dst/n;s=f.read_text(encoding='utf8').rstrip()
 assert s.endswith('}')and 'mod tests' in s
 f.write_text(s[:-1]+'\n'+'\n'.join(Path(__file__).with_name(p).read_text(encoding='utf8') for p in patches)+'\n}\n',encoding='utf8')

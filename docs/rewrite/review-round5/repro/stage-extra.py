"""python stage-extra.py desktop NEW-test-directory. Creates an isolated copy, never modifies source."""
from pathlib import Path
import shutil,sys
src,dst=map(Path,sys.argv[1:3])
if dst.exists():raise FileExistsError(dst)
dst.mkdir(parents=True)
for x in ('Cargo.toml','Cargo.lock','rust-toolchain.toml','rustfmt.toml'):shutil.copyfile(src/x,dst/x)
for d in ('crates','tools','tests','src-tauri'):shutil.copytree(src/d,dst/d,ignore=shutil.ignore_patterns('target','node_modules'))
for module,patch in [('workspace','draft-extra.rs'),('reconnect','reconnect-extra.rs'),('workspace','flow-extra.rs')]:
 p=dst/'crates/library/src'/(module+'.rs')
 t=p.read_text(encoding='utf-8').rstrip()
 assert t.endswith('}') and 'mod tests' in t
 p.write_text(t[:-1]+'\n'+Path(__file__).with_name(patch).read_text(encoding='utf-8')+'\n}\n',encoding='utf-8')

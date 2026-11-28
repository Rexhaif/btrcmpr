import sys,subprocess,os,csv,hashlib,json,time,statistics,fcntl
from pathlib import Path
R=Path.cwd(); loc=R/'bench/local/squash-opt'
ident,mode=sys.argv[1:3]; codec=loc/ident/'compare'; assert codec.is_file()
files=[p for p in (R/'bench/data/squash-extra').iterdir() if p.is_file()]+[R/'bench/data'/f for f in ('enwik8','mozilla','x-ray')]
if len(sys.argv)>3: files=[p for p in files if p.name in sys.argv[3].split(',')]
files=sorted(files,key=lambda p:p.stat().st_size)
out=loc/ident/mode; out.mkdir(exist_ok=True)
series=os.open(out,os.O_RDONLY);fcntl.flock(series,fcntl.LOCK_EX|fcntl.LOCK_NB)
levels=list(map(int,os.getenv('LEVELS','1,3,10,22').split(',')))
sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
st=dict(exe=sha(codec),levels=levels,files={p.name:sha(p) for p in files},mode=mode)
if (out/'run.json').exists():assert json.loads((out/'run.json').read_text())==st
else:(out/'run.json').write_text(json.dumps(st,indent=2))
res=[]
for lv in levels:
 for p in files:
  name=p.name; dest=out/f'{lv:02}-{name}.csv'
  if not dest.exists():
   pending=out/(dest.name+'.tmp')
   rounds=(7 if p.stat().st_size<11<<20 else 5) if mode=='paired' else (5 if p.stat().st_size<=1<<20 else 1)
   env=dict(os.environ,ZSTD_LEVEL=str(lv),BTR_LEVEL=str(lv),ZSTD_WIDE='1',DEC_ITERS='7' if mode=='paired' else '3',WARMUP='1' if mode=='paired' or rounds>1 else '0',TRIALS_CSV=str(pending))
   lock=os.open(R/'bench/local/preset-binaries',os.O_RDONLY);fcntl.flock(lock,fcntl.LOCK_EX)
   try: subprocess.run([codec,'4',str(rounds),'both' if mode=='paired' else 'ours',p],env=env,check=True,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,pass_fds=(lock,))
   finally:os.close(lock)
   pending.replace(dest)
  with dest.open() as f:rows=list(csv.DictReader(f))
  for who in sorted({r['codec'] for r in rows}):
   t=[r for r in rows if r['codec']==who]; assert all(r['file']==str(p) and int(r['raw_bytes'])==p.stat().st_size and int(r['compressed_bytes'])==int(t[0]['compressed_bytes']) for r in t)
   res.append(dict(file=name,level=lv,codec=who,raw=p.stat().st_size,archive=int(t[0]['compressed_bytes']),enc=statistics.median(float(r['compress_seconds']) for r in t),dec=statistics.median(float(r['decompress_seconds']) for r in t),rounds=len(t)))
  with (out/'summary.tmp').open('w') as f:
   w=csv.DictWriter(f,fieldnames=res[0]);w.writeheader();w.writerows(res)
  (out/'summary.tmp').replace(out/'summary.csv')
  print(lv,name,flush=True)

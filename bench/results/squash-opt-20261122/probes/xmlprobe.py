import re,ctypes as C,collections,itertools,sys,random
from pathlib import Path
z=C.CDLL('libzstd.so.1');lz=C.CDLL('liblz4.so.1')
def comp(data):
 if not data:return [0]*3
 n=len(data);b=C.create_string_buffer(n+n//50+400)
 return [min(n,lz.LZ4_compress_default(data,b,n,len(b))),*[min(n,z.ZSTD_compress(b,len(b),data,n,lv))for lv in (1,5)]]
def var(n):
 b=bytearray()
 while n>=128:b.append(128|n&127);n>>=7
 b.append(n);return b
def parse(s,fold):
 regex=rb'<[!?/A-Za-z_:][^<>]{0,240}>'+(rb'[\r\n\t ]{0,16}' if fold else b'')
 toks=[];gaps=[];a=0
 for m in re.finditer(regex,s):
  q=m.start();gaps.append(s[a:q]);toks.append(m[0]);a=m.end()
 gaps.append(s[a:]);return toks,gaps
def encode(s,fold,classes,join,ctype):
 toks,gaps=parse(s,fold)
 freq=collections.Counter(toks);tags=list(freq);tags.sort(key=lambda q:(-freq[q],q))
 ids={t:i for i,t in enumerate(tags)};head=bytearray();seq=bytearray();lens=bytearray();columns=[bytearray() for _ in range(len(tags)+1 if classes else 1)]
 active={ids[t] for t,v in zip(toks,gaps[1:]) if v};active.add(len(tags))
 for t in tags:head+=var(len(t)*2+(ids[t] in active));head+=t
 def put(i,v):
  if i not in active:return
  col=columns[i if classes else 0];c=var(len(v))
  if join:col.extend(c)
  else:lens.extend(c)
  col.extend(v)
 put(len(tags),gaps[0])
 for k,(t,v)in enumerate(zip(toks,gaps[1:])):
  i=ids[t];r=min(253,i);seq.append(r)
  if i>=253:seq+=var(i-253)
  put(i,v)
 streams=[head,seq,lens,*columns]
 if ctype: streams=[b''.join(streams)]
 return [sum(c) for c in zip(*(comp(bytes(x)) for x in streams))]
s=Path('bench/data/squash-extra/xml').read_bytes()
cases=[(a,b,c,d) for a in [0,1] for b in [0,1] for c in [0,1] for d in [0,1]]
for size in [262144,1048576]:
 blocks=[s[k:k+size] for k in range(0,len(s),size)];print('base',size,[sum(x) for x in zip(*(comp(b)for b in blocks))],flush=True)
 for args in cases:
  print(size,*args,[sum(v) for v in zip(*(encode(b,*args) for b in blocks))],flush=True)

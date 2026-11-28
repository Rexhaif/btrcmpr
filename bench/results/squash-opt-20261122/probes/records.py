from pathlib import Path
from collections import Counter
from math import log2
for name,w in [('kennedy.xls',13),('ptt5',216),('sao',28)]:
 s=(Path('bench/data/squash-extra')/name).read_bytes()
 if name=='sao':s=s[:1000000]
 for order in (1,2):
  d=s
  for _ in range(order):
   d=bytes((a-b)&255 for a,b in zip(d[w:],d))
  n=len(d)//w
  freq=Counter(d); entropy=sum(c*-log2(c/len(d)) for c in freq.values())/8
  eqrow=sum(d[i:i+w]==bytes(w) for i in range(0,n*w,w))
  runs=[];nonzero=[];end=0
  for i,b in enumerate(d):
   if b:runs.append(i-end);nonzero.append(b);end=i+1
  enc=lambda l:sum(c*-log2(c/len(l)) for c in Counter(l).values())/8
  print(name,order,'nonzero',len(nonzero),'zerorows',round(eqrow/n,2),'ent',round(entropy),'runs ideal',round(enc(runs)+enc(nonzero)),flush=True)

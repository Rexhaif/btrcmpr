from pathlib import Path
p=Path('bench/local/squash-opt/lab/src')
f=p/'lz.rs'; f.write_text(f.read_text()+'\npub(crate) mod compact;\n')
f=p/'grammar/worddag.rs';f.write_text(f.read_text().replace('fn encode_with(s:', 'pub(crate) fn encode_with(s:'))
k={}
for b in [12,14,16,18]:
 for q in [1,2]:
  for l in ['false','true']: k[f'q{q}-{b}-{l}']=f'lz::quick_impl::<{q},{b},{l},2>(s,false)'
 for width in [5,6]:k[f'pair{width}-{b}']=f'lz::paired_cost::<{width},{b},2,true,21,2,true,14>(s)'
 for deep in ['false','true']:
  k[f'legacy{b}-{deep}']=f'lz::legacy::<false,{b},{b+1},{deep},2>(s)'
 for lazy,rep,fill in [('false','false',1),('true','true',2),('true','true',6)]:k[f'tri{b}-{lazy}{fill}']=f'lz::compact::encode::<{lazy},{rep},{fill}>(s,{b})'
for cap in [0,64,256,1024,4096]:k[f'word{cap}']=f'grammar::worddag::encode_with(s,{cap},32,3)'
for lv in [1,3,10,22]:k[f'base{lv}']=f'encode_preset(s,Preset::new({lv}).unwrap()).unwrap()'
f=p/'lib.rs';f.write_text(f.read_text()+'\npub fn candidates()->&\'static [&\'static str]{&['+','.join('"'+n+'"' for n in k)+']}\npub fn candidate(s:&[u8],k:&str)->Vec<u8>{match k{'+','.join('"'+n+'"=>'+code for n,code in k.items())+',_=>unreachable!()}}\n')

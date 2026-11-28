use std::{collections::HashMap,fs};
#[link(name="liblz4.so.1",kind="dylib",modifiers="+verbatim")]unsafe extern "C"{fn LZ4_compress_default(s:*const u8,d:*mut u8,n:i32,c:i32)->i32;}
#[link(name="libzstd.so.1",kind="dylib",modifiers="+verbatim")]unsafe extern "C"{fn ZSTD_compress(p:*mut u8,sz:usize,s:*const u8,n:usize,l:i32)->usize;}
fn comp(s:&[u8])->[usize;3]{if s.is_empty(){return[0;3];}let mut v=vec![0;s.len()+s.len()/100+1024];unsafe{[s.len(),LZ4_compress_default(s.as_ptr(),v.as_mut_ptr(),s.len()as i32,v.len()as i32)as usize,ZSTD_compress(v.as_mut_ptr(),v.len(),s.as_ptr(),s.len(),1)]}}
fn main(){let data=fs::read("bench/data/squash-extra/kennedy.xls").unwrap();let w=13;for order in [1,2]{for cap in [8,32,64,128,254,1024] {let mut totals=[0;3];let mut hits=0;let mut cnt=0;
for block in data.chunks(257472){let mut prev=[0u8;16];let mut dprev=[0u8;16];let mut freq=HashMap::new();let mut ids=vec![];let mut pool=vec![];let mut counts=vec![];
 for r in block.chunks_exact(w){let mut v=[0;16];for j in 0..w{let d=r[j].wrapping_sub(prev[j]);prev[j]=r[j];v[j]=if order==2{d.wrapping_sub(dprev[j])}else{d};dprev[j]=d;}
 let n=*freq.entry(v).or_insert_with(||{pool.push(v);counts.push(0);pool.len()-1});ids.push(n);counts[n]+=1;}
 let mut ord:Vec<_>=(0..pool.len()).collect();ord.sort_unstable_by_key(|&i|(std::cmp::Reverse(counts[i]),pool[i]));ord.truncate(cap);
 let mut map=vec![cap;pool.len()];let mut dict=vec![];for (j,&id) in ord.iter().enumerate(){map[id]=j;dict.extend_from_slice(&pool[id][..w]);}
 let(mut ix,mut exceptions,mut hi)=(vec![],vec![],vec![]);for id in ids{let r=map[id];cnt+=1; if r==cap{exceptions.extend_from_slice(&pool[id][..w]);}else{hits+=1;}ix.push(r as u8);if cap>255{hi.push((r>>8)as u8);}}
 for s in [dict,ix,hi,exceptions]{for (t,v) in totals.iter_mut().zip(comp(&s)){*t+=v;}}
}println!("{order} {cap} {totals:?} hits {:.3}",hits as f64/cnt as f64);}}}

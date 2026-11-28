use std::{collections::{HashMap,BTreeMap},fs};
#[link(name="liblz4.so.1",kind="dylib",modifiers="+verbatim")]unsafe extern "C"{fn LZ4_compress_default(s:*const u8,d:*mut u8,n:i32,c:i32)->i32;}
#[link(name="libzstd.so.1",kind="dylib",modifiers="+verbatim")]unsafe extern "C"{fn ZSTD_compress(p:*mut u8,sz:usize,s:*const u8,n:usize,l:i32)->usize;}
fn comp(s:&[u8])->[usize;2]{if s.is_empty(){return[0;2];}let mut v=vec![0;s.len()+s.len()/100+1024];unsafe{[LZ4_compress_default(s.as_ptr(),v.as_mut_ptr(),s.len()as i32,v.len()as i32)as usize,ZSTD_compress(v.as_mut_ptr(),v.len(),s.as_ptr(),s.len(),1)]}}
fn main(){let inp=fs::read("bench/data/squash-extra/nci").unwrap();let n=1<<20;let s=&inp[(inp.len()/3)..][..n];
for mode in 0..10{let mut lens=BTreeMap::new();for l in s.split_inclusive(|&c|c==10){*lens.entry(l.len()).or_insert(0usize)+=1;}
let mut cand:Vec<_>=lens.iter().filter(|(w,_)|**w<180&&**w>=12).map(|(&w,&n)|(n,w)).collect();cand.sort_unstable_by_key(|(n,w)|(std::cmp::Reverse(n*w),*w));let ws=[cand[0].1,cand[1].1];let mut ls=[vec![],vec![]];let mut other=vec![];let mut order=vec![];for l in s.split_inclusive(|&c|c==10){if let Some(k)=ws.iter().position(|&v|v==l.len()){ls[k].push(l);order.push(k as u8);}else{order.push(2);order.extend_from_slice(&(l.len()as u16).to_le_bytes());other.extend_from_slice(l);}}
let mut all=vec![order,other];
for (idx,rows) in ls.into_iter().enumerate(){let w=ws[idx];let mut dictionary=HashMap::new();let mut pool=vec![];let mut ids=vec![];for l in &rows{let key=*l;ids.push(*dictionary.entry(key).or_insert_with(||{pool.push(key);pool.len()-1}));}let mut ord:Vec<_>=(0..pool.len()).collect();ord.sort_unstable_by_key(|&i|pool[i]);let mut map=vec![0;pool.len()];for(i,&j)in ord.iter().enumerate(){map[j]=i;}
for b in [0,1]{all.push(ids.iter().map(|&id|(map[id]>>(b*8))as u8).collect());}let unique:Vec<&[u8]>=ord.iter().map(|&i|pool[i]).collect();
let mut a=vec![];let mut b=vec![];let mut c=vec![];
if mode<3{let prev=vec![0;w];let mut p=prev.as_slice();for &l in &unique{let lo=l.iter().zip(p).take_while(|(a,b)|a==b).count();let hi=if mode==0{0}else{l[lo..].iter().rev().zip(p[lo..].iter().rev()).take_while(|(a,b)|a==b).count()};a.push(lo as u8);b.push(hi as u8);if mode<2{c.extend_from_slice(&l[lo..w-hi]);}else{c.extend(l[lo..w-hi].iter().zip(&p[lo..w-hi]).map(|(x,y)|x^y));}p=l;}}
else if mode<5{let prev=vec![0;w];let mut p=prev.as_slice();for &l in &unique{for j in (0..w).step_by(8){let mut mask=0;for k in 0..(w-j).min(8){if l[j+k]!=p[j+k]{mask|=1<<k;c.push(if mode==3{l[j+k]}else{l[j+k]^p[j+k]});}}a.push(mask); }p=l;}}
else if mode==5{for k in 0..w{c.extend(unique.iter().map(|l|l[k]));}}
else{let mut start=0;while start<w{let mut end=start+1;while end<w&&rows.iter().take(64).filter(|r|r[end]==32).count()>=56{end+=1;}while end<w&&rows.iter().take(64).filter(|r|r[end]==32).count()<56{end+=1;}
let mut cells:Vec<_>=unique.iter().map(|l|&l[start..end]).collect();cells.sort_unstable();cells.dedup();let lookup:HashMap<_,_>=cells.iter().copied().enumerate().map(|(i,k)|(k,i)).collect();
if mode==6||mode==8{for i in 0..end-start{for l in &cells{a.push(l[i]);}}}else{let zero=vec![0;end-start];let mut p=zero.as_slice();for &l in &cells{let lo=l.iter().zip(p).take_while(|(a,b)|a==b).count();a.push(lo as u8);c.extend_from_slice(&l[lo..]);p=l;}}
if cells.len()>1{let v:Vec<_>=unique.iter().map(|l|lookup[&l[start..end]]).collect();for k in 0..(usize::BITS-(cells.len()-1).leading_zeros()).div_ceil(8){if mode<=7{b.extend(v.iter().map(|&i|(i>>(k*8))as u8));}else{let mut p=0;for &i in &v{let val=(i>>(k*8))as u8;b.push(val.wrapping_sub(p));p=val;}}}}
start=end;}}
all.extend([a,b,c]);}let flat:Vec<u8>=all.concat();println!("{mode} {:?} plain {}",comp(&flat),flat.len());}}

use std::{fs,collections::HashMap};
#[link(name="liblz4.so.1",kind="dylib",modifiers="+verbatim")]unsafe extern "C"{fn LZ4_compress_default(s:*const u8,d:*mut u8,n:i32,c:i32)->i32;}
#[link(name="libzstd.so.1",kind="dylib",modifiers="+verbatim")]unsafe extern "C"{fn ZSTD_compress(p:*mut u8,sz:usize,s:*const u8,n:usize,l:i32)->usize;}
fn comp(s:&[u8])->[usize;2]{if s.is_empty(){return[0;2];}let mut v=vec![0;s.len()+s.len()/100+1024];unsafe{[LZ4_compress_default(s.as_ptr(),v.as_mut_ptr(),s.len()as i32,v.len()as i32)as usize,ZSTD_compress(v.as_mut_ptr(),v.len(),s.as_ptr(),s.len(),1)]}}
fn token(b:&[u8],i:usize)->Option<(i32,usize)>{if b[i]!=41{return None;}let mut j=i+1;let neg=b.get(j)==Some(&45);j+=neg as usize;let start=j;let mut v=0;while j<b.len()&&j-start<5&&b[j].is_ascii_digit(){v=v*10+i32::from(b[j]-48);j+=1;}if j==start||b.get(j)!=Some(&40)||b[start]==48&&(j-start>1||neg){return None;}Some((if neg{-v}else{v},j+1))}
fn main(){let s=fs::read("bench/data/squash-extra/reymont").unwrap();
for mode in 0..9{let mut total=[0;2];for b in s.chunks(512<<10){
 let mut freq=HashMap::new();let mut i=0;while i<b.len(){if let Some((v,j))=token(b,i){*freq.entry(v).or_insert(0usize)+=1;i=j;}else{i+=1;}}
 let mut vals:Vec<_>=freq.keys().copied().collect();vals.sort_unstable_by_key(|v|(std::cmp::Reverse(freq[v]),*v));let rank:HashMap<_,_>=vals.iter().copied().enumerate().map(|(j,v)|(v,j)).collect();
 let mut buf=vec![];let mut side:Vec<Vec<u8>>=(0..128).map(|_|vec![]).collect();let mut i=0;let mut last=0;
 while i<b.len(){if let Some((v,j))=token(b,i){let r=rank[&v];let idx=match mode{0=>r.min(125),1=>if v < -100 {125}else{r.min(125)},2=>if v.abs()<=100{r.min(124)}else{125},3=>(if v< -100{0}else{1+((v+104).clamp(0,240)as usize)/8}).min(125),4=>if v.abs()<=2{1}else if v< -100{0}else{2+((v+104).clamp(0,240)as usize)/10},5=>if v< -100{0}else if v.abs()<3{1}else{2},6=>0,7=>if v< -100{0}else{r.min(123)+1},_=>if v< -100{0}else if v.abs()<3{1}else{2+((v+104).clamp(0,240)as usize)/10}};
 buf.push(128+idx as u8);
 if mode==0&&r>=125 || (1..=2).contains(&mode)&&idx==125|| (3..=6).contains(&mode)||mode>=7&&idx==0 || mode==8&&idx!=0{if mode>=7&&idx==0{let diff=v-last;last=v;let z=((diff<<1)^(diff>>31))as usize;side[idx].push(z.min(255)as u8);if z>=255{side[idx].extend_from_slice(&(v as i16).to_le_bytes());}}else{side[idx].push(r.min(255)as u8);if r>=255{side[idx].extend_from_slice(&(r as u16).to_le_bytes());}}}
 i=j;
 }else{if b[i]>=128{buf.push(255);}buf.push(b[i]);i+=1;}}
 let mut wire=Vec::new();for v in &vals{wire.extend_from_slice(&(*v as i16).to_le_bytes());}wire.extend(buf);for c in side{wire.extend(c);}let z=comp(&wire);total[0]+=z[0];total[1]+=z[1];
 }println!("{mode} {total:?}");}}

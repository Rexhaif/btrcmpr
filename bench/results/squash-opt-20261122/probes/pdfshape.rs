use std::{fs,collections::HashMap};
#[link(name="liblz4.so.1",kind="dylib",modifiers="+verbatim")]unsafe extern "C"{fn LZ4_compress_default(s:*const u8,d:*mut u8,n:i32,c:i32)->i32;}
#[link(name="libzstd.so.1",kind="dylib",modifiers="+verbatim")]unsafe extern "C"{fn ZSTD_compress(p:*mut u8,sz:usize,s:*const u8,n:usize,l:i32)->usize;}
fn comp(s:&[u8])->[usize;2]{if s.is_empty(){return[0;2];}let mut v=vec![0;s.len()+s.len()/100+1024];unsafe{[LZ4_compress_default(s.as_ptr(),v.as_mut_ptr(),s.len()as i32,v.len()as i32)as usize,ZSTD_compress(v.as_mut_ptr(),v.len(),s.as_ptr(),s.len(),1)]}}
fn main(){let s=fs::read("bench/data/squash-extra/reymont").unwrap();for mode in 0..8{let(mut total,mut pairs)=([0usize;2],0);for b in s.chunks(512<<10){let mut text=vec![];let mut codes=vec![];let mut sizes=vec![];let mut dict=HashMap::new();let mut spell=vec![];let mut values=vec![];let mut by:Vec<Vec<u8>>=(0..256).map(|_|vec![]).collect();let mut sx=vec![];let(mut i,mut a)=(0,0);while i+3<=b.len(){if b[i]!=b')'{i+=1;continue;}let mut j=i+1;let neg=b[j]==b'-';if neg{j+=1;}let mut val=0;let q=j;while j<b.len()&&b[j].is_ascii_digit()&&j-q<5{val=val*10+(b[j]-48)as i32;j+=1;}if j==q||b.get(j)!=Some(&b'('){i+=1;continue;}
text.extend_from_slice(&b[a..i]);if mode&1!=0&&val>64{text.push(32);}
let l=i-a;sizes.push(l.min(255)as u8);if l>=255{sx.extend_from_slice(&(l as u32).to_le_bytes());}
let key=&b[i+1..j];let id=*dict.entry(key).or_insert_with(||{spell.push(key.len()as u8);spell.extend_from_slice(key);values.push(if neg{-val}else{val});values.len()-1});codes.push(id.min(255)as u8);if id>=255{sx.extend_from_slice(&(id as u16).to_le_bytes());}
if mode&4!=0{let x=b.get(i.wrapping_sub(1)).copied().unwrap_or(0);let y=b.get(j+1).copied().unwrap_or(0);by[((x&15)*16+(y&15))as usize].push(id.min(255)as u8);}
i=j+1;a=i;pairs+=1;}text.extend_from_slice(&b[a..]);if mode&4!=0{codes=by.concat();}
let mut wire=vec![];if mode&2!=0{for (s,c)in sizes.iter().zip(&codes){wire.extend([*s,*c]);}}else{wire.extend(sizes);wire.extend(codes);}wire.extend(sx);wire.extend(spell);wire.extend(text);let c=comp(&wire);total[0]+=c[0];total[1]+=c[1];}println!("{mode} {pairs} {total:?}");}}

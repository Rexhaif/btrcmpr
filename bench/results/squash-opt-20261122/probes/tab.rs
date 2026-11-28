use std::{collections::{HashMap,BTreeMap},fs,env};
#[link(name="liblz4.so.1",kind="dylib",modifiers="+verbatim")]unsafe extern "C"{fn LZ4_compress_default(s:*const u8,d:*mut u8,n:i32,c:i32)->i32;}
#[link(name="libzstd.so.1",kind="dylib",modifiers="+verbatim")]unsafe extern "C"{fn ZSTD_compress(p:*mut u8,sz:usize,s:*const u8,n:usize,l:i32)->usize;}
fn comp(s:&[u8])->[usize;2]{let mut v=vec![0;s.len()+s.len()/100+1024];unsafe{[LZ4_compress_default(s.as_ptr(),v.as_mut_ptr(),s.len()as i32,v.len()as i32)as usize,ZSTD_compress(v.as_mut_ptr(),v.len(),s.as_ptr(),s.len(),1)]}}
fn size(v:Vec<Vec<u8>>)->[usize;2]{let mut sizes=[0;2];for s in v{if s.is_empty(){continue}let a=comp(&s);for j in 0..2 {sizes[j]+=a[j].min(s.len())+5;}}sizes}
fn main(){for p in env::args().skip(1){let input=fs::read(p).unwrap();let n=input.len().min(1<<20);let s=&input[(input.len()/3).min(input.len()-n)..][..n];let mut groups:BTreeMap<usize,Vec<&[u8]>>=BTreeMap::new();let mut order=vec![];for l in s.split_inclusive(|&x|x==10){order.push(l.len().min(255)as u8);groups.entry(l.len()).or_default().push(l);}
println!("base {:?} sizes {:?}",comp(s),groups.iter().map(|(n,r)|(*n,r.len())).filter(|x|x.1>32).collect::<Vec<_>>());
for tile in [0,1,2,3,4,5,6,7,8,10,11,12,14,16,22,32,64,128]{
 let mut rs=vec![];for byfreq in [false,true]{for transpose in [false,true]{let mut streams=vec![order.clone()];let mut other=vec![];
 for (&w,ls) in &groups{if ls.len()<32||w>256 {for l in ls{other.extend_from_slice(l)}continue;}
 let mut start=0;while start<w {let end=if tile==0 {let mut end=start+1;while end<w&&ls.iter().take(64).filter(|l|l[end]==b' ').count()>=56{end+=1;}while end<w&&ls.iter().take(64).filter(|l|l[end]==b' ').count()<56{end+=1;}end}else{(start+tile).min(w)};let mut h=HashMap::new();let mut v=vec![];let mut ids=vec![];let mut cnt=vec![];for l in ls{let x=&l[start..end];let id=*h.entry(x).or_insert_with(||{v.push(x);cnt.push(0);v.len()-1});ids.push(id);cnt[id]+=1;}
 let mut ord:Vec<_>=(0..v.len()).collect();if byfreq{ord.sort_unstable_by_key(|&i|(std::cmp::Reverse(cnt[i]),v[i]));}else{ord.sort_unstable_by_key(|&i|v[i]);}
 let mut m=vec![0;v.len()];let mut dict=vec![];for(r,&id)in ord.iter().enumerate(){dict.extend_from_slice(v[id]);m[id]=r;}if transpose {let a=dict; dict=(0..end-start).flat_map(|c|a[c..].iter().step_by(end-start).copied()).collect();}
 streams.push(dict);if v.len()>1{for b in 0..((usize::BITS-(v.len()-1).leading_zeros()) as usize).div_ceil(8){streams.push(ids.iter().map(|&i|(m[i]>>(8*b))as u8).collect());}}
 start=end;
 }
 }streams.push(other);rs.push((size(streams),byfreq,transpose));}} println!("tile {tile} {rs:?}");}
}}

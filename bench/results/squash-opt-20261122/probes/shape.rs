use std::{collections::BTreeMap,fs};
use btrcmpr::{encode_preset,Preset};
fn comp(b:&[u8])->usize{encode_preset(b,Preset::new(1).unwrap()).unwrap().len()}
fn strengths(b:&[u8])->Vec<(i32,usize)> {
 let m=(b.len()/4).min(1024); if m<2{return vec![];}
 let mut sc=vec![0;m+1];
 let mut rng=123u32;
 for _ in 0..512 {rng=rng.wrapping_mul(1664525).wrapping_add(1013904223);let i=m+((rng as u64*(b.len()-m) as u64)>>32) as usize;let x=b[i];
 for d in 1..=m{let y=b[i-d];sc[d]+=if x==y{4}else if x>>4==y>>4{1}else{0}}}
 let mut v:Vec<_>=(1..=m).map(|d|(sc[d],d)).collect();v.sort_by_key(|&(s,d)|(std::cmp::Reverse(s),d));v
}
fn main(){for name in std::env::args().skip(1){let p=std::path::Path::new(&name);let data=fs::read(p).unwrap();
 let n=data.len().min(256<<10);let sc=if data.len()<=n{0}else{(data.len()/3)&!4095};let b=&data[sc..sc+n];let ranks=strengths(b);
 let mut strides:Vec<_>=ranks.iter().take(9).map(|x|x.1).collect();strides.extend([1,2,4,8]);strides.sort_unstable();strides.dedup();
 let mut rs=vec![(comp(b),"raw".to_string())];
 for d in strides{
  for mode in 0..5{
   let mut x=vec![0;n];let trans=mode<3;let mut k=0;
   if trans{for c in 0..d {for j in (c..n).step_by(d){let prev=if j>=d{b[j-d]}else{0};x[k]=match mode{0=>b[j],1=>b[j]^prev,_=>b[j].wrapping_sub(prev)};k+=1;}}}
   else {for j in 0..n {let prev=if j>=d{b[j-d]}else{0};x[j]=if mode==3{b[j]^prev}else{b[j].wrapping_sub(prev)};}}
   rs.push((comp(&x),format!("s{d}m{mode}")));
  }
 }
 for mode in 0..4{
  let lines:Vec<_>=b.split_inclusive(|&x|x==10).collect();let mut groups:BTreeMap<usize,Vec<&[u8]>>=BTreeMap::new();
  let mut lengths=vec![];for &l in &lines {groups.entry(l.len()).or_default().push(l);lengths.extend_from_slice(&(l.len() as u32).to_le_bytes());}
  let mut x=vec![];for (n,ls) in groups{if ls.len()>=4&&n<=2048&&mode<3{for col in 0..n{let mut last=0;for l in &ls{let v=l[col];x.push(if mode==0{v}else if mode==1{v^last}else{v.wrapping_sub(last)});last=v;}}}else{for l in ls{x.extend_from_slice(l);}}}
  rs.push((comp(&x)+comp(&lengths),format!("line{mode}")));
 }
 for mode in 0..2{
  let mut h=vec![];let mut body=vec![];let mut last:&[u8]=&[];let mut bylen:BTreeMap<usize,&[u8]>=BTreeMap::new();
  for l in b.split_inclusive(|&x|x==10){let prev=if mode==0{last}else{bylen.insert(l.len(),l).unwrap_or(&[])};let same=l.iter().zip(prev).take_while(|(a,b)|a==b).count();let end=l[same..].iter().rev().zip(prev[same..].iter().rev()).take_while(|(a,b)|a==b).count();for v in [l.len(),same,end]{h.extend_from_slice(&(v as u32).to_le_bytes());}body.extend_from_slice(&l[same..l.len()-end]);last=l;}
  rs.push((comp(&body)+comp(&h),format!("front{mode}")));
 }
 let raw=rs[0].0;rs.sort();println!("{} base={} ranks={:?} best={:?}",p.file_name().unwrap().to_str().unwrap(),raw,&ranks[..4],&rs[..5]);
}}

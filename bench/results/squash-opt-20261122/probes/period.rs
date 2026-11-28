use std::{env,fs};fn main(){for path in env::args().skip(1){let data=fs::read(&path).unwrap();let mut bests=vec![];for k in 0..4{let s=&data[k*data.len()/4..(k+1)*data.len()/4];if s.len()<4096{continue;}let mut a=vec![0i32;1025];let mut rng=5637u32;let mut text=0;let mut zeros=0;for _ in 0..128{rng=rng.wrapping_mul(1664525).wrapping_add(1013904223);let i=1024+((rng as u64*(s.len()-1024) as u64)>>32) as usize;let v=s[i];zeros+=(v==0) as usize;text+=(32..127).contains(&v) as usize;for (z,&b) in a[1..].iter_mut().zip(s[i-1024..i].iter().rev()){*z+=if v==b{4}else{(v>>4==b>>4) as i32};}}
let m=a[1..].iter().sum::<i32>()/1024;
let select=|lo,hi|{let max=*a[lo..=hi].iter().max().unwrap();let d=(lo..=hi).find(|&d|a[d]>=m+((max-m)*9/10).max(4)).unwrap_or(lo); (d,a[d]-m)};
bests.push((text,zeros,m,select(2,128),select(2,1024)));}
println!("{} {:?}",path,bests);}}

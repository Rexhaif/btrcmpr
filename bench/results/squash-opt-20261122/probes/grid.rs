use std::{fs,env};
fn fit(mut v:Vec<f64>)->Option<f64>{
 if v.len()<32||v.iter().any(|x|!x.is_finite() || x.abs()>1e30){return None;}
 v.sort_unstable_by(|a,b|a.total_cmp(b));let peak=v[0].abs().max(v[v.len()-1].abs());if peak<1e-25{return None;}
 let d:Vec<_>=v.windows(2).map(|a|a[1]-a[0]).filter(|&x|x>peak*1e-11).collect();if d.len()<v.len()/4{return None;}
 let small=d.iter().copied().reduce(f64::min)?;
 for divisor in 1..=128{let mut step=small/(divisor as f64);if peak/step>2.0e9{break;}
 let mut ok=0;let(mut xy,mut xx)=(0.,0.);
 for &x in &d{let n=(x/step).round();if (x/step-n).abs()<0.025{ok+=1;xy+=x*n;xx+=n*n;}}
 if ok*40<d.len()*39||xx==0.{continue;}step=xy/xx;let(mut xy,mut xx,mut good)=(0.,0.,0);
 for &x in &v{let k=(x/step).round();if (x/step-k).abs()<0.10{good+=1;xy+=x*k;xx+=k*k;}}
 if good*40<v.len()*39||xx==0.{continue;}step=xy/xx;
 if v.iter().filter(|&&x|(x/step-(x/step).round()).abs()<1e-4).count()*40>=v.len()*39{return Some(step);}
 }None
}
fn main(){let s=fs::read(env::args().nth(1).unwrap()).unwrap();let w=28;for idx in [0,1,4,7,12] {let p=&s[idx*524288..];let start=w*((p.len().min(500000)/2)/w);for a in 0..w{let v=(0..256).map(|i|f64::from_le_bytes(p[start+a+i*w..][..8].try_into().unwrap())).collect();if let Some(k)=fit(v){let mut n=0;let mut h=[0;65];let mut hi=0;let mut sum=0.0;for r in p[a..].chunks_exact(w).take(18000){let x=f64::from_le_bytes(r[..8].try_into().unwrap());let q=(x/k).round();let b=(x.to_bits() as i64).wrapping_sub((q*k).to_bits()as i64);let z=((b<<1)^(b>>63))as u64;h[(64-z.leading_zeros())as usize]+=1;n+=1;hi=hi.max(q.abs()as i64);sum+=f64::from((64-z.leading_zeros())as u8);}println!("{idx} {a} {k:e} n {n} max {hi} residual {:.2} bins {:?}",sum/n as f64,&h[..8]);}}}}

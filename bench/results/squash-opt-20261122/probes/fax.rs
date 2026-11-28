use std::fs;
#[link(name="liblz4.so.1",kind="dylib",modifiers="+verbatim")]unsafe extern "C"{fn LZ4_compress_default(s:*const u8,d:*mut u8,n:i32,c:i32)->i32;}
#[link(name="libzstd.so.1",kind="dylib",modifiers="+verbatim")]unsafe extern "C"{fn ZSTD_compress(p:*mut u8,sz:usize,s:*const u8,n:usize,l:i32)->usize;}
fn comp(s:&[u8])->[usize;2]{if s.is_empty(){return[0;2];}let mut v=vec![0;s.len()+s.len()/100+1024];unsafe{[LZ4_compress_default(s.as_ptr(),v.as_mut_ptr(),s.len()as i32,v.len()as i32)as usize,ZSTD_compress(v.as_mut_ptr(),v.len(),s.as_ptr(),s.len(),1)]}}
fn main(){let s=fs::read("bench/data/squash-extra/ptt5").unwrap();let w=216;for group in [1,2,4,8,16,32]{for nr in [3,7,9,14]{for penalty in [0,2]{
 let mut op=vec![];let mut xors=vec![];let mut prev=vec![0;w];let mut prev2=vec![0;w];
 for row in s.chunks_exact(w){for j in (0..w).step_by(group){let end=(j+group).min(w);let mut costs=[0u32;14];let mut values=vec![];
 for i in j..end{let p=prev[i];let l=(p<<1)|if i+1<w{prev[i+1]>>7}else{0};let r=(p>>1)|if i>0{prev[i-1]<<7}else{0};let d=prev2[i];let pred=[p,l,r,p|l,p|r,p&l,p&r,p|l|r,p&l&r,p^(p^d),p|(p&!d)<<1,p|(p&!d)>>1,p&!((!p&d)<<1),p&!((!p&d)>>1)];for k in 0..nr{let x=row[i]^pred[k];costs[k]+=x.count_ones()+2*u32::from(x!=0);}values.push(pred);}
 let k=(0..nr).min_by_key(|&k|costs[k]+if k==0{0}else{penalty}).unwrap();op.push(k as u8);for(i,v)in values.iter().enumerate(){xors.push(row[j+i]^v[k]);}}
 prev2.copy_from_slice(&prev);prev.copy_from_slice(row);}
 let mut sparse=vec![];let mut values=vec![];for chunk in xors.chunks(8){let mut mask=0;for(i,&x)in chunk.iter().enumerate(){if x!=0{mask|=1<<i;values.push(x);}}sparse.push(mask);}
 let a=comp(&op);let b=comp(&xors);let c=comp(&sparse);let d=comp(&values);println!("{group} {nr} {penalty} {} {} {} {}",a[0]+b[0],a[1]+b[1],a[0]+c[0]+d[0],a[1]+c[1]+d[1]);
}}}}

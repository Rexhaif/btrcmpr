use std::slice;
const S:usize=8161;const A:usize=48;
#[unsafe(no_mangle)] pub unsafe extern "C" fn cpu_score(data:*const u16,samples:usize,anchors:*const u32,jobs:usize,out:*mut u32,reorder:bool) {
 let data=unsafe{slice::from_raw_parts(data,samples)};let aa=unsafe{slice::from_raw_parts(anchors,jobs*A)};let scores=unsafe{slice::from_raw_parts_mut(out,jobs*S)};
 std::thread::scope(|s| {
  for (aa,oo) in aa.chunks(2*A).zip(scores.chunks_mut(2*S)){
   s.spawn(move|| {
    for (a,o) in aa.chunks_exact(A).zip(oo.chunks_exact_mut(S)){
     if !reorder {
      for (di,v) in o.iter_mut().enumerate(){let d=di+32;let mut acc=0u32;for &i in a{let i=i as usize;acc+=u32::from(data[i].abs_diff(data[i-d])).min(256);}*v=acc;}
     } else {
      o.fill(0);
      for &i in a{let i=i as usize;let v=data[i];let rr=&data[i-8192..=i-32]; for (out,&q) in o.iter_mut().zip(rr.iter().rev()){*out+=u32::from(v.abs_diff(q)).min(256);}}
     }
    }
   });
  }
 });
}

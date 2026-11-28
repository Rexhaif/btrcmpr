#include <stdint.h>
#include <stddef.h>
#include <arm_neon.h>
#include <pthread.h>
typedef struct {const uint16_t *src;uint32_t *dst;size_t a,b,block;int simd;} job;
static void *widths(void *arg){job j=*(job*)arg;
 for(size_t i=j.a;i<j.b;i++){const uint16_t*s=j.src+16*i;uint16_t prev=i%j.block==0?0:s[-1], all=0;
  if(j.simd){uint16x8_t x=vld1q_u16(s), y=vld1q_u16(s+8);uint16x8_t p=vsubq_u16(x,vextq_u16(vdupq_n_u16(prev),x,7)),q=vsubq_u16(y,vextq_u16(x,y,7));p=veorq_u16(vshlq_n_u16(p,1),vreinterpretq_u16_s16(vshrq_n_s16(vreinterpretq_s16_u16(p),15)));q=veorq_u16(vshlq_n_u16(q,1),vreinterpretq_u16_s16(vshrq_n_s16(vreinterpretq_s16_u16(q),15)));all=vmaxvq_u16(vorrq_u16(p,q));}
  else for(int k=0;k<16;k++){uint16_t d=s[k]-prev;prev=s[k];all|=(uint16_t)((d<<1)^((int16_t)d>>15));}
  j.dst[i]=all?32-__builtin_clz((unsigned)all):0;
 }return 0;}
void cpu_score(const uint16_t*s,size_t groups,size_t block,uint32_t*out,int simd){pthread_t t[3];job j[4];for(int k=0;k<4;k++){j[k]=(job){s,out,groups*k/4,groups*(k+1)/4,block,simd};if(k!=3)pthread_create(t+k,0,widths,j+k);else widths(j+k);}for(int k=0;k<3;k++)pthread_join(t[k],0);}

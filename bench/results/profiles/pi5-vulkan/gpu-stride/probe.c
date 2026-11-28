#include <vulkan/vulkan.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <assert.h>
#include <time.h>
#include <stdbool.h>
#define V(x) do{VkResult r=(x);if(r){fprintf(stderr,"VK error %d at line %d\n",r,__LINE__);exit(1);}}while(0)
#define ST(t,v,...) (t){.sType=VK_STRUCTURE_TYPE_##v,__VA_ARGS__}
#define SB VK_BUFFER_USAGE_STORAGE_BUFFER_BIT
#define N 8161
#define A 48
#define J 8
extern void cpu_score(const uint16_t*,size_t,const uint32_t*,size_t,uint32_t*,bool);
typedef struct{VkBuffer b;VkDeviceMemory m;void *p;size_t n;} Buf;
static VkDevice dev;static VkPhysicalDevice gpu;
double now(){struct timespec t;clock_gettime(CLOCK_MONOTONIC,&t);return t.tv_sec+t.tv_nsec*1e-9;}
static void*readfile(char*n,size_t*s){FILE*f=fopen(n,"rb");assert(f);fseek(f,0,SEEK_END);*s=ftell(f);rewind(f);void*p=malloc(*s);assert(fread(p,1,*s,f)==*s);fclose(f);return p;}
static Buf buf(size_t n){
 Buf b={.n=n};
 VkBufferCreateInfo bc=ST(VkBufferCreateInfo,BUFFER_CREATE_INFO,.size=n,.usage=SB);
 V(vkCreateBuffer(dev,&bc,0,&b.b)); VkMemoryRequirements req;vkGetBufferMemoryRequirements(dev,b.b,&req);
 VkPhysicalDeviceMemoryProperties mp;vkGetPhysicalDeviceMemoryProperties(gpu,&mp);
 uint32_t i,best=~0u;for(i=0;i<mp.memoryTypeCount;i++){
  int flags=mp.memoryTypes[i].propertyFlags;int need=VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT|VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
  if((req.memoryTypeBits&(1u<<i))&&(flags&need)==need){best=i;if(flags&VK_MEMORY_PROPERTY_HOST_CACHED_BIT)break;}
 }
 assert(best!=~0u);
 VkMemoryAllocateInfo ma=ST(VkMemoryAllocateInfo,MEMORY_ALLOCATE_INFO,.allocationSize=req.size,.memoryTypeIndex=best);V(vkAllocateMemory(dev,&ma,0,&b.m));V(vkBindBufferMemory(dev,b.b,b.m,0));V(vkMapMemory(dev,b.m,0,n,0,&b.p));return b;
}
int main(int argc,char**argv){assert(argc==3);size_t bytes,z;uint16_t*data=readfile(argv[1],&bytes);assert(bytes==8474240);void*spv=readfile(argv[2],&z);VkInstance ins;
 VkApplicationInfo app=ST(VkApplicationInfo,APPLICATION_INFO,.pApplicationName="stride",.apiVersion=VK_API_VERSION_1_1);
 VkInstanceCreateInfo ic=ST(VkInstanceCreateInfo,INSTANCE_CREATE_INFO,.pApplicationInfo=&app);V(vkCreateInstance(&ic,0,&ins));
 uint32_t n=1;V(vkEnumeratePhysicalDevices(ins,&n,&gpu));assert(n==1);
 VkPhysicalDeviceProperties prop;vkGetPhysicalDeviceProperties(gpu,&prop);assert(prop.deviceType==VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU);fprintf(stderr,"%s\n",prop.deviceName);
 VkQueueFamilyProperties qp[32];n=32;vkGetPhysicalDeviceQueueFamilyProperties(gpu,&n,qp);
 uint32_t qi=0;while(qi<n&&!(qp[qi].queueFlags&VK_QUEUE_COMPUTE_BIT))qi++;assert(qi<n);
 float pri=1;VkDeviceQueueCreateInfo qci=ST(VkDeviceQueueCreateInfo,DEVICE_QUEUE_CREATE_INFO,.queueFamilyIndex=qi,.queueCount=1,.pQueuePriorities=&pri);
 VkDeviceCreateInfo dc=ST(VkDeviceCreateInfo,DEVICE_CREATE_INFO,.queueCreateInfoCount=1,.pQueueCreateInfos=&qci);
 V(vkCreateDevice(gpu,&dc,0,&dev));VkQueue q;vkGetDeviceQueue(dev,qi,0,&q);
 const size_t outbytes=J*N*4;Buf bb[]={buf(bytes),buf(A*J*4),buf(outbytes)};memcpy(bb[0].p,data,bytes);
 uint32_t anchors[A*J];size_t block=((bytes+J-1)/J+63)/64*64;
 for(uint32_t job=0;job<J;job++){size_t size=bytes-block*job;if(size>block)size=block;size_t samples=size/2;assert(samples/8>=8192);
 uint32_t rng=19088743;for(int j=0;j<A;j++){rng=rng*1664525u+1013904223u;anchors[job*A+j]=block*job/2+8192+2+(((uint64_t)rng*(samples-8192-3))>>32);}}
 memcpy(bb[1].p,anchors,sizeof anchors);
 VkDescriptorSetLayoutBinding binds[3]={0};for(int i=0;i<3;i++)binds[i]=(VkDescriptorSetLayoutBinding){.binding=i,.descriptorType=VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,.descriptorCount=1,.stageFlags=VK_SHADER_STAGE_COMPUTE_BIT};
 VkDescriptorSetLayoutCreateInfo dlci=ST(VkDescriptorSetLayoutCreateInfo,DESCRIPTOR_SET_LAYOUT_CREATE_INFO,.bindingCount=3,.pBindings=binds);VkDescriptorSetLayout dl;V(vkCreateDescriptorSetLayout(dev,&dlci,0,&dl));
 VkPipelineLayoutCreateInfo plci=ST(VkPipelineLayoutCreateInfo,PIPELINE_LAYOUT_CREATE_INFO,.setLayoutCount=1,.pSetLayouts=&dl);VkPipelineLayout pl;V(vkCreatePipelineLayout(dev,&plci,0,&pl));
 VkShaderModuleCreateInfo smi=ST(VkShaderModuleCreateInfo,SHADER_MODULE_CREATE_INFO,.pCode=spv,.codeSize=z);VkShaderModule mod;V(vkCreateShaderModule(dev,&smi,0,&mod));
 VkComputePipelineCreateInfo pci=ST(VkComputePipelineCreateInfo,COMPUTE_PIPELINE_CREATE_INFO,.layout=pl,.stage=ST(VkPipelineShaderStageCreateInfo,PIPELINE_SHADER_STAGE_CREATE_INFO,.stage=VK_SHADER_STAGE_COMPUTE_BIT,.module=mod,.pName="main"));VkPipeline pp;V(vkCreateComputePipelines(dev,0,1,&pci,0,&pp));
 VkDescriptorPoolSize dps={VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,3};VkDescriptorPoolCreateInfo dpi=ST(VkDescriptorPoolCreateInfo,DESCRIPTOR_POOL_CREATE_INFO,.maxSets=1,.poolSizeCount=1,.pPoolSizes=&dps);VkDescriptorPool dp;V(vkCreateDescriptorPool(dev,&dpi,0,&dp));
 VkDescriptorSetAllocateInfo dai=ST(VkDescriptorSetAllocateInfo,DESCRIPTOR_SET_ALLOCATE_INFO,.descriptorPool=dp,.descriptorSetCount=1,.pSetLayouts=&dl);VkDescriptorSet ds;V(vkAllocateDescriptorSets(dev,&dai,&ds));
 for(int i=0;i<3;i++){VkDescriptorBufferInfo bi={.buffer=bb[i].b,.range=bb[i].n};VkWriteDescriptorSet wr=ST(VkWriteDescriptorSet,WRITE_DESCRIPTOR_SET,.dstSet=ds,.dstBinding=i,.descriptorCount=1,.descriptorType=VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,.pBufferInfo=&bi);vkUpdateDescriptorSets(dev,1,&wr,0,0);}
 VkCommandPoolCreateInfo cpci=ST(VkCommandPoolCreateInfo,COMMAND_POOL_CREATE_INFO,.queueFamilyIndex=qi);VkCommandPool cp;V(vkCreateCommandPool(dev,&cpci,0,&cp));VkCommandBuffer cmd;VkCommandBufferAllocateInfo cai=ST(VkCommandBufferAllocateInfo,COMMAND_BUFFER_ALLOCATE_INFO,.commandPool=cp,.level=VK_COMMAND_BUFFER_LEVEL_PRIMARY,.commandBufferCount=1);V(vkAllocateCommandBuffers(dev,&cai,&cmd));
 VkCommandBufferBeginInfo cbi=ST(VkCommandBufferBeginInfo,COMMAND_BUFFER_BEGIN_INFO);V(vkBeginCommandBuffer(cmd,&cbi));vkCmdBindPipeline(cmd,VK_PIPELINE_BIND_POINT_COMPUTE,pp);vkCmdBindDescriptorSets(cmd,VK_PIPELINE_BIND_POINT_COMPUTE,pl,0,1,&ds,0,0);vkCmdDispatch(cmd,(N+63)/64,J,1);
 VkMemoryBarrier hb=ST(VkMemoryBarrier,MEMORY_BARRIER,.srcAccessMask=VK_ACCESS_SHADER_WRITE_BIT,.dstAccessMask=VK_ACCESS_HOST_READ_BIT);vkCmdPipelineBarrier(cmd,VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,VK_PIPELINE_STAGE_HOST_BIT,0,1,&hb,0,0,0,0);V(vkEndCommandBuffer(cmd));
 VkFence f;VkFenceCreateInfo fi=ST(VkFenceCreateInfo,FENCE_CREATE_INFO);V(vkCreateFence(dev,&fi,0,&f));VkSubmitInfo sub=ST(VkSubmitInfo,SUBMIT_INFO,.commandBufferCount=1,.pCommandBuffers=&cmd);
 uint32_t *gold=malloc(outbytes),*result=malloc(outbytes);cpu_score(data,bytes/2,anchors,J,gold,false);
 puts("round,method,ms");for(int round=-4;round<16;round++)for(int k=0;k<4;k++){
 int m=(round+4+k)%4;double start=now();
 if(m<2)cpu_score(data,bytes/2,anchors,J,result,m==1);
 else{if(m==3)memcpy(bb[0].p,data,bytes);V(vkResetFences(dev,1,&f));V(vkQueueSubmit(q,1,&sub,f));V(vkWaitForFences(dev,1,&f,VK_TRUE,UINT64_MAX));if(m==3)memcpy(result,bb[2].p,outbytes);}
 double end=now();assert(memcmp(m==2?bb[2].p:result,gold,outbytes)==0);if(round>=0)printf("%d,%d,%.6f\n",round,m,(end-start)*1e3);
 }
 fprintf(stderr,"matched %d scores per iteration\n",J*N);return 0;
}

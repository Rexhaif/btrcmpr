set -eu
r=bench/local/squash-opt/gpu-delta
cc -O3 -mcpu=native -I/tmp/btrcmpr-gpu-cdOiCc/tools/usr/include -o "$r/hybrid" "$r/hybrid.c" "$r/cpu.c" -lpthread -l:libvulkan.so.1
for run in 1 2; do
 for blocks in 3 1 5 2 6 4; do
  VK_DRIVER_FILES=/usr/share/vulkan/icd.d/broadcom_icd.json "$r/hybrid" bench/data/squash-extra/mr "$r/mask.spv" "$blocks" > "$r/hybrid-$run-$blocks.csv"
 done
done

set -eu
r=bench/local/squash-opt/gpu-delta
tools=/tmp/btrcmpr-gpu-cdOiCc/tools/usr
cc -O3 -mcpu=native -I"$tools/include" -o "$r/probe-coalesced" "$r/coalesced.c" "$r/cpu.c" -lpthread -l:libvulkan.so.1
for name in mask coalesced; do
 "$tools/bin/glslang" -V "$r/$name.comp" -o "$r/$name.spv"
 exe=probe
 if [ "$name" = coalesced ]; then exe=probe-coalesced; fi
 env VK_DRIVER_FILES=/usr/share/vulkan/icd.d/broadcom_icd.json "$r/$exe" bench/data/squash-extra/mr "$r/$name.spv" > "$r/$name.csv"
done

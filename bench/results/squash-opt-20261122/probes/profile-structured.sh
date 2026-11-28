set -eu
b=bench/local/squash-opt
tmp=$(mktemp -d)
export PERF_CTL="$tmp/ctl" PERF_ACK="$tmp/ack"
mkfifo "$PERF_CTL" "$PERF_ACK"
trap 'rm -f "$PERF_CTL" "$PERF_ACK"; rmdir "$tmp"' EXIT
for job in 'sao 3 c 15' 'sao 3 d 45' 'kennedy.xls 1 c 130' 'nci 3 d 18'; do
 set -- $job
 build=v8; if [ "$1" = kennedy.xls ]; then build=v9; fi; name=$1; lv=$2; action=$3; rep=$4
 file="$b/profiles/structured-$name-$lv-$action"
 env BTR_LEVEL="$lv" bench/local/perf record -D -1 --control="fifo:$PERF_CTL,$PERF_ACK" -q -F 991 -e cycles:u -o "$file.data" -- "$b/$build/profile" "$action" ours "bench/data/squash-extra/$name" 4 "$rep" > "$file.log" 2>&1
 bench/local/perf report --stdio -i "$file.data" --percent-limit 1.2 > "$file.txt"
done

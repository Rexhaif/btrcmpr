set -eu
b=bench/local/squash-opt
tmp=$(mktemp -d)
export PERF_CTL="$tmp/ctl" PERF_ACK="$tmp/ack"
mkfifo "$PERF_CTL" "$PERF_ACK"
trap 'rm -f "$PERF_CTL" "$PERF_ACK"; rmdir "$tmp"' EXIT
for job in 'alice29.txt 3 c 90' 'geo.protodata 1 d 260' 'samba 3 c 3' 'osdb 3 d 16' 'dickens 22 d 14'; do
 set -- $job
 name=$1; lv=$2; action=$3; rep=$4
 file="$b/profiles/v5-$name-$lv-$action"
 env BTR_LEVEL="$lv" bench/local/perf record -D -1 --control="fifo:$PERF_CTL,$PERF_ACK" -q -F 991 -e cycles:u -o "$file.data" -- "$b/v5/profile" "$action" ours "bench/data/squash-extra/$name" 4 "$rep" > "$file.log" 2>&1
 bench/local/perf report --stdio -i "$file.data" --percent-limit 1.2 > "$file.txt"
done

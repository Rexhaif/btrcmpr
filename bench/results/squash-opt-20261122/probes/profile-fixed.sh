set -eu
b=bench/local/squash-opt
tmp=$(mktemp -d)
export PERF_CTL="$tmp/ctl" PERF_ACK="$tmp/ack" LC_ALL=C
mkfifo "$PERF_CTL" "$PERF_ACK"
trap 'rm -f "$PERF_CTL" "$PERF_ACK"; rmdir "$tmp"' EXIT
for spec in 'geo.protodata 1 d 800' 'cp.html 1 c 850' 'samba 3 c 2' 'osdb 3 d 20' 'reymont 3 d 28' 'nci 1 c 5'; do
 set -- $spec
 f="$b/profiles/v20-fixed-$1-$2-$3"
 BTR_LEVEL="$2" bench/local/perf record -q -D -1 --control="fifo:$PERF_CTL,$PERF_ACK" -c 100003 -e cycles:u -o "$f.data" -- "$b/v20/profile" "$3" ours "bench/data/squash-extra/$1" 4 "$4" > "$f.log" 2>&1
 bench/local/perf report --stdio -n --show-total-period --percent-limit 1.2 -i "$f.data" > "$f.txt"
done

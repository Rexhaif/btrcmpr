set -eu
b=bench/local/squash-opt
tmp=$(mktemp -d)
export PERF_CTL="$tmp/control" PERF_ACK="$tmp/ack" BTR_LEVEL=3 ZSTD_WIDE=1 LC_ALL=C
mkfifo "$PERF_CTL" "$PERF_ACK"
trap 'rm -f "$PERF_CTL" "$PERF_ACK"; rmdir "$tmp"' EXIT
for name in mr kennedy.xls; do
 for action in c d; do
  for id in before candidate zstd; do
   case "$id-$name" in
    before-*) exe="$b/before/profile"; who=ours;;
    candidate-mr) exe="$b/v5/profile"; who=ours;;
    candidate-kennedy.xls) exe="$b/v6/profile"; who=ours;;
    *) exe="$b/before/profile"; who=zstd;;
   esac
   rep=8
   if [ "$action" = d ]; then rep=48; fi
   if [ "$name" = kennedy.xls ]; then rep=$((rep*4)); fi
   bench/local/perf stat -D -1 --control="fifo:$PERF_CTL,$PERF_ACK" -x, -o "$b/profiles/$name-$action-$id-stat.csv" -e instructions:u,cycles:u,branches:u,branch-misses:u -- "$exe" "$action" "$who" "bench/data/squash-extra/$name" 4 "$rep" > "$b/profiles/$name-$action-$id-stat.log" 2>&1
  done
 done
done

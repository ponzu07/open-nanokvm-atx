# 画面で選べる5つのEDID。形の崩れたものを受け取ったPCは画面を出せないので、指摘があれば止める
edid="$stage/kvmcomm/edid"
rm -rf "$edid"
mkdir -p "$edid"
python3 edid/presets.py "$edid"
for file in "$edid"/*.bin; do
    edid-decode --check "$file" > target/edid.log || { cat target/edid.log >&2; exit 1; }
done

# サーバーは、本体に入っているEDIDの名前を、この表で見分ける
sed -n 's/^\t0x\(..\): *"\(.*\)",$/\2.bin \1/p' server/service/vm/edid.go | sort > target/edid.expected
for file in "$edid"/*.bin; do
    echo "${file##*/} $(od -An -tx1 -j 12 -N 1 "$file" | tr -d ' ')"
done | sort | diff target/edid.expected - >&2 || { echo "名前か印が、サーバーの表と違う" >&2; exit 1; }

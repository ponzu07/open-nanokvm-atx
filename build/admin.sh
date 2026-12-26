# NanoKVM Adminのページ。プログラムは圧縮したまま送るので、圧縮して置く
rm -rf target/admin "$stage/lib/kvmadmin-web"
cp -a crates/kvmadmin/web target/admin
pnpm -C target/admin install --frozen-lockfile --store-dir "$PWD/target/pnpm"
pnpm -C target/admin build
# viteの一覧に、CSSだけを使うtailwindcssと、npmのパッケージに文がないものを足す
{
    printf '\n## tailwindcss\n\n'
    cat target/admin/node_modules/tailwindcss/LICENSE
    echo
    cat target/admin/licenses.md
} >>target/admin/dist/licenses.md
awk '
    /^## / { name = $2; lines[name] += 0; next }
    NF { lines[name]++ }
    END {
        for (name in lines) if (!lines[name]) { print "ライセンスの文がない: " name; bad = 1 }
        exit bad
    }
' target/admin/dist/licenses.md
mkdir -p "$stage/lib/kvmadmin-web" "$stage/licenses"
mv target/admin/dist/licenses.md "$stage/licenses/kvmadmin-web.md"
for path in target/admin/dist/*; do
    gzip -9n <"$path" >"$stage/lib/kvmadmin-web/${path##*/}.gz"
done

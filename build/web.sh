# 公式のページ。web/を汚さないように、写しでビルドする
rm -rf target/web "$stage/kvmapp/server/web"
cp -a web target/web
pnpm -C target/web install --frozen-lockfile --store-dir "$PWD/target/pnpm"
pnpm -C target/web build
# viteの一覧には、CSSだけを使うtailwindcssと、そのまま置くmswが入らない
for name in msw tailwindcss; do
    printf '\n## %s\n\n' "$name"
    cat "target/web/node_modules/$name"/LICENSE*
done >>target/web/dist/licenses.md

mkdir -p "$stage/kvmapp/server" "$stage/licenses"
mv target/web/dist/licenses.md "$stage/licenses/web.md"
mv target/web/dist "$stage/kvmapp/server/web"

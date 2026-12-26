# 公式のサーバー。リンクするlibkvm.aは、programsの部品が作る
export GOTOOLCHAIN=local GOFLAGS=-modcacherw GOMODCACHE="$PWD/target/go-mod" GOCACHE="$PWD/target/go-build"
export CGO_ENABLED=1 GOARCH=arm64 CC=aarch64-linux-gnu-gcc CGO_LDFLAGS="-L$PWD/$rust"
# goはlibkvm.aが変わっても気付かないので、前のものを消して必ずリンクさせる
rm -f "$stage/kvmapp/server/NanoKVM-Server"
go -C server build -p "$jobs" -buildvcs=false -trimpath -ldflags '-s -w' -o "$stage/kvmapp/server/" .
ln -sfn ../version "$stage/kvmapp/version"
install -Dt "$stage/lib" server/make-certificate

# 配るときに付ける、Goとライブラリーの著作権表示とライセンス
mkdir -p "$stage/licenses"
modules=$(go -C server list -deps -f '{{with .Module}}{{if not .Main}}{{.Path}} {{.Version}} {{.Dir}}{{end}}{{end}}' . | sort -u)
{
    printf '# Go\n\n'
    cat "$(go env GOROOT)/LICENSE"
    echo "$modules" | while read -r name version directory; do
        printf '\n# %s %s\n\n' "$name" "$version"
        files=$(find "$directory" -maxdepth 1 -type f -iregex '.*/\(licen[cs]e\|copying\|notice\)[^/]*' | sort)
        [ -n "$files" ] || { echo "$name: ライセンスのファイルがない" >&2; exit 1; }
        echo "$files" | xargs cat
    done
} >"$stage/licenses/server.md"

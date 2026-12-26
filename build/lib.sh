# 部品のスクリプトが共通で使うもの。どの部品も、リポジトリの先頭で動く。
#
# 部品は、できたファイルを$stageの下の、リリースの中での場所に置く。
stage="$PWD/target/stage"
jobs="${JOBS:-$(nproc)}"
rust="target/aarch64-unknown-linux-gnu/release"
export CARGO_HOME="$PWD/target/cargo" CARGO_BUILD_JOBS="$jobs" CROSS_COMPILE=aarch64-linux-gnu-
mkdir -p target out "$stage"
# このビルドの名前。リリースにするときは、版(1.2.3)を渡す
export RELEASE="${RELEASE:-0.0.0+$SOURCE_DATE_EPOCH}"

# 前回の結果が残ると、消したパッチや日付の古いファイルが反映されないので、毎回展開し直す
# unpack ファイル名 URL SHA-256
unpack() {
    fetch "$@"
    rm -rf "target/${1%.tar.*}"
    tar -xf "target/$1" -C target
}

fetch() {
    if [ ! -e "target/$1" ]; then
        curl -fLo "target/$1.part" "$2"
        mv "target/$1.part" "target/$1"
    fi
    echo "$3  target/$1" | sha256sum -c --quiet
}

# SPLとbootが読める形にして、リリースに入れる。bootimg 入力 名前
bootimg() {
    mkdir -p "$stage/boot"
    cargo run -q --release --locked -p bootimg -- "$1" "$stage/boot/$2.img"
}

# ほかの部品が自分では書かない、著作権表示とライセンス。カーネル、TF-A、Rustのプログラムと、その中に入るglibcのもの
linux="target/linux-$(sed -n 's/^linux_version=//p' build/kernel.sh)"
mkdir -p "$stage/licenses"
cp LICENSE "$stage/licenses/open-nanokvm-atx.txt"
{
    printf '# Linux\n\nこのリポジトリのkernel/を加えたもの。\n\n'
    cat "$linux/COPYING" "$linux/LICENSES/preferred/GPL-2.0"
    printf '\n# Trusted Firmware-A\n\nこのリポジトリのtf-a/を加えたもの。\n\n'
    cat target/arm-trusted-firmware-*/docs/license.rst
    printf '\n# Rust\n\nCopyright (c) The Rust Project Contributors\n\n'
    cat "$(rustc --print sysroot)/share/doc/rust/licenses/MIT.txt"

    cargo tree --locked --workspace --target aarch64-unknown-linux-gnu --edges normal,no-proc-macro \
        --prefix none --format '{p}' >target/crates
    # このリポジトリのcrateには、版のあとに場所が付く
    sed '/ (\//d; s/ (.*//; /^$/d' target/crates | sort -u | while read -r name version; do
        directory=$(ls -d "$CARGO_HOME"/registry/src/*/"$name-${version#v}")
        printf '\n# %s %s\n\n' "$name" "$version"
        # どの文を選べるかと、文がないcrateの作者
        awk '/^authors = / { on = 1 } on || /^license = / { print } /\]$/ { on = 0 }' "$directory/Cargo.toml"
        find "$directory" -maxdepth 1 -type f \
            -iregex '.*/\(licen[cs]e\|unlicense\|copying\|copyright\|notice\)[^/]*' | sort | xargs -r cat
    done

    glibc=$(dpkg-query --show --showformat='${Version}' libc6-dev-arm64-cross)
    printf '\n# GNU C Library\n\nRustのプログラムの中に、Debianのものを変えずに入れている。ライセンスはLGPL-2.1。ソースは\n'
    printf 'https://snapshot.debian.org/package/glibc/%s/\n\n' "${glibc%cross*}"
    cat /usr/share/doc/libc6-dev-arm64-cross/copyright /usr/share/common-licenses/LGPL-2.1
} >"$stage/licenses/system.md"

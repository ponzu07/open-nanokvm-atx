# 出どころ

- `eswin/`: [eswinのLinux](https://github.com/eswincomputing/linux-stable)のブランチ`linux-6.6.18-EIC7X`、リビジョン`fc6038c00e006226e3bd504d2679c534eabf5503`、`drivers/staging/media/eswin/venc/`。ライセンスはMITとGPL-2.0の選択制。変えたのは`vc8000_vcmd_driver.c`だけ。
- それ以外: [open-nanokvm-pro](https://github.com/GoogleBot42/open-nanokvm-pro)。ライセンスはGPL-2.0。

初期化に失敗したときの片付けは、[NanoKVM-OS](https://github.com/dormancygrace/NanoKVM-OS)の修正による。

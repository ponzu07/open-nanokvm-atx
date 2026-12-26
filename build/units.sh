# リリースに入るsystemdのユニット。壊れたリリースでも要るものは、土台のパッケージ(root/)に置く
rm -rf "$stage/systemd"
cp -a systemd "$stage/"

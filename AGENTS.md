# AGENTS.md

- 文書は[docs/](docs/index.md)にあり、[OKF v0.3](https://github.com/open-knowledge-format/open-knowledge-format)で管理する。作りや手順を変えたら、同じ変更で文書も直す。
- コメントと文書は日本語で書く(README.mdと移植したドライバーは英語)。記号は半角にし、日本語と英数字の間に空白を入れない。
- 変更したら[検査](docs/development.md#検査)を通す。
- `unsafe`は、カーネルとの呼び出しを包むモジュールだけに置く。
- 本体への書き込みと再起動は、持ち主の許可を得てから行う。
- 本体のアドレス、MACアドレス、鍵、純正のバイナリをリポジトリに入れない。

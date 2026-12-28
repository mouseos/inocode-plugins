# printing-press（arXiv・Hacker News・天気のプラグイン）

- **対象と範囲：** printing-press-library の MCP サーバーのうち 3 つ（`arxiv`・`hackernews`・`open-meteo`）を、固定したコミットのソースからビルドして配る。inocode の「おすすめ」に出す（`docs/evidence/recommended-plugins.md`、inocode のリポジトリ）。
- **関連ソース：** `printing-press/`（コミット、変更、ビルド）、`.github/workflows/printing-press.yml`、`plugins/{arxiv,hackernews,open-meteo}/.inocode-plugin/plugin.json`、`.claude-plugin/marketplace.json`。
- **根拠の状態：** `UNSUPPORTED_APPROVED`。この 3 つを載せることの効果を示す研究は確認していない。
- **ユーザーの承認（2026-12-28）：** 「認証なしで使えるものを数個選び、中身を固定して載せます。arXiv、Hacker News、天気あたりが候補です」という案に「おすすめ欄から」。

## 作りと、作業者が決めたこと

- **自分たちでビルドする：** 元のリポジトリの配布物は、`<名前>-current` のタグの同じ URL で中身が差し替わる。Linux と Intel の Mac のものもない。ソースをコミット `f39f84794c8fa2d108b5cccf9403af58f90de4e9` で固定し、GitHub Actions でビルドして、毎回新しいタグのリリースにする。
- **変更（`only-api-tools.patch`）：** API を読む道具だけを残し、次の 3 つを登録しない。
  - CLI の命令をそのまま道具にする仕組み。別の実行ファイルが要り、結果をファイルや任意の URL へ送る引数（`--deliver`）も持つ。
  - `sql`。上の仕組みで同期したデータベースがないと使えない。
  - `context`。なくなった命令の説明を返す。
- **天気は `open-meteo`：** 同じリポジトリの `weather-goat` は、地名の検索と大気質が 404 になった（2026-12-28 に実際に呼んだ結果）。
- **ライセンス：** Apache-2.0。各アーカイブに `LICENSE`・`NOTICE`・変更の内容・組み込んだモジュールのライセンスを入れる。
- **信頼していないフォルダーでは使わない**（`workspaceTrust.untrusted` は `none`。宣言がないときと同じ）。

## 確かめたこと（2026-12-28）

- 3 つのソースの通信先と環境変数を読んだ。通信先は説明書の `permissions.network.hosts` のとおりで、利用状況の送信は見つからなかった。全部の行を読んだわけではない。
- Windows で道具を呼び、arXiv の論文 1 本、Hacker News の一覧と投稿、天気予報・大気質・過去の天気・標高・地名の検索が返った。
- 本物の inocode-server（Windows）で、公開したカタログから 3 つを入れ、代わりのモデルから道具を 1 つずつ呼んで結果が返った。
- GitHub Actions の Linux（x86_64）で、残した道具（1・10・11 個）だけが出た。

## 限界

- arXiv は、要求が続くと 429 を返す。arXiv は 3 秒に 1 回までを求めている。
- `hackernews` の記事一覧は、投稿の番号だけを返し、`limit` は効かない。題名は `items_get` で 1 件ずつ取る。言葉での検索はできない。
- `open-meteo` の地名の検索は、「東京」「大阪」では見つからず、「Tokyo」「大阪市」では見つかる。無料の API は商用以外の利用に限る（https://open-meteo.com/en/terms）。
- 結果に「信頼できない文章」の印は付かない。印は、ブラウザーの権限を宣言したプラグインにだけ付く。
- macOS と ARM のプログラムは、ビルドしただけで動かしていない。

# inocode-plugins

[inocode](https://github.com/mouseos/inocode) のプラグインのカタログです。

- カタログ：`.claude-plugin/marketplace.json`（Claude Code の `marketplace.json` と同じ形）。
- 各プラグインは、説明書 `.inocode-plugin/plugin.json` を持ちます。形は inocode の `docs/plugin-spec.md` にあります。
- カタログの外のリポジトリから取るプラグインは、`source.sha` に 40 桁のコミット SHA を書いて固定します。固定していないものを inocode は入れません。
- 大きな実行ファイルは、OS ごとのアーカイブを説明書の `binaries` に URL と SHA-256 で書きます。

## プラグイン

| 名前 | 中身 |
|---|---|
| `cef-browser` | 既定のブラウザー。CEF のページを画面の外で描き、ページの操作と DevTools の道具を MCP で出す（おすすめ）（`plugins/cef-browser`） |
| `computer-use` | PC のアプリの操作。本家の [Cua Driver](https://github.com/trycua/cua)（MIT）をそのまま MCP で起動する。独自のプログラムは持たない（おすすめ）（`plugins/computer-use`） |
| `cli-printing-press` | API の仕様から CLI・スキル・MCP サーバーを作る。本家の [CLI Printing Press](https://github.com/mvanhorn/cli-printing-press)（MIT）の公式の実行ファイルとスキルをそのまま入れる。inocode に標準で入る（`plugins/cli-printing-press`） |
| `arxiv` | arXiv の論文検索（おすすめ） |
| `hackernews` | Hacker News の記事・コメント・ユーザー（おすすめ） |
| `open-meteo` | 天気予報、過去の天気、大気質、海の状況（おすすめ）。Open-Meteo の無料 API は商用以外の利用に限る |

`computer-use` の版を上げるときは、`plugin.json` の `version` と、`binaries` の URL と SHA-256 を、本家のリリース（`cua-driver-rs-v<版>`）の `-binary` のファイルのものに書き換えます。

`cli-printing-press` の版を上げるときは、`skills/` と `LICENSE` を本家の同じ版のタグのものに置き換え、`version` と `binaries` を本家のリリースの `checksums.txt` に合わせます。`skills/` の中身は変えません。

`arxiv`・`hackernews`・`open-meteo` は、[printing-press-library](https://github.com/mvanhorn/printing-press-library)（Apache-2.0）のソースを `printing-press/COMMIT` のコミットで取り、`printing-press/only-api-tools.patch` を当てて、GitHub Actions（`printing-press`）でビルドしたものです。版を上げるときは、`COMMIT` を書き換えて新しいタグで動かし、できたリリースの `SHA256SUMS` を各 `plugin.json` に書きます。一度出したリリースの中身は差し替えません。

カタログの `"recommended": true` は、inocode の「おすすめ」に出す印です。inocode は、このカタログの印だけを認めます。`displayName`・`description`・`category` は、ストアのカードに出る名前・説明・カテゴリーです。

## ビルド

Rust のワークスペースです。`cargo build --release` で `target/release` に `inocode-cef` と CEF の実行時のファイルができます。CEF（最小版）はビルドのときに取ってきます。置き場所は環境変数 `CEF_PATH` で決められます。CMake と Ninja、Windows では MSVC が要ります。

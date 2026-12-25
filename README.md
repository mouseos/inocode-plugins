# inocode-plugins

[inocode](https://github.com/mouseos/inocode) のプラグインのカタログです。

- カタログ：`.claude-plugin/marketplace.json`（Claude Code の `marketplace.json` と同じ形）。
- 各プラグインは、説明書 `.inocode-plugin/plugin.json` を持ちます。形は inocode の `docs/plugin-spec.md` にあります。
- カタログの外のリポジトリから取るプラグインは、`source.sha` に 40 桁のコミット SHA を書いて固定します。固定していないものを inocode は入れません。
- 大きな実行ファイルは、OS ごとのアーカイブを説明書の `binaries` に URL と SHA-256 で書きます。

## プラグイン

| 名前 | 中身 |
|---|---|
| `cef-browser` | 既定のブラウザー。CEF のページを画面の外で描き、ページの操作と DevTools の道具を MCP で出す（`plugins/cef-browser`） |
| `computer-use` | PC のアプリの操作。本家の [Cua Driver](https://github.com/trycua/cua)（MIT）をそのまま MCP で起動する。独自のプログラムは持たない（`plugins/computer-use`） |

`computer-use` の版を上げるときは、`plugin.json` の `version` と、`binaries` の URL と SHA-256 を、本家のリリース（`cua-driver-rs-v<版>`）の `-binary` のファイルのものに書き換えます。

## ビルド

Rust のワークスペースです。`cargo build --release` で `target/release` に `inocode-cef` と CEF の実行時のファイルができます。CEF（最小版）はビルドのときに取ってきます。置き場所は環境変数 `CEF_PATH` で決められます。CMake と Ninja、Windows では MSVC が要ります。

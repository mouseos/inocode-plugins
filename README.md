# inocode-plugins

[inocode](https://github.com/mouseos/inocode) のプラグインのカタログです。

- カタログ：`.claude-plugin/marketplace.json`（Claude Code の `marketplace.json` と同じ形）。
- 各プラグインは、説明書 `.inocode-plugin/plugin.json` を持ちます。形は inocode の `docs/plugin-spec.md` にあります。
- カタログの外のリポジトリから取るプラグインは、`source.sha` に 40 桁のコミット SHA を書いて固定します。固定していないものを inocode は入れません。
- 大きな実行ファイルは、OS ごとのアーカイブを説明書の `binaries` に URL と SHA-256 で書きます。

今はプラグインがまだありません。

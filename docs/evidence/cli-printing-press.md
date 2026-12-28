# CLI Printing Press

- **対象と範囲：** 本家の [CLI Printing Press](https://github.com/mvanhorn/cli-printing-press)（MIT）を、作り直さずにそのまま入れるプラグイン。inocode に標準で入れる（`docs/evidence/default-plugins.md`、inocode のリポジトリ）。
- **関連ソース：** `plugins/cli-printing-press/`、`.claude-plugin/marketplace.json`、`.gitattributes`。
- **根拠の状態：** `UNSUPPORTED_APPROVED`。効果を示す研究は確認していない。
- **ユーザーの承認（2026-12-28）：** 「今言ったやつをデフォルトにしたいくらいのやつなのに何で無視？」「再実装しないで普通に導入デフォルトでしてほしいの。ブラウザプラグンと同じ扱い」。

## 中身

- 版は 4.36.2（タグ `v4.36.2`、コミット `479497c37ea8534ff612d31e817644e0fac8595a`）。
- 実行ファイルは本家のリリースのものを、URL と SHA-256 で固定して取ってくる。Windows・macOS・Linux の x86_64 と ARM64 の 6 種類。
- `skills/` と `LICENSE` は、そのコミットのファイルと 1 バイトも変えない。改行も変わらないように `.gitattributes` で `-text` にする。
- 本家のインストーラー（`go install` と `npx skills add`）は使わない。Go と Node がない PC でも入り、版が固定される。

## 限界

- CLI を作る（`/printing-press`）には Go 1.26.12 以上が要る。より古い Go でも、1.21 以上で `GOTOOLCHAIN` が `auto` なら、Go が必要な版を自分で取ってくる。
- 本家は Claude Code で試したと書いている。inocode のモデルで最後まで作れるかは確かめていない。
- スキルの手順には bash のスクリプトがある。Windows では Git Bash などが要る。
- 作った物は `~/printing-press` に書かれる。プロジェクトの外なので、サンドボックスの中では作れず、承認が要る。

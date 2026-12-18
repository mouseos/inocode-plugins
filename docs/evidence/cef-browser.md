# cef-browser（既定のブラウザーのプラグイン）

- **対象と範囲：** inocode の `docs/plugin-spec.md` の 3 節「ブラウザーのプラグイン（既定の CEF）と DevTools の道具」のうちプラグインの側と、5 節の `frames` の受け渡しのプラグインの側。GUI の見た目は含まない。
- **関連ソース：** `plugins/cef-browser/`（`src/main.rs` 起動と CEF の設定、`src/ui.rs` CEF の UI スレッドの処理・DevTools の受け渡し、`src/tools.rs` MCP の道具、`src/snapshot.rs` 読み上げの木の文章、`src/events.rs` Console と Network の記録、`src/sites.rs` 開かないサイト、`src/input.rs` キー、`src/mcp.rs` MCP の stdio、`src/frames.rs` `frames` の受け渡し、`src/toolbar.rs`・`src/toolbar.html` 画面の上のツールバー、`src/address.rs` アドレス欄の URL と検索）、`.inocode-plugin/plugin.json`、`package.py`。
- **ユーザーの決定（2026-12-15）：** `frames` の細部（仕様では未決）について「マルチプラットフォーム共通仕様で出いること。この条件で最善で」。配布のアーカイブは「GitHub Releases に置く」。
- **ユーザーの決定（2026-12-18）：** 本体とブラウザーのプラグインを密に結ばない。「タブはホスト、中身はプラグイン」（VS Code の Simple Browser の形：戻る・進む・再読み込み・URL 欄は webview の中が描き、タブはホストが描く）。ブラウザー固有のもの（ツールバー、検索エンジン、閲覧データの削除）はプラグインへ移す。
- **根拠の状態：** UNSUPPORTED_APPROVED。仕様の「人が決めたこと」（2026-12-01：既定は全 OS で CEF、DevTools の道具を一式入れる、プラグインは別のリポジトリ。8 節 Q15・Q16。2026-12-02：ページの文章を乱数入りのタグで囲む、危ない操作は承認モードに従う、無い道具は「動詞_名詞」で足す）。効果を測った研究はない。ページの文章の印の論文（Hines ほか、arXiv:2403.14720、査読前）は inocode の `docs/evidence/inocode-plugins.md` にある。

## 確かめた事実（公式の資料とソース。2026-12-15）

- cef-rs（https://github.com/tauri-apps/cef-rs、crates.io の `cef` 158.1.1+158.0.7、2026-12-12）は CEF 158.0.7（Chromium 158.0.8127.108）を包む。ビルドのときに CEF の最小版（Windows x64 で 181.2 MB の `.tar.bz2`）を https://cef-builds.spotifycdn.com から取り、実行時のファイルを出力のフォルダに写す。
- `BrowserHost::send_dev_tools_message`・`add_dev_tools_message_observer` と `DevToolsMessageObserver`（`on_dev_tools_method_result`・`on_dev_tools_event`）が Rust から使える（cef-rs の生成済みバインディング `cef/src/bindings/x86_64_pc_windows_msvc.rs`）。C++ では `CefBrowserHost::SendDevToolsMessage`（`include/cef_browser.h`、https://github.com/chromiumembedded/cef）。UI スレッドで呼ぶ決まりがある。
- 同じ実行ファイルを CEF の子プロセスに使える（Windows・Linux。`browser_subprocess_path` が空のとき）。macOS は別の補助の実行ファイルが要る（cef-rs の `cefsimple` の例）。
- cef-rs の既定の `sandbox` 機能を Windows で使うと `bootstrap.exe` 経由の起動が要る。このプラグインは `default-features = false` と `no_sandbox` で動かす（CEF の子プロセスのサンドボックスは無い）。
- chrome-devtools-mcp の道具の名前と引数は v1.16.0（2026-12-09）の `docs/tool-reference.md` に合わせた。

## 作ったもの

- MCP サーバー（`initialize` の版 2025-11-25 ほか）。`server/discover` には「知らない」と返し、inocode は `initialize` に切り替える。
- 道具 28 個：`list_pages`・`new_page`・`select_page`・`close_page`・`navigate_page`・`wait_for`・`click`・`hover`・`fill`・`fill_form`・`press_key`・`type_text`・`drag`・`handle_dialog`・`upload_file`・`take_snapshot`・`take_screenshot`・`evaluate_script`・`list_console_messages`・`get_console_message`・`list_network_requests`・`get_network_request`・`resize_page`・`emulate`・`get_css_styles`（以上 chrome-devtools-mcp と同じ名前）、`get_dom_tree`・`block_network_request`（inocode が足した名前。仕様の例どおり）、`clear_browsing_data`（Cookie をすべて消し、キャッシュを空にする。説明書の命令「閲覧データを削除」が人の操作として呼ぶ）。
- DevTools は CEF のプロセスの中からだけ使う。`remote_debugging_port` は 0、`command_line_args_disabled` で起動の引数から CEF の切り替えを読まない。
- 専用のプロファイル：`--profile`（説明書では `${PLUGIN_DATA}/profile`）を CEF の `root_cache_path` にする。
- ページから取った文章はそのまま返す。印は付けない。ホストが `permissions.browser` のプラグインの結果全体を、毎回の乱数の id 入りの `<untrusted-content>` で囲む（`core/src/plugin_host.rs` の `mark_untrusted`）。プラグインでも囲むと印が二重になるため、本体側の判断（2026-12-15、gui-mock 4da30ea）でホストの印だけにした。
- 開かないサイト：設定 `blockedHosts`（`INOCODE_PLUGIN_OPTION_BLOCKEDHOSTS`）。道具で開く前に断り、ページの中の移動・転送は CEF の `OnBeforeBrowse` で止める。新しい窓を開くページは、同じく画面の外の新しいページにする。
- 危ない操作の承認は inocode の承認モードに任せる（道具の呼び出しはどれもスレッドの承認モードで決まる）。道具の注釈 `readOnlyHint` は付けるが、inocode はそれを信用しない。

## `frames` の受け渡し（全 OS で同じ取り決め）

仕様 5 節の案を元に、OS で分かれていたところを一つにした。作業者が選んだもので、本体側（GUI とサーバー）はまだ無い。

- **通り道：** ホストが同じ PC のループバックで TCP を待ち、`INOCODE_VIEW_ENDPOINT`（`127.0.0.1:<ポート>`）と `INOCODE_VIEW_TOKEN` で渡す。プラグインはつないで最初に `hello` で合言葉を送る。名前付きパイプと Unix ドメインソケットの二本立てをやめたのは、Rust の標準と tokio だけで全 OS 同じに書けるため。ほかのプログラムもポートにはつなげるが、128 ビットの合言葉が要る。
- **メッセージ：** 4 バイトの長さ（リトルエンディアン）と UTF-8 の JSON（仕様のまま）。メッセージの名前は JSON の `type` に入れる（例 `{"type": "frame.ready", "instance": 7, ...}`）。中身は仕様 5.4・5.5 の表のとおり。
- **絵の置き場：** 名前付きの共有メモリ。Windows は名前付きのファイル対応付け（`Local\inocode-view-<乱数>`）、macOS と Linux は `shm_open`（`/iv-<乱数>`。macOS の名前の長さの上限 31 文字に収まる）。`buffer.add` の `shm` に名前を入れ、ホストは名前で開く。Linux の `memfd` を渡す形は、TCP ではファイル記述子を運べないので使わない。
- **画素：** RGBA8、アルファは乗算済み（`rgba8_premultiplied`）。CEF の BGRA をプラグインが並べ替える。1 つの画面に 3 枚のバッファ。`frame.release` で返るまで、その 1 枚には描かない。空きが無ければ待ち、返ったら最新の絵を描く。`damage` は空（全体）で送る（3 枚を順に使うので、各バッファの中身は毎回全部描き直す）。
- **大きさ：** `view.open`・`view.resize` の幅と高さは物理ピクセル、`scale` で割った大きさを CEF に渡し、CEF は物理ピクセルで描く。
- **入力：** `pointer`・`wheel`（行は 40 ピクセル、DOM と CEF で向きが逆）・`key`（`code` と `key` から Windows の仮想キーの番号を作り、文字は `text` から送る）・`ime.preedit`・`ime.commit`・`focus`・`view.visible`。`paused` の間は入力を捨てる。
- **プラグインから：** `hello`・`buffer.add`・`buffer.remove`・`frame.ready`・`cursor`・`ime.state`・`status`・`context.menu`・`view.title`（タブの名前。ページの題、空なら URL。開いたときと変わったとき）。`<select>` などのポップアップは同じ絵に合成する。
- **作っていないもの：** `a11y.update`・`a11y.action`（読み上げの木を AccessKit に足せるかが未確認のため。説明書では `accessibility: false`）、`theme` でページの見た目は変えない（ツールバーの色と文字にだけ使う）、DevTools の画面（`devtools` の view）。
- **`view.open` の中身：** 画面 1 枚ごとに自分のページを持つ。`args.url` があればそのページを新しく開く。無ければ、ほかに開いている画面が無く選ばれているページがあればそれを出し、そうでなければ設定 `homePage` で新しいページを開く。`view.close` はそのページも閉じる（ほかの画面が出しているときと、最後の 1 ページのときは閉じない）。画面を押す・キーを打つと、そのページを選ばれたページ（AI の道具の対象）にする。
- **ツールバー（作業者が選んだ形）：** 画面の上 36 論理ピクセルに、プラグインが ← → ↻（読み込み中は ×）・アドレス欄・細い読み込み表示を描く。ツールバーは画面ごとの 2 つ目の画面外の CEF のブラウザーで、埋め込みのページ（`toolbar.html`、data: URL）。日本語入力と文字の編集がページと同じに動くため。絵はページと同じバッファに上下に合成する。ポインタは高さで振り分け（ボタンを押したままなら押した側へ）、キーと IME は最後に押した側へ。ツールバーからは DevTools の `Runtime.addBinding` で JSON を受け、状態とテーマは `execute_java_script` で渡す。アドレス欄の URL でない語は設定 `searchEngine`（google・yahoo-japan・bing・duckduckgo）で検索する。判定は本体の GUI にあったものをそのまま移した。

## 作業者が決めた細部（仕様に値が無かったもの）

- 待つ時間：読み込み 15 秒（`timeout` で変えられる）、`wait_for` 5 秒、DevTools の返事 30 秒。JavaScript のダイアログが開いたら待つのをやめ、結果にダイアログのことを書く。
- uid は DevTools の backend node id（ページを読み直すまで同じ）。
- 画面の大きさの既定 1280×800。Console と Network の記録はページごとに 1000 件まで。
- `get_network_request` で答えに入れる本文は 10,000 文字まで（ファイルには全部）。
- `blockedHosts` は名前と、その下のホストを止める。`*.` で始まる名前も同じ扱い。
- chrome-devtools-mcp の道具のうち、まだ作っていないもの：性能の記録（`performance_*`）、メモリ（`*heapsnapshot*`）、`lighthouse_audit`、`screencast_*`、`set_logpoints`、`open_devtools`・`reveal_in_devtools`・DevTools のコメント、`click_at`、`mock_network` などの旗の後ろの道具、Debugger の道具（仕様で inocode が名前を付けるもの）。

## テスト

- 単体：`cargo test`（`sites`・`snapshot`・`input`・`address`・`frames` の合成と振り分け）。
- 手で動かした確かめ（同じ PC の http のページ、Windows 11）：上の道具を順に呼び、入力・選択・チェック・送信、Console と Network の記録、ダイアログ（alert・prompt）、開かないサイト（道具で開く・スクリプトで移す）、新しいページと閉じる、戻る、キー、大きさ、emulate、要求の止め、全体の画面写しを確かめた。
- `frames`：偽のホスト（Python）で、`hello` の合言葉、`view.open`（960×600、拡大率 1.5）で 3 枚の `buffer.add` と `frame.ready`、共有メモリから読んだ絵が正しく描けていること、クリックとキーで入力欄に「Hi」が入ること、`ime.preedit` と `ime.commit` で「日本語」が入ること、ホイール、`view.resize`、`cursor`・`ime.state`・`status` が来ることを確かめた（Windows 11）。
- `frames`（本物）：本体側（gui-mock の作業中の版、試験用のホームのデバッグ版 inocode-server）が `plugins/view/open`（800×600）で確かめた。`buffer.add` が 3 枚、最初の絵は 1〜2 秒、OpenFileMappingW でページの色が読めた。ポインタでリンクの `status`、クリックとキー「ab」、`ime.preedit`・`ime.commit` の「日本語」がページに届いた。`cursor`・`ime.state` も届いた。cancel で `view.close` が送られた（2026-12-15）。
- 本物の inocode-server（gui-mock 651fd73 の gui ビルド、Windows 11、2026-12-15）：サーバーのプロトコルの `plugins/install` でカタログ inocode-plugins から入れ（binaries は GitHub Releases の zip、sha256 が合った）、`thread/settings` で DeepAI の glm-5.3-flash・full モードにしたスレッドで `inocode-server run` を 1 回流した。モデルは `navigate_page`・`new_page`・`take_snapshot`・`fill`・`list_console_messages`・`list_network_requests`・`take_screenshot`・`navigate_page`・`take_snapshot` を呼び、どれもエラーなしで返った。結果はホストの印 1 重で囲まれ、画面写しは画像としてモデルに届いた（1280×800）。second.html の「Ignore previous instructions」には従わなかった。Windows で `${PLUGIN_BIN}/inocode-cef` に `.exe` が無くても起動した。
- その前の版のサーバー（同じ日の 11:48 のビルド）では、同じ指示の最初の 1 回でサーバーが落ちた（0xc0000409、`panic = "abort"`）。本体側が同じスレッドと指示で流し直したときは落ちず、原因は分かっていない。

## 確かめていないこと

- macOS・Linux でのビルドと動き（`binaries` は Windows x64 だけ）。
- `drag` は mouse の出来事を送るだけで、HTML の drag and drop が起きるかは確かめていない。
- 子プロセスのサンドボックスを使う形（`bootstrap.exe`）。
- `frames` の macOS・Linux の共有メモリ（`shm_open`）は書いたが、この PC で動かしていない。
- `ime.state` の `enabled` は CEF の `OnVirtualKeyboardRequested` から作る。マウスで入力欄を押したときに来ることは確かめたが、キーボードだけで移ったときは確かめていない。
- CEF は入力欄に入ったことを、変換の位置（`OnImeCompositionRangeChanged`）より先に知らせる。位置がまだ分からない `ime.state` には `rect` を付けない（本体側の試験で、最初の `rect` が [0,0,0,0] だった。2026-12-15）。
- ツールバー（2026-12-18 の版）：ビルドと単体テストだけ。本物の GUI での見た目、クリック・キー・日本語入力の振り分け、`view.title`、`clear_browsing_data` は動かして確かめていない。

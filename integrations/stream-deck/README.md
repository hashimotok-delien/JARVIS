# J.A.R.V.I.S. Stream Deck プラグイン

エルガト Stream Deck から J.A.R.V.I.S. を操作するためのプラグインと、
その土台となるローカル制御 API の説明です。

## 1. JARVIS 側で API を有効にする

1. JARVIS を起動し、**設定 →「連携 / Stream Deck」** を開く
2. 「ローカル制御 API」を ON にする（ポート既定: `47822`）
3. 必要なら「トークン」に任意の合言葉を入力する（空なら認証なし）
4. 「保存」を押す

有効にすると `http://127.0.0.1:47822` で API が待ち受けます。
`127.0.0.1` のみにバインドするため、ネットワーク外からはアクセスできません。
同梱の `http://127.0.0.1:47822/` をブラウザで開くと操作ページになります。

## 2. プラグインをインストールする

`com.jarvis.control.sdPlugin` フォルダを、次のフォルダへコピーします。

```
%APPDATA%\Elgato\StreamDeck\Plugins\com.jarvis.control.sdPlugin
```

Stream Deck を再起動すると、アクション一覧に **J.A.R.V.I.S.** カテゴリが現れます。

> ⚠️ `C:\Program Files\Elgato\StreamDeck\Plugins` にはコピーしないでください。
> Stream Deck はそこもスキャンするため、同じ UUID のプラグインが 2 つあると
> `Plugin conflict` になり、すべてのキーが「?」になります。
> 重複してしまった場合は `fix-duplicate-plugin.ps1` を管理者として実行してください。

## 3. 使う

アクションをキーにドラッグし、キーを選択して右側の設定を開きます。

| 項目 | 内容 |
| --- | --- |
| J.A.R.V.I.S. の制御 URL | 既定 `http://127.0.0.1:47822` |
| トークン | JARVIS 側で設定した合言葉（未設定なら空欄） |

キーには現在の状態（MUTE ON/OFF、HANDS ON/OFF、VOICE READY/LISTEN、HUD ON/OFF）が
表示され、押すたびに切り替わります。

### アクション

| アクション | 動き |
| --- | --- |
| ミュート切替 | 読み上げ（TTS）の ON/OFF |
| ハンズフリー切替 | VAD 自動ターン交代の ON/OFF |
| 音声入力 | 聞き取りの開始 / 停止 |
| HUD 表示切替 | HUD の表示 / 非表示 |
| メインウィンドウ表示 | メインウィンドウの表示 / 非表示 |
| カスタムアクション | 設定した任意のアクション名を実行 |
| アークリアクター | HUD 左側のリングを表示し、JARVIS の状態に合わせて色・回転が変化（押すと音声入力） |

### テンプレートと配色

キーごとに「テンプレート」を選べます。

- **アイコン（静止画）**: 背景色・アクセント色・アイコンを自由に設定できます。
  右上のドットが JARVIS の状態色（待機=シアン / 聞き取り=緑 / 思考=黄 / 発話=水色）です。
  「状態に応じて色と背景を変える」を ON（既定）にすると、キーの現在の状態が
  背景とアイコンで分かります。
  - MUTE: 通常=緑のスピーカー / ミュート中=ピンクのスピーカー✕
  - VOICE: 待機=シアン / 聞き取り中=緑
  - HANDS・HUD・MAIN: ON=アクセント色 / OFF=グレー（暗い背景）
  - 右上の状態ドットはこの表示とは別に、そのまま残ります
- **アークリアクター（状態で変化）**: HUD 左側のアークリアクターを再現し、
  JARVIS の状態に合わせて色と回転が変わります。
  - 待機 `#00e5ff` / 聞き取り中 `#34d399`（緑） / 思考中 `#fbbf24` / 発話中 `#7cf9ff`
  - 未接続時はグレーで `OFFLINE` 表示
  - 回転・バーの脈動は 90ms ごとに SVG を生成して更新します（静止画ではありません）

背景色はどちらのテンプレートでも変更できます。アクセント色とアイコンは
アイコンテンプレートで使われます。

カスタムアクションでは次を指定できます（例）。

`toggle_mute` / `mute_on` / `mute_off` / `toggle_hands_free` /
`hands_free_on` / `hands_free_off` / `voice_toggle` / `toggle_hud` /
`show_main` / `toggle_main`

## 4. HTTP API

| メソッド | パス | 内容 |
| --- | --- | --- |
| GET | `/` | 操作ページ（ブラウザ用） |
| GET | `/health` | 死活確認 |
| GET | `/status` | 状態 JSON |
| GET / POST | `/action/<name>` | アクション実行 |

トークンを設定した場合は `?token=...` か `X-Jarvis-Token` ヘッダーが必要です。

```powershell
curl.exe "http://127.0.0.1:47822/status?token=..."
curl.exe "http://127.0.0.1:47822/action/toggle_mute?token=..."
```

## アイコンの再生成

アイコンは `tools/make-icons.mjs` で生成しています。

```powershell
node tools/make-icons.mjs
```

## うまく動かないとき

- すべてのキーが「?」になり「プラグインが見つかりません」と出る:
  `%APPDATA%` と `C:\Program Files\Elgato\StreamDeck\Plugins` の両方に
  `com.jarvis.control.sdPlugin` が無いか確認してください（重複は `Plugin conflict` の原因）。
  `fix-duplicate-plugin.ps1` を右クリック →「PowerShell で実行」で解消できます
- キーが `OFFLINE` と出る: JARVIS が起動しているか、設定で API が ON か確認
- 認証エラー: トークンの有無と、キーの設定が一致しているか確認
- ポートが開かない: 別アプリが同じポートを使用していないか確認し、ポートを変更

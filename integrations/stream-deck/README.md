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

- キーが `OFFLINE` と出る: JARVIS が起動しているか、設定で API が ON か確認
- 認証エラー: トークンの有無と、キーの設定が一致しているか確認
- ポートが開かない: 別アプリが同じポートを使用していないか確認し、ポートを変更

# Fedi — 仕様・PR 作成メモ

Cheip OS 向け超軽量・レスポンシブ Mastodon / ActivityPub クライアント（`org.cheipos.fedi`）。
1 GB RAM / 低速 CPU 端末（例: Lumia 636 / RM-1027）で快適に動くことを最優先に、Rust + Slint のみで実装しています（新規クレート依存ゼロ）。

---

## 1. アーキテクチャ・ファイル構成

```text
apps/fedi/
├── Cargo.toml       # 単体実行用パッケージ定義 (cheip-fedi)
├── build.rs         # ui/window.slint の Slint コンパイル
├── SPEC.md          # 本ファイル（仕様・PR 作成メモ）
├── src/
│   ├── main.rs      # PC 単体実行用ランナー (FEDI_DEMO=<mode> 対応)
│   ├── model.rs     # データ型・メモリ/画像上限定数
│   ├── html.rs      # HTML → プレーンテキスト変換・リンク抽出・時刻整形
│   ├── api.rs       # Mastodon REST API クライアント & OAuth 2.0
│   ├── media.rs     # アバター / 添付画像の取得・縮小・キャッシュ・ダウンロード
│   └── ui.rs        # Slint UI コントローラ・Host IF・バックグラウンド処理・demo()
└── ui/
    ├── app.slint    # シェル組み込み/単体共通 UI 本体 (FediApp, FediG)
    └── window.slint # 単体実行用 Window ラッパー (Shell stub 含む)
```

システム統合（最小差分）:
- `shell/src/ctl_fedi.rs`: `vault`・`perms`・`standby`・`cheip-web` URL 起動 / OAuth コールバック・クリップボード・`~/Downloads`・翻訳 `i18n::tr` を `ui::Host` として注入
- `shell/src/controller.rs`: `SYSTEM_APPS` 登録（`"fedi"`, optional）、`ctl_fedi::wire` / `forget` 配線
- `shell/src/ctl_browser.rs` + `system/cheip-web/cheip-web`: `cheip-fedi://oauth?...` のインターセプトとシェルへの復帰
- `shell/ui/main.slint`: `FediApp` / `FediG` / `FediProfile` 等の export と Back キー階層追加
- `shell/src/bin/screens.rs`: `CHEIP_ONLY=fedi` プレビュー生成対応
- `tools/i18n.py`: `SLINT()` 対象に `"fedi"` を追加
- `translations/`: `cheip-shell.pot` および全サポート 5 言語（`hu`, `id`, `it`, `pt`, `ru`）の `.po` 更新

---

## 2. 機能仕様

### 認証 (OAuth 2.0 / ブラウザ連携)
- カスタムスキーム: `cheip-fedi://oauth`
- 標準フロー:
  1. サーバーアドレスを正規化（`https://` 補完・検証）
  2. `POST /api/v1/apps` で動的アプリ登録（`scope: read write`）
  3. CSRF `state`（`getrandom` 128-bit hex）を生成して `vault` に保存し、`cheip-web` で `/oauth/authorize` を起動
  4. 認可完了後の `cheip-fedi://oauth?code=...&state=...` を `cheip-web` → `ctl_browser.rs` → `ctl_fedi::on_oauth_callback` で受信し、`state` を検証
  5. `POST /oauth/token` でトークン取得 → `GET /api/v1/accounts/verify_credentials` でアカウント情報を取得し `vault` に保存
- フォールバック: アクセストークン直接貼り付けログイン対応
- サインアウト: `POST /oauth/revoke`（ベストエフォート）＋ `vault` 資格情報とキャッシュ削除

### ナビゲーション（下部 5 タブ）
| タブ | 取得 API | 備考 |
|---|---|---|
| `Home` | `GET /api/v1/timelines/home?limit=25` | 起動時の初期タブ |
| `Local` | `GET /api/v1/timelines/public?local=true&limit=25` | ローカルタイムライン |
| `Federated` | `GET /api/v1/timelines/public?limit=25` | 連合タイムライン |
| `Alert` | `GET /api/v1/notifications?limit=25` | メンション / Fav / Boost / フォロー等 |
| `Profile` | `GET /api/v1/accounts/verify_credentials` + `GET /api/v1/accounts/:id/statuses?limit=25` | 自分のユーザー詳細ビュー。Reload でプロフィールと投稿一覧を再取得 |

- すべての取得操作・`Load more` 実行時に `"Loading..."` トーストを表示
- ページネーション上限到達時・過去投稿なし時に通知トーストを表示（`MAX_FEED = 60`, `MAX_NOTIFS = 40`）

### 軽量化のための割り切り・上限
| 項目 | 仕様 |
|---|---|
| タイムライン行 | `ListView` 固定高さ（横長低高: `98px`、通常/タブレット: `112px`）。インライン画像・動画・プレビューカード・BlurHash・Streaming なし |
| アバター画像 | 取得後に `32×32px` 上限へ縮小してから UI へ渡す。メモリキャッシュ最大 64 件、ディスクキャッシュ最大 4 MB |
| 添付画像 | TL には出さず詳細モーダルでのみ読み込み。`preview_url` を優先し、横幅は `min(640, screen_px_width)` に縮小。モーダルを閉じた瞬間にデコード済み画像を解放 |
| フルサイズメディア | UI 上ではデコードせず、ダウンロードボタンから `~/Downloads/` へ保存のみ |
| テキスト行間 | 詳細モーダル本文のみ `line-height-factor: 1.18`（Google Sans Flex 自然行高 1.252× に対して約 1.48× 相当） |
| 電源/権限管理 | `perms::allowed("fedi", "net")` と `ctl_wl::standby()` を尊重。ネットワーク・画像デコード・ディスク I/O はすべて別スレッド＋`invoke_from_event_loop` |
| アイドルタイマー | なし（リンク長押し判定用の 500ms タイマーのみ押下中だけ動作） |

### モーダル・ユーザー詳細ビュー・操作
- **投稿詳細 (`DetailPane`)**:
  - 全文・投稿時刻・CW 表示・ブースト元表示・縮小添付画像（ダウンロードボタン付）
  - 抽出リンク一覧（タップでブラウザ起動、500ms 長押しまたはコピーアイコンで URL コピー）
  - アクション（Reply / Boost / Favourite / Bookmark / Open in browser）
  - 閉じる操作: 右上 `×` ボタン、ヘッダーおよび左端 26px ストリップの右スワイプ、Back キー（`composing` → `detail-open` → `profile-open` → アプリ終了）
  - 背面 `TouchArea` で空白タップのタイムライン貫通を防止
- **ユーザー詳細ビュー (`u-pane` / `Profile` タブ)**:
  - ヘッダー（アバター 40px・表示名・`@acct`・ブラウザ起動 or `Sign out`）、最大 44px の bio（低高画面では非表示）、左寄せ統計（`posts / following / followers`）、固定高さ投稿 `ListView`、`Load more`
  - 投稿詳細ヘッダーの著者タップ、または `Alert` の投稿なし通知（フォロー等）タップで表示（自分自身のアカウント ID の場合は `Profile` タブへ移動）
- **新規投稿 / リプライ**: CW（任意）＋本文モーダル

### レスポンシブ設計
- `wide` (`width >= 720px`): 左ペイン（リスト、`clamp(300px, 42%, 440px)`）＋右ペイン（詳細 / ユーザー詳細）の 2 ペイン表示
- 狭画面 (`< 720px`): 1 ペイン＋全画面スライドオーバーモーダル
- `short-h` (`height < 480px`): ヘッダー・タブバーを圧縮（タブ文字非表示・bio 非表示）
- `Load more` ボタンは投稿と重ならない専用の `40px` フッターバーに配置

### テスト・動作確認
```sh
# ユニットテスト (12/12 passing)
cd shell && cargo test --no-default-features --features screens --lib -- ctl_fedi::

# 単体チェック / 実行
cd apps/fedi && cargo check
cd apps/fedi && FEDI_DEMO=home cargo run     # login / detail / notif / profile / user / compose も指定可
```

単体実行時のセッション保存先は `$XDG_DATA_HOME/cheip-fedi/vault.json`（Unix ではパーミッション `0600`）。

---

## 3. セキュリティ・不具合修正メモ
- `http://` / `https://` 以外の URL スキームは抽出リンクから除外（`safe_http_url`）
- OAuth `state` 検証で CSRF を防止
- 資格情報はシステム `vault` に保存し、ソースコードにシークレットを含めない
- 日本語マルチバイト文字が `&` 直後にある投稿でパニックする UTF-8 境界バグを修正済み（`html.rs` `decode_entities`, `api.rs` `url_decode`）

---

## 4. 本家 PR 作成時のメモ (`cheipstudio-cmyk/cheip-os`)

### 事前チェックリスト
- [ ] 本家に **"New app" Issue** を作成する（概要・なぜ Cheip OS に合うか・Mastodon 公式 API / OAuth 準拠であること）
- [ ] `feat/fedi-app` が最新 `upstream/main` とコンフリクトしないか確認（`git pull --rebase upstream main`）
- [ ] 本 PR 専用のメモ部分（この §4）を上流 PR に入れる前に残すか、Issue/PR 本文へ移して `SPEC.md` を簡潔な `README.md` にするか判断
- [ ] スクリーンショットを用意（縦・横・タブレット、ライト/ダーク、`Home` / `Detail` / `Alert` / `Profile` / `User Detail` / `Login`）
- [ ] `cargo check` in `shell/` と `cargo test --lib -- ctl_fedi::` が通ること
- [ ] `python3 tools/i18n.py check` の結果を PR 本文に記載（イタリア語 100%、Fedi 追加文字列は `hu` / `id` / `it` / `pt` / `ru` 全言語翻訳済み）

### 重複・調整が必要な点
- **PR #627 (`feat/web-external-uri-scheme`) との重複**:
  - 本ブランチは OAuth コールバック復帰のために `shell/src/ctl_browser.rs` と `system/cheip-web/cheip-web` を最小限変更している。
  - PR #627 が先にマージされた場合は、`cheip-fedi://` をその汎用スキーム登録機構に載せ替えるよう整理すると競合が消える。PR 本文に PR #627 への言及を入れておく。
- **Store 配置**:
  - [SYSTEM-APPS.md](../../docs/SYSTEM-APPS.md) の方針通り、デフォルト強制ではなく Store の任意追加アプリ（`optional_on`）として追加している。

### PR 本文テンプレート案
```markdown
## Summary
Adds **Fedi** (`org.cheipos.fedi`), an ultra-lightweight responsive Mastodon / ActivityPub client written in Rust + Slint with zero new crate dependencies.

- Responsive across portrait, landscape, and tablet (`>=720px` 2-pane)
- Fixed-height timeline `ListView`, 32px avatars (64-item mem / 4 MB disk cap), attachments loaded only in the detail modal and capped at `min(640, screen_px_width)`
- Detail modal with extracted links (tap to open, long-press / button to copy), `line-height-factor: 1.18`, horizontal swipe-to-close + `×` button + tap absorption
- 5 tabs: Home / Local / Federated / Alert / Profile, plus reusable User Detail view
- Browser OAuth (`cheip-fedi://oauth` via `cheip-web`) with token fallback; credentials stored in `vault`
- Standalone desktop runner added (`apps/fedi/Cargo.toml`, `apps/fedi/src/main.rs`, `apps/fedi/ui/window.slint`)
- Added `fedi` to `tools/i18n.py` and translated all new strings across all 5 supported languages (`hu`, `id`, `it`, `pt`, `ru`; `it` at 100%)
- Fixed UTF-8 boundary slicing panics in `decode_entities` and `url_decode`

## Related
- Issue: #<new-app-issue>
- Note: touches `shell/src/ctl_browser.rs` and `system/cheip-web/cheip-web` for `cheip-fedi://` OAuth return, which overlaps with PR #627 (`feat/web-external-uri-scheme`).

## Verification
- `cd shell && cargo test --no-default-features --features screens --lib -- ctl_fedi::` (12/12 passed)
- `cd apps/fedi && cargo check`
- `python3 tools/i18n.py check`
- Tested on Lumia 636 (RM-1027, 480×854) including real Mastodon login, Home/Local/Federated/Alert/Profile tabs, Reload/Load more, detail modal, and user detail view.
```

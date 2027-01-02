# ブランチ・統合ビルド・バックアップ運用ルール（Lumia 636 / `microsoft-moneypenny-lte`）

上流（`origin` / `cheipstudio-cmyk/cheip-os`）の更新が速い中で、検証・全部入りビルド・PR 準備・バックアップを破綻させないためのプロジェクト運用ルールです。

---

## 1. 3 層構成（正本は機能別ブランチ、全部入りは生成物）

リポジトリ内のブランチを必ず次の 3 層に分けます。

| 層 | ブランチ / タグ | 役割 | 編集可否 |
| --- | --- | --- | --- |
| **上流層** | `origin/main`, `v0.6.xx` | 公式リリース（基準点） | **編集禁止** |
| **機能層** | `feat/*`, `a/*`, `pr/636-*` | 1 機能 1 ブランチ（常に上流ベース、PR 可能な粒度） | **ここだけが正本** |
| **統合層** | `rm1027-all-06xx` | 上流タグ + `stack.txt` の束を当てた全部入りビルド | **原則、直接編集しない（使い捨て生成物）** |

### 原則
- **新機能・修正は必ず機能層（`feat/*` / `a/*`）にコミットする。**
- テスト中にやむを得ず統合層（`rm1027-all-*`）で直接直した場合は、その日のうちに元の機能ブランチへ戻す（cherry-pick 等）。戻し忘れると次の公式取り込み時に消える。
- **PR 用のディレクトリ配置に最初から揃える。**（例: `phone/` のような独自パスと `devices/microsoft-moneypenny-lte/phone/` のような PR パスを二重管理しない。）

---

## 2. 新しい公式リリースの取り込み手順（マージで雪だるまにしない）

古い全部入りブランチへ新タグを `git merge` し続けると、履歴の肥大化や公式実装との二重残存が起きやすくなります。**毎回、新しい公式タグから作り直します。**

### 初回のみ（競合解消の再利用）
```sh
git config rerere.enabled true
```
一度手動で解消したコンフリクトを Git が記憶し、次回以降の統合で自動解消されます。

### 毎回（`v0.6.xx` が出たとき）
1. `git fetch origin --tags && git fetch fork --prune`
2. 機能層の棚卸し（公式に既に入った機能を `stack.txt` から外す。後述のセクション 3）
3. 新しい公式タグから `rm1027-all-06xx` を新規作成（既存 worktree は触らない）
4. `stack.txt` の順に機能ブランチを `cherry-pick` または `merge`
5. 構文チェック・ホストテストを通す
   - `sh -n system/cheip-helper && sh -n system/cheip-shell.initd && python3 -m py_compile system/cheip-web/cheip-web`
   - `(cd phone && cargo test)`
   - `(cd shell && cargo test --no-default-features --features screens --lib)`
6. フルリリースビルド（LTO 有効・`codegen-units=1`）で `out-06xx/` に出力し、`sums` と `manifest.txt` を残す
7. 実機配置時は既存ファイルを `*.pre-06xx`（initd は `/var/lib/cheip/cheip-shell.initd.pre-06xx`）へバックアップしてからアトミック配置し、`setcap cap_sys_rawio+ep /usr/bin/cheip-shell` を付与

---

## 3. 台帳（`stack.txt`）と公式との比較・棚卸し

「今、全部入りに何が入っていて、どれがまだ上流未マージか」は **`stack.txt` を唯一の台帳**にして管理します。

```text
# 例: stack.txt（上流に取り込まれたら行を消してコメントか履歴に残す）
# base: v0.6.48 (b1b5df1)
pr/636-1-modem                # PR 準備中
pr/636-2-jack                 # PR 準備中
pr/636-3-camera               # PR 準備中
feat/636-sms-over-ims         # PR 準備中（cheip-phone + shell）
a/wifi-toggle-recovery        # draft
a/bt-toggle-reset             # draft
a/mobile-data-toggle-reset    # draft
a/airplane-mode-reset         # draft
a/oom-service-list            # draft
feat/status-bar-hide-tech     # draft（data OFF 時に 4G/3G 非表示）
```

### 公式との比較コマンド
- **上流に取り込み済みか確認**:
  ```sh
  git cherry -v origin/main <branch>
  ```
  `-` は同じパッチが上流に存在、`+` は未取り込み（ただしベース差で `+` に見える場合もあるため、疑わしいものは件名・差分で確認する）。
- **リベース前後や公式 PR との差分比較**:
  ```sh
  git range-diff <old-base>..<old-branch> <new-base>..<new-branch>
  ```
- **統合漏れチェック**: 統合前と統合後に `git log --oneline <prev-all>..HEAD` と `stack.txt` が一致することを確認する。

---

## 4. `fork`（GitHub）へのバックアップと掃除ルール

`fork` のブランチ一覧が散らからないよう、**「生きているもの＝ブランチ」「過去・実験＝タグ」**で分けます。

| 対象 | 保存形式 | 命名規則 |
| --- | --- | --- |
| 現役の機能・PR 候補 | `fork` のブランチ | `feat/*`, `a/*`, `pr/636-*` |
| 現在の実機用全部入り | `fork` のブランチ | `rm1027-all-06xx` |
| 古い版・ボツ実験・統合済みブランチ | **タグ**（ブランチは削除） | `archive/YYYY-MM-DD/<name>` |
| 端末ログ・検証メモ・一時ファイル | リポジトリ外（または別 private repo） | 例: `~/notes/cheip-636/` |

### 掃除のルール
- 不要になったローカルブランチは、`rm1027-all-06xx` または `origin/main` へ統合済みであること（残す必要があるなら `archive/YYYY-MM-DD/<name>` タグを `fork` に push 済みであること）を確認してから削除する。
- worktree を整理する際は、**未追跡の検証メモ・ログ（`*.md`, `*.txt`, `experiments/` 等）を先に確認し、消さない。**
- tracked ファイルの未コミット差分は、統合済みを確認してから破棄する。

---

## 5. 実機とビルド成果物の対応付け

`rm1027-build/out-06xx/` に成果物をまとめる際は、最低限以下を同梱します。

- `cheip-shell`, `cheip-phone`, `cheip-helper`, `cheip-web`, `cheip-shell.initd`
- `sums`（`sha256sum`）
- `build-shell.log`, `build-phone.log`
- `manifest.txt`（ビルド元ブランチ・commit hash・ベース公式タグ・使った `stack.txt`）

あわせて `devices/microsoft-moneypenny-lte/README.md` にビルド元 commit・SHA-256・実機確認結果を記録します。

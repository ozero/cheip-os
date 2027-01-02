# Lumia 636 イヤホンジャック自動切り替え Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 636 の 3.5mm ジャックに挿すと音楽がイヤホンへ、抜くとスピーカーへ自動で切り替わる。

**Architecture:** WCD9306 ドライバがコーデック割り込み (TLMM GPIO 68) で抜き差しを受け、自分で作る入力デバイスに `SW_HEADPHONE_INSERT` を出す。636 のパッケージの常駐プログラム `cheip-jack` がその入力デバイスを `select` で待ち、UCM HiFi の Speaker / Headphones と同じ cset を amixer で流す。

**Tech Stack:** Linux 6.16.12 ASoC (C, カーネルパッチ)、Python 3 (常駐プログラム、unittest)、OpenRC、Alpine APKBUILD。

**Spec:** `docs/superpowers/specs/2026-12-16-lumia-headphone-jack-design.md`

## Global Constraints

- 作業ブランチ: `rm1027-jack`、`rm1027-phone` (70ea9cd) から。worktree は `../rm1027-jack`。最初のコミットで spec とこの plan を入れる
- 通話中の抜き差しには追従しない。`shell/src/voice.rs` と VoLTE 用プログラム (`cheip-phone`) は変更しない
- ヘッドセットのマイク切り替え、4極/3極判別、ボタン検出はしない
- タイマーやポーリングで抜き差しを待たない (起動時のサウンドカード待ちだけ例外)
- レジスタ値 (2026-12-16 実験): 0x14A に 0x6E → 0x6F で検出オン (ビット1 = 挿す方向、ビット0 = 有効)。0x14B: 抜け 0x04 / 挿し 0x0B。割り込み: 状態 0x09A ビット5、マスク 0x096 ビット5、解除 0x09E に 0x20
- 実機の試験 (音・抜き差し) は、手順を説明してユーザーの「OK」を待ってから始める。再起動は事前に告げる
- 確認した事実は日付・端末・版・コミットとともに記録する
- コミットメッセージ末尾: `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`

## Review Focus

1. **プラグを挿したまま起動**: サウンドカード登録 (起動後約2分) のあと、`cheip-firmware` の `audio_defaults` が Speaker を入れる。その後に cheip-jack がイヤホンに切り替えること。スピーカーとイヤホンの両方が鳴ったままにならないこと (Task 2 の起動待ちテスト、Task 3 の実機確認)
2. **抜く方向の割り込み**: 実験では挿す方向しか見ていない。挿す→抜く→挿すを続けて、毎回イベントが出ること (Task 1 の実機確認)
3. **素早い抜き差し・接触のバタつき**: 割り込みが連続しても、最後の状態が報告と一致すること。ハンドラは毎回 0x14B を読み直して報告する (Task 1)
4. **スリープ中の抜き差し**: s2idle から戻ったあと、今の状態が報告されること (Task 1 の resume、Task 3 の実機確認)
5. **入力デバイスが無いカーネル** (古いカーネルや 735 で DT に割り込みが無い場合): cheip-jack はログを残して終了し、再起動ループで暴れないこと (Task 2 のテスト)

---

### Task 1: WCD9306 ドライバに抜き差し検出を足す (カーネルパッチ 0018)

**Files:**
- Modify: `rm1027-build/ksrc/linux/sound/soc/codecs/wcd9306.c` (作業用コピー。パッチ 0008 適用済み。`wcd9306.c.orig` を先に取っておく)
- Create: `kernel/0018-ASoC-codecs-wcd9306-headphone-jack-detection.patch` (`kernel/0017-*.patch` と同じ形式: From / Subject ヘッダー + `diff -u` を a/ b/ パスで)

**Interfaces:**
- Produces: 入力デバイス名 `"WCD9306 Headset Jack"`、`EV_SW` / `SW_HEADPHONE_INSERT` (1 = 挿さっている)。起動直後に今の状態を報告済み (`EVIOCGSW` で読める)

- [ ] **Step 1: 定義を足す**
  `WCD9306_A_INTR_MASK2 0x096`、`WCD9306_A_INTR_STATUS2 0x09a`、`WCD9306_A_INTR_CLEAR2 0x09e`、`WCD9306_A_MBHC_INSERT_DETECT 0x14a`、`WCD9306_A_MBHC_INSERT_DET_STATUS 0x14b`、`WCD9306_IRQ2_MBHC_INSERT BIT(5)`。既存の定義と重なる名前があればそちらを使う
- [ ] **Step 2: 0x14B を volatile にする** (`wcd9306_is_volatile_register` の switch に追加)
- [ ] **Step 3: `struct wcd9306_codec` に `struct input_dev *jack;`、`int jack_irq;`、`bool jack_plugged;` を足す**
- [ ] **Step 4: `static void wcd9306_jack_arm(struct wcd9306_codec *wcd, bool want_insert)` を書く**
  0x14A のビット0 を落とし、`0x6c | (want_insert ? 0x02 : 0)` を書き、ビット0 を立てる (実験と同じ順)
- [ ] **Step 5: `static void wcd9306_jack_report(struct wcd9306_codec *wcd)` を書く**
  0x14B を読み、`plugged = status & 0x08` (0x0B と 0x04 を分けるビット。実機で違えば直す)。`input_report_switch` + `input_sync`。続けて `wcd9306_jack_arm(wcd, !plugged)` で逆方向を待つ
- [ ] **Step 6: `static irqreturn_t wcd9306_jack_irq(int irq, void *data)` を書く** (threaded)
  0x09A を読み、ビット5 が無ければ `IRQ_NONE`。0x09E に 0x20 を書いて解除し、`wcd9306_jack_report` を呼んで `IRQ_HANDLED`
- [ ] **Step 7: `static int wcd9306_jack_init(struct wcd9306_codec *wcd)` を書き、`wcd9306_codec_probe` の最後で呼ぶ**
  `of_irq_get(wcd->dev->of_node, 0)` が 0 以下なら何もせず 0 を返す (735 で DT に無い場合も今まで通り動く)。`devm_input_allocate_device` → 名前、`input_set_capability(EV_SW, SW_HEADPHONE_INSERT)` → `input_register_device`。0x096 のビット5 だけマスクを外し、`devm_request_threaded_irq(..., NULL, wcd9306_jack_irq, IRQF_ONESHOT, "wcd9306-jack", wcd)`。最後に `wcd9306_jack_report` で今の状態を報告。component が再 probe されても二重に取らないよう `wcd->jack` が既にあれば報告だけする
- [ ] **Step 8: resume で状態を読み直す**
  `static int wcd9306_resume(struct device *dev)`: `wcd->jack` があれば `wcd9306_jack_report`。`DEFINE_SIMPLE_DEV_PM_OPS(wcd9306_pm, NULL, wcd9306_resume)` を `wcd9306_slim_driver.driver.pm` に
- [ ] **Step 9: モジュールをビルドする**
  `rm1027-build/ksrc/linux` で、前回と同じ環境 (Alpine clang 23.1.7。`ksrc/build-wled*.log` の時のやり方) で `sound/soc/codecs` のモジュールだけをビルドする。
  合格条件: 警告なしで `snd-soc-wcd9306.ko` ができる。`modinfo -F vermagic` が実機の `modinfo -F vermagic snd_soc_wcd9306` と一致する
- [ ] **Step 10: 実機で差し替えて確かめる** (手順を説明し、ユーザーの OK のあとで)
  元の .ko を `.orig` として残し、`rmmod snd_soc_apq8096 snd_soc_wcd9306` → 新しい .ko を `insmod` → `modprobe snd_soc_apq8096`。カードが戻らなければ .ko を置き換えて再起動する (告げてから)。
  合格条件: `/proc/bus/input/devices` に `WCD9306 Headset Jack`。`dmesg` にエラーがない。挿す→抜く→挿す→抜くで、`evtest` (無ければ Python で `EVIOCGSW` を読む) で毎回 1/0 が変わる。素早く2回抜き差ししても、最後の状態が正しい。結果を日付と版つきで port notes (`rm1027-port-notes.md` のヘッドホン行) に記録
- [ ] **Step 11: パッチを書き出してコミット**

```bash
git add kernel/0018-ASoC-codecs-wcd9306-headphone-jack-detection.patch
git commit -m "Kernel: WCD9306 headphone plug detection on the codec interrupt"
```

### Task 2: 常駐プログラム `cheip-jack` とサービス

**Files:**
- Create: `devices/microsoft-moneypenny-lte/pkg/cheip-jack` (Python 3、実行可能)
- Create: `devices/microsoft-moneypenny-lte/pkg/cheip-jack.initd`
- Create: `devices/microsoft-moneypenny-lte/pkg/test_cheip_jack.py` (`test_cheip_xtra.py` と同じ読み込み方: `SourceFileLoader`)
- Modify: `devices/microsoft-moneypenny-lte/pkg/APKBUILD` (source=、install、default runlevel への ln -s。`pkgrel` を上げる)

**Interfaces:**
- Consumes: Task 1 の入力デバイス (`SW_HEADPHONE` ビットを持つ `/dev/input/event*`)
- Produces: `SPEAKER_ON`、`SPEAKER_OFF`、`HEADPHONES_ON`、`HEADPHONES_OFF`: `list[tuple[str, str]]`。`switch_steps(headphones: bool) -> list[tuple[str, str]]`。`card_ready(cards_text: str, spk_dac: str | None) -> bool`。`wait_for_card() -> None`。`find_jack() -> int | None`。`main()`

- [ ] **Step 1: 失敗するテストを書く**

```python
UCM = os.path.join(HERE, "..", "..", "..", "system", "ucm", "Lumia735", "HiFi.conf")

def ucm_seq(device, kind):  # kind: "EnableSequence" / "DisableSequence"
    """HiFi.conf の SectionDevice."<device>" の cset を (name, value) のリストで"""

class Sequences(unittest.TestCase):
    def test_same_as_ucm(self):
        self.assertEqual(m.SPEAKER_ON, ucm_seq("Speaker", "EnableSequence"))
        self.assertEqual(m.SPEAKER_OFF, ucm_seq("Speaker", "DisableSequence"))
        self.assertEqual(m.HEADPHONES_ON, ucm_seq("Headphones", "EnableSequence"))
        self.assertEqual(m.HEADPHONES_OFF, ucm_seq("Headphones", "DisableSequence"))

    def test_old_output_off_first(self):
        self.assertEqual(m.switch_steps(True), m.SPEAKER_OFF + m.HEADPHONES_ON)
        self.assertEqual(m.switch_steps(False), m.HEADPHONES_OFF + m.SPEAKER_ON)

class Ready(unittest.TestCase):
    def test_waits_for_card_and_speaker(self):
        cards = " 0 [L735           ]: apq8096 - Lumia 735\n"
        self.assertFalse(m.card_ready("", None))
        self.assertFalse(m.card_ready(cards, "off"))
        self.assertTrue(m.card_ready(cards, "on"))

class NoJack(unittest.TestCase):
    def test_exits_quietly_without_input_device(self):
        # 入力デバイスが無ければ、ログを残して終了コード 0 で終わる
        # (サービスの再起動ループにしない)
        m.wait_for_card = lambda: None
        m.find_jack = lambda: None
        with self.assertRaises(SystemExit) as e:
            m.main()
        self.assertEqual(e.exception.code, 0)
```

- [ ] **Step 2: 実行して失敗を確かめる**
  Run: `python3 devices/microsoft-moneypenny-lte/pkg/test_cheip_jack.py`
  Expected: FAIL (`cheip-jack` が無い)
- [ ] **Step 3: `cheip-jack` を書く**
  構成は `devices/xiaomi-nitrogen/pmaports/device-xiaomi-nitrogen/nitrogen-jack` にならう (`find_jack` の `EVIOCGBIT(EV_SW)`、`read_jack` の `EVIOCGSW`、`drain`、SIGTERM)。違うところ:
  - カード名 `-c0` ではなく、`/proc/asound/cards` から "Lumia 735" のカード番号を取る
  - 起動待ち: `card_ready` が真になるまで 2 秒ごとに見る。最長 300 秒で、過ぎたら警告を出して進む。カードは `/proc/asound/cards`、`spk_dac` は `amixer cget name='SPK DAC Switch'` の値
  - 音量のコピーと mixer の購読はしない (シェルの `set_volume` が RX1〜RX4 をまとめて動かす)。マイクは触らない
  - 切り替えは `switch_steps` の全部を 1 回の `amixer -c N -s` (stdin バッチ) で流す
  - 終了時、イヤホンにしていたらスピーカーに戻す
  - ログ: 切り替えのたびに 1 行 (`headphones` / `speaker`)
- [ ] **Step 4: テストが通るのを確かめる**
  Run: `python3 devices/microsoft-moneypenny-lte/pkg/test_cheip_jack.py`
  Expected: OK
- [ ] **Step 5: `cheip-jack.initd` と APKBUILD**
  `nitrogen-jack.initd` と同じ形 (`command_background`、ログ `/var/log/cheip-jack.log`)。`depend() { need localmount; after cheip-firmware; }`。APKBUILD: `/usr/libexec/cheip/cheip-jack`、`/etc/init.d/cheip-jack`、`/etc/runlevels/default/cheip-jack` へのリンク
- [ ] **Step 6: コミット**

```bash
git add devices/microsoft-moneypenny-lte/pkg/cheip-jack devices/microsoft-moneypenny-lte/pkg/cheip-jack.initd devices/microsoft-moneypenny-lte/pkg/test_cheip_jack.py devices/microsoft-moneypenny-lte/pkg/APKBUILD
git commit -m "devices/microsoft-moneypenny-lte: move the sound to the headphones when plugged in"
```

### Task 3: 実機で通しで確かめて記録する

**Files:**
- Modify: `devices/microsoft-moneypenny-lte/README.md` (ヘッドホンの行: 自動切り替えあり、マイクは手動のまま)
- Modify: `rm1027-port-notes.md` (リポジトリ外、`~/orca/workspaces/cheip-os/`)

- [ ] **Step 1: 実機に入れる** (`ssh dev@172.16.42.1`、sftp は無いので `ssh … 'cat > file' < file`。doas でインストール先へ)。`cheip-jack` を `/usr/libexec/cheip/`、initd を置いて `rc-update add cheip-jack default` → `rc-service cheip-jack start`
- [ ] **Step 2: 音楽で試す** (手順を説明し、ユーザーの OK を待つ)
  Music で再生中に、挿す → イヤホンから鳴り、スピーカーは止まる → 抜く → スピーカーに戻る、を 3 回。音量キーがイヤホンでも効く。`/var/log/cheip-jack.log` に切り替えが 1 回ずつ出ている
- [ ] **Step 3: 挿したまま再起動** (再起動を告げ、OK を待つ)
  カード登録後に音楽を流し、イヤホンだけから鳴る
- [ ] **Step 4: スリープ中の抜き差し**
  画面を消して眠らせ (約1分)、そのあいだに抜く。起こして再生すると、スピーカーから鳴る
- [ ] **Step 5: 通話の経路と競合しないことを確かめる**
  コードを読んで、`cheip-jack` が mixer に触るのは、抜き差しのイベントと終了時だけであることを確かめる (`voice.rs` の `stop()` が通話後にスピーカーを切る既存の動きは変えない)。実機で通話はしない
- [ ] **Step 6: 記録してコミット**
  README と port notes に、確かめた日付・端末 (RM-1027)・カーネル版・cheip-shell 版・コミットを書く。メモリ `rm1027-headphone-jack.md` も更新する

```bash
git add devices/microsoft-moneypenny-lte/README.md
git commit -m "devices/microsoft-moneypenny-lte: headphone jack switching works"
```

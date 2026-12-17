# Lumia 636 deep sleep, 段階 4 の最初の一歩: 実装計画

> **For agentic workers:** この会話の中で superpowers:executing-plans で進める (持ち主はサブエージェントを望まない)。手順はチェックボックス。

**Goal:** 眠りの記録の 1 行ごとに「何が起こしたか」と「眠りの準備にかかった秒数」が残り、起きるたびの準備の 2.3〜2.6 秒がなくなる。

**Architecture:** `cheip-sleep` が tracefs の自分専用の instance に kprobe と電源の印を用意し、眠る直前に記録を始め、起きたら読んで原因を記録の行に足す。`report` は原因ごとの回数を出す。新しい小さなモジュール `cheip_fwcache` が、PM の通知の列からファームウェアのキャッシュ (`fw_pm_notify`) を外し、`cheip-sleep` がそれを `cheip_wake` と同じように読み込む。

**Tech Stack:** POSIX sh (636 は busybox ash、試験は dash と alpine の busybox) と awk、Python unittest、C (カーネル 6.16.12-r6039、clang 18、ツリー外のモジュール)。

**Spec:** `docs/superpowers/specs/2026-12-17-lumia-deep-sleep-design.md` の 6 章「最初の一歩」(結果は 13 章に書く)。

## Global Constraints

- ブランチ `rm1027-deepsleep` (`c834456` の上)、worktree `../rm1027-deepsleep`。push は持ち主に言われた時だけ、送り先は `fork` (github.com/ozero/cheip-os)。
- device tree もカーネル本体も変えない。カーネルは 6.16.12-r6039 だけ。
- モジュールのビルドは `cheip_idle` と同じ: `ubuntu:24.04` 系のコンテナ (`mcr.microsoft.com/powershell:7.5-ubuntu-24.04`) に clang-18、lld-18、llvm-18、make、libc6-dev、dwarves を入れ、`rm1027-build/ksrc/linux` を読み取り専用でつなぎ、`make -C /k M=/m ARCH=arm LLVM=1 modules`、`llvm-strip --strip-debug -R .BTF -R .BTF.ext -R .BTF.base`、`kernel/prebuilt/6.16.12/` に置く (シェルのパッケージがそこの `*.ko` を全部入れる)。
- tracefs は `/sys/kernel/tracing`、instance は `instances/cheip-sleep`、kprobe の組の名前は `cheip_sleep`。kprobe の定義 (12-18 に 636 で書き込めることを確かめた):
  - `p:cheip_sleep/wake_irq pm_system_irq_wakeup irq=%r0:u32`
  - `p:cheip_sleep/qmi rpmsg_wwan_ctrl:rpmsg_wwan_ctrl_callback len=%r2 b0=+0(%r1):u8 svc=+4(%r1):u8 f=+6(%r1):u8 m=+9(%r1):u16 mc=+8(%r1):u16`
  - `p:cheip_sleep/qrtr qrtr_smd:qcom_smd_qrtr_callback len=%r2 type=+4(%r1):u32 port=+28(%r1):u32 f=+32(%r1):u8 m=+35(%r1):u16`
  - `p:cheip_sleep/ept rpmsg_ept_cb len=%r2 b0=+0(%r1):u8 svc=+4(%r1):u8 f=+6(%r1):u8 m=+9(%r1):u16 mc=+8(%r1):u16`
- QMUX の読み方: `b0` が 1 なら QMI。`svc` 0 (ctl) はメッセージ番号が `mc`、通知は `f & 2`。ほかは `m`、通知は `f & 4`、応答は `f & 2`、どちらでもなければ要求。QRTR は `type` 1 がデータで、`f` と `m` は同じ読み方 (通知 4、応答 2)。サービスの名前: 0 ctl、1 wds、2 dms、3 nas、5 wms、9 voice、0x0b uim、0x0c pbm、0x10 loc、0x12 ims、0x1a wda、0x24 pdc、ほかは `svc0x<NN>`。
- 記録の行に足す部分 (`frozen` の後、`irqs` の前): `; woke <原因>[: <メッセージ>, <メッセージ>, <メッセージ>]; prep <秒> s`。取れない時は `; woke -; prep -`。
- ファイル: `/var/log/cheip-sleep.txt` (上限 200000 バイトのまま)。モジュールは `/lib/modules/6.16.12/extra/cheip/` (`cheip_idle.ko` の隣)。
- 636 で: 音の出る試験と固まる恐れのある試験は持ち主の OK の後、再起動は前に知らせる、IMSI、電話番号、住所はコミットにも会話にも出さない。眠らせる試験では、起こすアラームを眠る直前に設定する (12-18 に、遅い sync の前に設定して眠ったままにした)。

## Review Focus

- tracefs がない、`kprobe_events` に書けない、別のカーネルで関数がない: 今までどおり眠り、`woke -` か取れた分だけ (Task 1 の試験)。
- 記録を始めてから凍結までの間に来たメッセージ (ModemManager のやり取り) を原因に数えない (Task 1 の試験)。
- 1 回の実行で 2 回眠る: 2 回目の行に 1 回目のメッセージが混ざらない (Task 1 の試験)。
- `/proc/kallsyms` がゼロばかり (`kptr_restrict`): `cheip_fwcache` を読み込まず、そのまま眠る (Task 3 の試験)。
- `cheip_fwcache` を外すと、キャッシュの通知が列に戻る (Task 4 の 636 での確認)。

---

### Task 1: 何が起こしたかの記録

**Files:** Modify `devices/microsoft-moneypenny-lte/pkg/cheip-sleep`; test `devices/microsoft-moneypenny-lte/pkg/test_cheip_sleep.py`.

**Interfaces:**
- Produces: `trace_setup` (実行ごとに 1 回: instance を作り、`buffer_size_kb` 64、無い kprobe だけ定義、`events/cheip_sleep`、`events/power/suspend_resume`、`events/power/wakeup_source_activate` を有効に。失敗は黙って飛ばす)、`trace_start` (眠る直前: 記録を消して `tracing_on` 1)、`trace_woke` (起きた後: 読んで `; woke ...; prep ...` を出し、`tracing_on` 0)。
- Produces: 原因の書き方。`pm_system_irq_wakeup` の最後の 1 つ (`machine_suspend` の begin と end の間) の割り込みの名前 (`/sys/kernel/irq/<n>/actions`)。`/proc/interrupts` に同じ名前が 2 行以上あれば `<名前>/<hwirq>` (`/sys/kernel/irq/<n>/hwirq`)。割り込みがなく `wakeup_source_activate` があれば `ws <名前>`。どちらもなければ `-`。
- Produces: メッセージの書き方。`machine_suspend` の end から 1 秒以内の `qmi`、`ept`、`qrtr` を順に 3 つまで: `nas 0x0024 ind`、`ept` は前に `phone:` (例 `phone:wds 0x0022 ind`)、`b0` が 1 でない `qmi` は `at`、QRTR のデータは `qrtr <port> 0x<m> <ind|resp|req>`、それ以外の QRTR は `qrtr ctl <type>`。番号は 16 進 4 桁。
- Produces: `prep` は `freeze_processes` の begin から `suspend_enter` の begin を引いた秒 (小数 1 桁)。
- Consumes: Global Constraints の kprobe の定義と QMUX の読み方。

- [ ] **失敗する試験を書く** (`Phone` に `tracing()` を足す: `sys/kernel/tracing/kprobe_events` と `instances/` を作る。眠りの間の記録は `later("sys/kernel/tracing/instances/cheip-sleep/trace", ...)` で置く。行の形は 636 のもの、例 `          <idle>-0     [000] d.h2. 40074.558000: qmi: (rpmsg_wwan_ctrl_callback+0x0/0x6c) len=40 b0=1 svc=3 f=4 m=36 mc=9216`):
  - `test_record_names_what_woke_the_phone`: `suspend_enter[1] begin` 100.000、`freeze_processes[0] begin` 100.120、`machine_suspend[1] begin` 100.300、`wake_irq` irq=102 を 400.000、`machine_suspend[1] end` 400.001、その後 `qmi` svc=3 f=4 m=36 と svc=3 f=4 m=79、`/sys/kernel/irq/102/actions` `smd-edge`、`hwirq` `57`、`/proc/interrupts` に `smd-edge` が 2 行: 行に `; woke smd-edge/57: nas 0x0024 ind, nas 0x004f ind; prep 0.1 s;`。
  - `test_record_wake_by_the_alarm`: `wake_irq` irq=35 (`pm8xxx_rtc_alarm`、名前は 1 行だけ)、メッセージなし: `; woke pm8xxx_rtc_alarm; prep`。
  - `test_record_decodes_phone_qrtr_and_at`: `ept` svc=1 f=4 m=34、`qrtr` type=1 port=16390 f=4 m=34、`qmi` b0=65: `phone:wds 0x0022 ind, qrtr 16390 0x0022 ind, at`。
  - `test_record_wake_without_an_interrupt`: 割り込みなし、`wakeup_source_activate: alarmtimer state=...` が begin と end の間: `; woke ws alarmtimer;`。
  - `test_record_ignores_messages_before_the_sleep`: `machine_suspend` の begin より前の `qmi` は数えない (メッセージなしの行になる)。
  - `test_each_nap_has_its_own_cause`: 2 回の眠りで違う記録: 2 つの行がそれぞれ自分の原因だけ。
  - `test_record_without_tracefs`: `sys/kernel/tracing` がない: `sleeps() == [600]`、行に `; woke -; prep -;`。
  - 今までの試験はそのまま通る (`frozen` の後に新しい部分が入るので、`assertIn` の文字列が続きを含むものは直す)。
- [ ] `python3 devices/microsoft-moneypenny-lte/pkg/test_cheip_sleep.py` を流し、新しい試験が失敗するのを見る。
- [ ] `cheip-sleep` に `trace_setup`、`trace_start`、`trace_woke` を書き、`nap` の `echo freeze` の直前に `trace_start`、記録の行を書く時に `$(trace_woke)` を `depth` の後に入れる。冒頭の説明に 1 段落足す。
- [ ] 試験を流して全部通る。alpine の busybox でも流す: `docker run --rm -v "$PWD":/p:ro alpine:edge sh -c 'apk add -q python3; cp -r /p /w; cd /w; python3 test_cheip_sleep.py'` (`devices/microsoft-moneypenny-lte/pkg` で)。`sh -n` と `busybox sh -n` も。
- [ ] コミット `cheip-sleep: record what woke the phone (tracefs, kprobes)`。

### Task 2: report に原因ごとの回数

**Files:** Modify `cheip-sleep` (`report`); test `test_cheip_sleep.py`.

**Interfaces:**
- Consumes: Task 1 の `; woke ...; prep ...`。
- Produces: `report` の `interrupts while asleep` の前に 2 行: `woken by: <原因> [<最初のメッセージ>] <回数>, ...` (多い順に 5 つまで、同じ回数なら記録に先に出た順。メッセージがなければ原因だけ。`woke -` は数えない。1 つもなければ `woken by: -`) と `prep: <平均> s on average (<回数> sleeps)` (`prep -` は数えない。1 つもなければ `prep: -`)。

- [ ] **失敗する試験**:
  - `test_report_counts_the_wake_causes`: `report start` の後に `woke smd-edge/57: nas 0x0024 ind` が 2 行、`woke smd-edge/57: nas 0x004f ind, nas 0x0024 ind` が 1 行、`woke pm8xxx_rtc_alarm` が 1 行、`woke -` が 1 行: `woken by: smd-edge/57 nas 0x0024 ind 2, smd-edge/57 nas 0x004f ind 1, pm8xxx_rtc_alarm 1`。
  - `test_report_prep_average`: `prep 0.1 s` と `prep 0.3 s` と `prep -`: `prep: 0.2 s on average (2 sleeps)`。
  - `test_report_sums_since_the_marker` の期待に、古い形の行だけの時の `woken by: -` と `prep: -` を足す。
- [ ] 流して失敗を見る、`report` を直す、流して全部通る (alpine でも)。
- [ ] コミット `cheip-sleep: report what woke the phone, and the time to get ready`。

### Task 3: モジュール `cheip_fwcache` と、`cheip-sleep` からの読み込み

**Files:** Create `kernel/fwcache/cheip_fwcache.c`, `kernel/fwcache/Makefile` (`kernel/idle/Makefile` と同じ形); create `kernel/prebuilt/6.16.12/cheip_fwcache.ko`; modify `cheip-sleep`; test `test_cheip_sleep.py`.

**Interfaces:**
- Produces: モジュールの引数 `lookup` (unsigned long、`kallsyms_lookup_name` のアドレス)。読み込み: `sprint_symbol` で `kallsyms_lookup_name+0x0/` で始まらなければ `-EINVAL` と `cheip_fwcache: lookup= points at %#lx, not kallsyms_lookup_name`。`pm_chain_head` (`struct blocking_notifier_head *`) と `fw_pm_notify` を探し、`rwsem` を読みで持って列をたどり、`notifier_call == fw_pm_notify` の項目を見つけ、離してから `unregister_pm_notifier`。見つからなければ `-ENOENT` と `cheip_fwcache: fw_pm_notify is not in the PM chain`。成功で `cheip_fwcache: firmware cache off for sleep`。外す時は `register_pm_notifier` で戻し `cheip_fwcache: firmware cache back on`。
- Produces: `cheip-sleep` の `fwcache_off` (`cheip_wake` の後、眠りの繰り返しの前に 1 回): 読み込み済みなら何もしない。`/proc/kallsyms` の `kallsyms_lookup_name` のアドレスで `modprobe cheip_fwcache lookup=0x<addr>`。アドレスが空かゼロばかりなら読み込まない。読み込めない時は理由を 1 回だけ記録 (`firmware cache stays on: <理由>`、印 `/run/cheip-fwcache-noted`) して、そのまま眠る。

- [ ] **失敗する試験** (偽の `modprobe` に、モジュールごとの失敗 `modprobe-fails-<名前>` を足す):
  - `test_turns_the_firmware_cache_off`: `proc/kallsyms` に `c0210cf8 T kallsyms_lookup_name`: `modprobe cheip_fwcache lookup=0xc0210cf8` が呼ばれ、`sleeps() == [600]`。
  - `test_firmware_cache_already_off`: `sys/module/cheip_fwcache` がある: `cheip_fwcache` の `modprobe` はない。
  - `test_sleeps_when_the_firmware_cache_stays_on`: `modprobe-fails-cheip_fwcache`: 2 回実行しても眠り、記録の `firmware cache stays on:` は 1 行だけ。
  - `test_no_kernel_addresses`: `00000000 T kallsyms_lookup_name`: `cheip_fwcache` の `modprobe` はなく、眠る。
- [ ] 流して失敗を見る、`fwcache_off` を書く、流して全部通る (alpine でも)。
- [ ] モジュールを書いてビルド。確かめる: 警告 0、`vermagic` が `cheip_wake.ko` と同じ、`modprobe --dump-modversions` の値が `rm1027-build/ksrc/Module.symvers.full-r6039` と全部一致、`kln("...")` で探す名前がすべて `rm1027-build/ksrc/linux/System.map` に ` [TtDd] <名前>` である (`pm_chain_head` は `d`、`fw_pm_notify` は `t`)。わざと名前を 1 つ間違えて、この確認が失敗するのを一度見る。
- [ ] コミット `kernel: cheip_fwcache, no firmware cache for sleep` と `cheip-sleep: firmware cache off before sleeping`。

### Task 4: 636 で

- [ ] USB で入れる: `cheip-sleep` (前のものは `cheip-sleep.bak2`)、`cheip_fwcache.ko` を `/lib/modules/6.16.12/extra/cheip/`、`depmod`。
- [ ] モジュール: `lookup=0x1` は断られ `dmesg` に `cheip_fwcache: lookup= points at`。正しいアドレスで読み込め `firmware cache off for sleep`。`rmmod` で `back on`。
- [ ] ケーブルありで眠らせる (持ち主に画面を消してもらってから): `/var/lib/cheip/sleep-plugged` を置き、`cheip-sleep 60` を切り離して動かす。戻ったら記録の行に `woke pm8xxx_rtc_alarm` かモデム、`prep` が 0.3 s 以下、`dmesg` の眠りの始めに `Direct firmware load` がない。モバイルデータ、Wi-Fi、`cheip-phone` の登録が起きた後も生きている。
- [ ] `rmmod cheip_fwcache` してもう一度ケーブルありで眠らせ、`prep` が 2 s 前後に戻り `Direct firmware load ... adsp.mbn` が出る (列に戻った)。もう一度読み込む。`sleep-plugged` を消す。
- [ ] 持ち主が 2 時間ほど外で普段どおり持ち歩く (`report start` を置いてから)。戻ったら `cheip-sleep report` と行を読み、何がどれだけ起こしたか、メッセージの種類ごとの回数、`prep` の平均をまとめる。
- [ ] 結果 (日付、機種、パッケージの版、コミット) を設計書の 13 章に書き、2 つの写しを同じにする。コミット `docs: Lumia deep sleep, stage 4 first step results`。減らすものは、この結果を持ち主に見せて次の計画で決める。

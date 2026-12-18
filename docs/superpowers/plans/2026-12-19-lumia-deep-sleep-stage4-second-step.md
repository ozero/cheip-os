# Lumia 636 deep sleep, 段階 4 の 2 歩目: 実装計画

> **For agentic workers:** この会話の中で superpowers:executing-plans で進める (持ち主はサブエージェントを望まない)。手順はチェックボックス。

**Goal:** 外で持ち歩いても、1 回の目覚めが中央値 7 秒以下になり、一続きの眠りの間は ModemManager の NAS の通知で起こされなくなる。あわせて、起動のたびに LTE だけ、充電は BL-5H の値、シェルの電池の表は BL-5H。

**Architecture:** `cheip-sleep` は、一続きの眠りの最初だけ `sync` し、最初の眠りの前に新しいヘルパー `cheip-login1` を立てる。ヘルパーは logind の代わりに `org.freedesktop.login1` の名前を持ち、`PrepareForSleep(true)` で ModemManager を terse モードにし、`cheip-sleep` が終わると `PrepareForSleep(false)` で戻す。ModemManager は `--test-quick-suspend-resume` で起動する。`cheip-modem-setup` は日本の SIM で LTE だけにし、`dtb.py` は充電の 3 つの値を書き換え、シェルは device tree で電池の表を選ぶ。

**Tech Stack:** POSIX sh (636 は busybox ash、試験は dash と alpine の busybox)、Python 3 (標準ライブラリと PyGObject の `Gio`/`GLib`)、D-Bus、Rust (シェル)。

**Spec:** `docs/superpowers/specs/2026-12-17-lumia-deep-sleep-design.md` の 6 章「2 歩目」と 11 章 (結果は 13 章に書く)。

## Global Constraints

- ブランチ `rm1027-deepsleep`、worktree `../rm1027-deepsleep`。push は持ち主に言われた時だけ、送り先は `fork`。
- カーネルは変えない (6.16.12-r6039)。device tree は充電の 3 つの値だけ、同じ長さで書き換える。逆コンパイルし直さない。
- ModemManager のパッケージは変えない。elogind は入れない。
- Python は標準ライブラリと `gi` (636 は py3-gobject3 3.58.1) だけ。パッケージの `depends` に `python3 py3-gobject3` を足す。
- `cheip-login1` の名前と道: `/usr/libexec/cheip/cheip-login1`、D-Bus の名前 `org.freedesktop.login1`、オブジェクト `/org/freedesktop/login1`、インターフェース `org.freedesktop.login1.Manager`。メソッド `Inhibit(s what, s who, s why, s mode) → h`、シグナル `PrepareForSleep(b start)`。
- `cheip-login1` が標準出力に書く 1 行 (この文字のまま): `quiet` (ModemManager が準備を終えた)、`no answer`、`left alone: no ModemManager`、`left alone: ModemManager without --test-quick-suspend-resume`、`left alone: logind is running`。
- `cheip-sleep` の記録: 一続きの眠りに 1 回 `modem notices: <ヘルパーの行>` (行がなければ `modem notices: -`)。
- 充電の値 (`/soc/spmi@fc4cf000/pm8226@0/charger@1000`): `qcom,fast-charge-high-threshold-voltage` 4200000、`qcom,auto-recharge-threshold-voltage` 4100000、`qcom,fast-charge-current-limit` 850000。
- BL-5H (636 の EFIESP の `BATTERY.PROVISION`、23 ℃): 1830 mAh、開放電圧と残量 (mV, %): (3100,0) (3353,1) (3470,2) (3549,3) (3605,4) (3641,5) (3655,6) (3661,7) (3665,8) (3668,9) (3670,10) (3696,15) (3731,20) (3750,25) (3761,30) (3766,35) (3772,40) (3782,45) (3796,50) (3823,55) (3863,60) (3888,65) (3915,70) (3945,75) (3977,80) (4016,85) (4059,90) (4104,95) (4159,100)。
- 636 で: ModemManager を起こし直す時と再起動の前に知らせる。IMSI、電話番号、住所、Wi-Fi の名前はコミットにも会話にも出さない。
- 試験: `devices/microsoft-moneypenny-lte/pkg` で `python3 test_cheip_sleep.py`、`python3 test_cheip_login1.py`、`python3 test_cheip_modem_setup.py`。`devices/microsoft-moneypenny-lte` で `python3 test_dtb.py`。`cheip-sleep` は alpine でも: `docker run --rm -v "$PWD":/p:ro alpine:edge sh -c 'apk add -q python3; cp -r /p /w; cd /w; python3 test_cheip_sleep.py'`。シェル: `cd shell && cargo test --no-default-features --features screens --lib`。

## Review Focus

- ModemManager が `--test-quick-suspend-resume` なしで動いている (標準の「full」は眠りの合図でモデムを外す): ヘルパーは何も送らない (Task 2 の試験)。
- `cheip-sleep` が途中で殺される: ModemManager が terse のまま残らない。ヘルパーが `--pid` の消えたのを見て `PrepareForSleep(false)` を送る (Task 2 の試験)。
- 時間切れで終わった直後に次の `cheip-sleep` が始まる: 前のヘルパーが名前を手放してから `cheip-sleep` が終わる (Task 3 の試験)。
- 最初の眠りが断られる (待っている間に画面がついた): ヘルパーは止められ、ModemManager は戻る (Task 3 の試験)。
- 起動の時に SIM がまだ読めない、外国の SIM: モードはそのまま (Task 5 の試験)。

---

### Task 1: `sync` は一続きの眠りの最初だけ

**Files:** Modify `devices/microsoft-moneypenny-lte/pkg/cheip-sleep` (`nap()` の `sync` と注記); test `devices/microsoft-moneypenny-lte/pkg/test_cheip_sleep.py`.

**Interfaces:** Produces: 変わらず `nap SECONDS`。`sync` は `first` が 1 の時だけ (`state_snapshot` と同じ条件)。

- [ ] `Phone.__init__` に偽の `sync` を足す (`self.tool("sync", f'echo sync >> {t}/calls\n')`)。試験を書く:
  - `test_syncs_once_per_series`: `naps("100", "100")` で `run()` → 眠りは 3 回、`calls` の `sync` は 1 行。
  - `test_each_run_syncs_again`: `naps("100")` で `run()` を 2 回 → `sync` は 2 行。
- [ ] 流して `test_syncs_once_per_series` が失敗するのを見る (`sync` が 3 行)。
- [ ] `nap()` の `sync` を `[ "$first" = 0 ] || sync` にし、注記に理由 (SD カードで 4.5〜15 s、2026-12-19) と引き換え (途中で電池が切れると途中の書き込みが残らないことがある) を書く。
- [ ] 流して全部通る (alpine でも)。`sh -n` と `busybox sh -n`。
- [ ] コミット: `cheip-sleep: sync once per series of naps`。

### Task 2: `cheip-login1` (logind の代わりに ModemManager へ眠りを知らせる)

**Files:** Create `devices/microsoft-moneypenny-lte/pkg/cheip-login1`、`devices/microsoft-moneypenny-lte/pkg/cheip-login1.conf`、`devices/microsoft-moneypenny-lte/pkg/test_cheip_login1.py`; modify `devices/microsoft-moneypenny-lte/pkg/APKBUILD`.

**Interfaces:**
- Produces: `cheip-login1 --pid PID [--settle 6] [--answer 2]`。Global Constraints の 1 行を書いて flush し、`left alone` の時はすぐ 0 で終わる。それ以外は SIGTERM、SIGINT、SIGHUP、または PID が消えた時 (5 秒ごとに見る) に `PrepareForSleep(false)` を送り、ModemManager の `Inhibit` に答えて (最大 `--answer` 秒) 0 で終わる。
- Produces: `mm_mode(proc="/proc") -> str | None`: `cmdline` の最初が `ModemManager` で終わるプロセス。`--test-quick-suspend-resume` があれば `"quick"`、なければ `"full"`、なければ `None`。
- Produces: `cheip-login1.conf` → `/usr/share/dbus-1/system.d/cheip-login1.conf`: `<policy user="root">` に `<allow own="org.freedesktop.login1"/>` と `<allow send_destination="org.freedesktop.login1"/>`。

順番 (ModemManager の `mm-sleep-monitor-systemd.c` に合わせる): `bus_own_name` (`DO_NOT_QUEUE`、取れなければ `left alone: logind is running`)。ModemManager は持ち主が現れると `Inhibit` を呼ぶ。答えは `os.pipe()` の書く側を `Gio.UnixFDList` で返し、自分の書く側は閉じ、読む側を `GLib.io_add_watch` (IN|HUP) で見る。`Inhibit` が来た後 (来なければ `--answer` 秒の後) に `PrepareForSleep(true)`。全部の読む側が閉じたら `quiet`、`--settle` 秒で閉じなければ `no answer`。`Inhibit` が来なかった時は送った 1 秒後に `no answer`。

- [ ] 試験を書く。単体: `test_mm_mode` (偽の proc に `ModemManager\0--test-quick-suspend-resume\0` → `"quick"`、`/usr/sbin/ModemManager\0` → `"full"`、ほかのプロセスだけ → `None`)。結合: 自前の `dbus-daemon --session --nofork --print-address=1` を立て、`DBUS_SYSTEM_BUS_ADDRESS` で両方につなぐ。偽の ModemManager (試験の中の Python の小さなスクリプト) は `mm-sleep-monitor-systemd.c` と同じに動く (proxy は `DO_NOT_AUTO_START | DO_NOT_LOAD_PROPERTIES`、持ち主が現れたら `Inhibit`、`true` で受け取った fd を `--hold` 秒後に閉じる、`false` でまた `Inhibit`)。出来事をファイルに書く。ヘルパーは `PROC` を偽の proc に書き換えた写しを動かす。
  - `test_tells_modemmanager_and_waits_for_it`: 出力 `quiet`。出来事 `inhibit, sleep, released` の順。
  - `test_wakes_modemmanager_on_term`: `quiet` の後に SIGTERM → 3 秒以内に終わり、終わり値 0、出来事の最後が `wake, inhibit`。
  - `test_wakes_when_the_pid_is_gone`: `--pid` にすぐ終わるプロセス → 12 秒以内にひとりで終わり、出来事の最後が `wake, inhibit`。
  - `test_modemmanager_that_never_releases`: 偽の ModemManager が fd を閉じない、`--settle 1` → 出力 `no answer`。
  - `test_leaves_full_suspend_modemmanager_alone`: 偽の proc に旗なし → 出力 `left alone: ModemManager without --test-quick-suspend-resume`、すぐ終わる、出来事に `sleep` がない。
  - `test_logind_already_there`: 別のつなぎが名前を持っている → 出力 `left alone: logind is running`。
  - `test_policy_lets_root_own_login1`: `cheip-login1.conf` を XML として読み、上の 2 つの `allow` がある。
- [ ] 流して全部失敗するのを見る (ファイルがない)。
- [ ] `cheip-login1` を書く (`#!/usr/bin/python3`、`PROC = "/proc"`、`gi.require_version("Gio", "2.0")`、`GLib.MainLoop`、`GLib.unix_signal_add`)。冒頭の注記に、なぜ要るか (Cheip OS に logind がない、ModemManager の terse モード、2026-12-19 の記録) を書く。`cheip-login1.conf` を書く。`APKBUILD`: `source` に 2 つ、`depends="cheip-shell python3 py3-gobject3"`、`install -Dm755 … /usr/libexec/cheip/cheip-login1`、`install -Dm644 … /usr/share/dbus-1/system.d/cheip-login1.conf`。
- [ ] 流して全部通る。
- [ ] コミット: `cheip-login1: tell ModemManager the phone sleeps, as logind would`。

### Task 3: `cheip-sleep` がヘルパーを使う

**Files:** Modify `devices/microsoft-moneypenny-lte/pkg/cheip-sleep`; test `devices/microsoft-moneypenny-lte/pkg/test_cheip_sleep.py`.

**Interfaces:**
- Consumes: Task 2 の `cheip-login1 --pid PID` と出力の 1 行。
- Produces: 先頭の変数 `LOGIN1=/usr/libexec/cheip/cheip-login1` と `LOGIN1_WAIT=50` (0.2 秒の回数)。`login1_on` (最初の眠りの block、`trace_setup` の後): 実行できなければ何もしない。`"$LOGIN1" --pid $$ > /run/cheip-login1.out 2>/dev/null 9>&- &`、出力の 1 行かヘルパーの終わりか `LOGIN1_WAIT` まで待ち、`note "modem notices: <行 or ->"`、`trap login1_off EXIT` と `trap 'exit 3' INT TERM HUP`。`login1_off`: ヘルパーに TERM を送り、終わるまで最大 3 秒待つ。

- [ ] 試験を書く。`Phone` は `LOGIN1=` の行を偽のヘルパー (`bin/cheip-login1`) に、`LOGIN1_WAIT=50` を `LOGIN1_WAIT=5` に書き換える。偽は `calls` に `login1 start $*` を書き、`$T/login1-line` の中身を出力し、TERM で `login1 term` を書いて (`$T/login1-slow` があれば 0.5 秒待ってから `login1 exited` を書いて) 終わる。
  - `test_tells_modemmanager_once_per_series`: 2 回眠る → `login1 start --pid` は 1 行、記録に `modem notices: quiet` が 1 行。
  - `test_wakes_modemmanager_when_the_series_ends`: `run()` の後、`calls` の最後の方に `login1 term`。
  - `test_helper_gone_before_cheip_sleep_ends`: `login1-slow` あり → `run()` が返った時に `login1 exited` が `calls` にある。
  - `test_sleeps_without_the_helper`: 偽を消す → 眠り、記録に `modem notices` がない。
  - `test_helper_that_says_nothing`: 空の行 → 記録に `modem notices: -`、それでも眠る。
  - `test_refused_first_nap_wakes_modemmanager`: 偽が始まると `run/cheip-screen-off` を消す → 眠りは 0 回、`login1 term` がある。
- [ ] 流して失敗するのを見る。
- [ ] `login1_on` と `login1_off` を書く。冒頭の注記と `Wakes:` の段落に、眠りの間は ModemManager の通知が止まることを書く。
- [ ] 流して全部通る (alpine でも)。`sh -n` と `busybox sh -n`。
- [ ] コミット: `cheip-sleep: ModemManager quiet for a series of naps`。

### Task 4: ModemManager を `--test-quick-suspend-resume` で起動する

**Files:** Create `devices/microsoft-moneypenny-lte/pkg/modemmanager.confd`、`devices/microsoft-moneypenny-lte/pkg/org.freedesktop.ModemManager1.service`; modify `APKBUILD`; test `test_cheip_login1.py`.

**Interfaces:** Produces: `/etc/conf.d/modemmanager` (`modemmanager_opts="--test-quick-suspend-resume"`)。`/usr/local/share/dbus-1/system-services/org.freedesktop.ModemManager1.service` (`Name=org.freedesktop.ModemManager1`、`Exec=/usr/sbin/ModemManager --test-quick-suspend-resume`、`User=root`、`SystemdService=dbus-org.freedesktop.ModemManager1.service`)。D-Bus は `/usr/local/share` を `/usr/share` より先に探す。

- [ ] 試験 `test_modemmanager_gets_quick_suspend_both_ways`: 2 つのファイルにこの旗があり、`APKBUILD` がこの 2 つの道に入れる。流して失敗を見る。
- [ ] ファイルを書き、それぞれの注記に理由 (terse モード、`cheip-login1`、D-Bus の起動が先に来る 636) を書く。`APKBUILD` に足す。
- [ ] 流して通る。
- [ ] コミット: `ModemManager: quick suspend/resume on the Lumia 636`。

### Task 5: 日本の SIM で LTE だけ (`cheip-modem-setup`)

**Files:** Modify `devices/microsoft-moneypenny-lte/pkg/cheip-modem-setup`; test `devices/microsoft-moneypenny-lte/pkg/test_cheip_modem_setup.py`.

**Interfaces:** Produces:
- `nas_call(device, msg, payload: bytes) -> dict | None`: NAS の cid を取り、送り、返し、結果が 0 なら TLV の dict。`set_data_centric` もこれを使う。
- `parse_home_mcc(tlvs: dict) -> int | None`: NAS Get Home Network (0x0025) の TLV 0x01 (`<H` mcc、`<H` mnc、…) の mcc。
- `home_mcc(device, tries=5, pause=2.0) -> int | None`: 読めるまで繰り返す (起動の時は SIM がまだのことがある)。
- `wants_lte_only(mcc) -> bool`: 440、441 だけ True。
- `lte_only_payload() -> bytes`: TLV 0x11 (mode preference) = `struct.pack("<H", 0x0010)` (LTE)。NAS 0x0033 で送る `set_lte_only(device) -> bool`。
- `main()` の出力: `modem setup: 4G only: ok` (または `refused`)、`modem setup: home network not in Japan, modes stay`、`modem setup: home network unknown, modes stay`。MCC は出さない。

- [ ] 試験を書く: `test_japanese_home_networks` (440、441 True。222、None False)、`test_mode_preference_tlv` (`== bytes([0x11, 0x02, 0x00, 0x10, 0x00])`)、`test_reads_the_home_mcc` (`{0x01: struct.pack("<HHB", 440, 11, 0)}` → 440、`{}` → None、2 バイトだけ → None)、`test_main_sets_lte_only_in_japan` と `test_main_leaves_modes_alone_abroad` と `test_main_home_network_unknown` (`unittest.mock.patch.object` で `home_mcc`、`set_lte_only`、`set_profile`、`set_data_centric`、`saved_gsm` を置き換え、`set_lte_only` が呼ばれたか、出力の行)。
- [ ] 流して失敗するのを見る。
- [ ] 書く。注記の 1. 2. に 3. を足す (LTE だけ、日本の SIM の時、日本に 2G/3G はない、モデムは再起動で忘れる)。
- [ ] 流して全部通る。
- [ ] コミット: `cheip-modem-setup: LTE only with a Japanese SIM`。

### Task 6: 充電を BL-5H の値に (`dtb.py`)

**Files:** Modify `devices/microsoft-moneypenny-lte/dtb.py`; create `devices/microsoft-moneypenny-lte/test_dtb.py`.

**Interfaces:** Produces:
- `CHARGER = "/soc/spmi@fc4cf000/pm8226@0/charger@1000"` と `BL5H_CHARGER` (Global Constraints の 3 つの値)。
- `set_u32(dtb: bytes, path: str, values: dict) -> bytes`: FDT の構造部 (トークン 1 BEGIN_NODE 名前は NUL まで 4 に揃える、2 END_NODE、3 PROP `len` `nameoff` 値は 4 に揃える、4 NOP、9 END。ヘッダーはビッグエンディアンで `off_dt_struct` が 8、`off_dt_strings` が 12) をたどり、`path` のノードの、名前の合う長さ 4 の値を書き換える。長さは変わらない。ノードか値がなければ `ValueError` (名前を入れる)、長さが 4 でなければ `ValueError`。
- `main()`: `dtb-lumia.py` の後に `dst` を読んで `set_u32(…, CHARGER, BL5H_CHARGER)` を書き戻す。`dtb.py --charger in.dtb out.dtb`: これだけ (dtc は要らない、636 の上の木に使う)。

- [ ] 試験を書く。試験の中に小さな FDT を作る関数 (ノードの木 → ヘッダー、構造部、文字列部)。
  - `test_sets_the_bl5h_charger_values`: 3 つの値と、別の値 `qcom,minimum-input-voltage` 4300000 を持つノード → 3 つが新しい値、別の値はそのまま、長さは同じ。
  - `test_same_name_elsewhere_untouched`: 別のノードの同じ名前の値はそのまま。
  - `test_missing_node_is_an_error`、`test_missing_value_is_an_error`: `ValueError`、文に `charger@1000` か値の名前。
  - `test_charger_mode_on_files`: `python3 dtb.py --charger a.dtb b.dtb` → b に新しい値、a はそのまま。
- [ ] 流して失敗するのを見る。
- [ ] 書く。`dtb.py` の冒頭の一覧に 10. (充電、BL-5H、`battery.json` の値、`dtb-lumia.py` の後で長さを変えずに) を足す。
- [ ] 流して全部通る。
- [ ] コミット: `dtb.py: charge the Lumia 636 battery as Nokia's BL-5H profile says`。

### Task 7: シェルの電池の表を機種で選ぶ

**Files:** Modify `shell/src/system.rs` (`battery()`、`cv_floor`、`BATTERY_MAH` を使う所、`soc_from_ocv`、`mod tests`)。

**Interfaces:** Produces:
- `pub struct BatteryProfile { pub name: &'static str, pub ocv: &'static [(i32, i32)], pub mah: f64, pub r_ohm: f64, pub charge_drop_mv: i32, pub cv_enter_mv: i32, pub cv_keep_mv: i32 }`
- `pub const BV_T5A` (今の表、2220、0.14、90、4240、4150) と `pub const BL_5H` (Global Constraints の表、1830、0.13 = 126 mΩ の中ほど、105 = 850 mA × 126 mΩ、4180、4100)。表の最後は今と同じく `(9999, 100)`。
- `pub fn profile_for(compatible: &[u8]) -> &'static BatteryProfile`: NUL で区切った中に `microsoft,moneypenny` があれば `BL_5H`、なければ `BV_T5A`。`fn battery_profile()` は `/proc/device-tree/compatible` を 1 回読む (`OnceLock`)。
- `pub fn soc_from_ocv_in(p: &BatteryProfile, mv: i32) -> i32`。`soc_from_ocv(mv)` はこれに `battery_profile()` を渡す。`fn cv_entered(p, mv) -> bool` (`mv >= p.cv_enter_mv`) を `cv_floor` が使う。`battery()` の 90 と 0.14、`BATTERY_MAH` は全部 `battery_profile()` から。

- [ ] 試験を書く: `battery_profile_by_device_tree` (`b"microsoft,moneypenny\0qcom,msm8926\0qcom,msm8226\0"` → `"BL-5H"`、`b"microsoft,superman-lte\0qcom,msm8926\0"` → `"BV-T5A"`、`b""` → `"BV-T5A"`)、`bl5h_table` (3100 → 0、3796 → 50、4159 → 100、4300 → 100、3685 → 12)、`charge_phase_by_battery` (`cv_entered(&BL_5H, 4190)` は true、`cv_entered(&BV_T5A, 4190)` は false)。今の BV-T5A の試験は `soc_from_ocv_in(&BV_T5A, …)` にする (値は同じ)。
- [ ] `cargo test --no-default-features --features screens --lib system::tests` で失敗を見る (名前がない)。
- [ ] 書く。注記に、BL-5H の表の出どころ (636 の EFIESP、2013-10-18) を書く。
- [ ] 流して全部通る (`--lib` 全体も)。`cargo check --no-default-features --features screens --lib` に警告を増やさない。
- [ ] コミット: `shell: BL-5H battery table on the Lumia 636`。636 には入れない (6 章)。

### Task 8: 636 で入れて確かめる

**Files:** なし (結果は Task 9)。

- [ ] 入れる前の版を控える (`*.bak3`)。`cheip-sleep`、`cheip-login1`、`cheip-login1.conf`、`modemmanager.confd`、`org.freedesktop.ModemManager1.service`、`cheip-modem-setup` を `ssh … 'cat > …'` で入れる。sha256 をコミットのものと比べる。
- [ ] 持ち主に知らせてから ModemManager を起こし直す: `kill` の後 `mmcli -L` で D-Bus から起動させる。`/proc/<pid>/cmdline` に旗がある。モバイルデータ、IMS の登録が戻る。
- [ ] ケーブルありの短い眠り (`/var/lib/cheip/sleep-plugged`、アラームは眠る直前): 記録に `modem notices: quiet`。ModemManager のログ (`logread` か `/var/log/messages`) に `system is about to suspend`、`terse`、`ready to sleep`、終わりに `system is resuming`、`syncing`。起きた後にデータと IMS が生きている。1 回の目覚めの間隔が 7 秒以下。
- [ ] 充電の木: 636 の上で `python3 dtb.py --charger /boot/qcom-msm8926-microsoft-superman-lte.dtb /tmp/bl5h.dtb`。`dtc -I dtb -O dts` で両方を出して比べ、違いは 3 つの値だけ。元を `/boot/…dtb.pre-bl5h` に残し、`/boot` と `/var/lib/cheip/superman-patched.dtb` を入れ替える。
- [ ] 知らせてから再起動。起動の後: 4 コア、画面、Wi-Fi、データ、IMS。`smbb-bif` の `VOLTAGE_MAX=4200000`、`CURRENT_MAX=850000`。ModemManager の旗。`mmcli` の現在のモードが `allowed: 4g`、`cheip-modem-setup` の出力に `4G only: ok`。
- [ ] 持ち主に頼む: ケーブルを抜いて家に置く記録と、持ち歩く記録。着信と SMS は持ち主の OK の後に 1 回ずつ。

### Task 9: 結果を書く

**Files:** Modify `docs/superpowers/specs/2026-12-17-lumia-deep-sleep-design.md` (13 章); snaggletooth の写しを同じにする。

- [ ] 13 章に「2026-12-19: 段階 4 の 2 歩目」を足す (日付、機種、パッケージの版、コミット、sha256、Task 8 の結果の表、持ち歩いた記録)。`cmp` で写しと同じ。
- [ ] コミット: `docs: Lumia deep sleep, stage 4 second step results`。

# Lumia 636でのVoLTE: 調査結果と計画

作成: 2026-12-13。実機: Lumia 636 (RM-1027)、楽天モバイル (440-11)、eSIM.meカード。
ソフト: Nura edge、カーネル 6.16.12-r6039、ModemManager 1.25.95_git20261117、libqmi 1.38.0、
cheip-shellは ab49bc5 + 未コミットのAPN画面。

## 結論

Linux側でIMSの処理を行う方式(案A)を進める。モデム内蔵のIMSを使う方式(案B)は予備とする。
最大の関門だった楽天への登録(SIP REGISTER)は、2026-12-13に成功した。

## 実機で確かめたこと (2026-12-13)

| 項目 | 結果 |
|---|---|
| 網のVoLTE対応 (NAS system info) | IMS voice support: yes |
| APN `ims` への接続 (ModemManager、IPv6) | 成功。wwan1に割り当て。データ通信(wwan0)と同時に使えた |
| P-CSCFの通知 | 一時プロファイル(PCO=1、IMCN=1)で接続すると、IPv6アドレスが2つ届いた (WDS 0x002D、TLV 0x2E)。PCO=0では0件 |
| USIMの論理チャネル | 開閉とも成功 (QMI UIM)。AUTHENTICATEは未実行 |
| 後始末 | 一時プロファイルは削除済み。データ通信は正常 |
| カーネル | CONFIG_XFRM / XFRM_USER / INET6_ESP が無い |
| モデム内蔵IMS | 部品はあるが無効。IMSA/IMSSは InvalidServiceType、IMS用PDC設定は0件 |

(着信と音声は2026-12-14に確認。段階2、段階3を参照。全体のまとめは VOLTE-REPORT-2026-12-14.md)

## 段階1の結果 (2026-12-13): 合格

- `imsreg.py` で登録に成功。REGISTER → 401 → SIMで認証 (再同期なし) → ESP内のREGISTER → 200 OK → 登録解除も200 OK。
- 楽天側の条件: AKAv1-MD5、hmac-sha-1-96 + aes-cbc、UDPで可、登録の有効期間 22200秒。
  User-Agentなし、IMEIは636本来の値で受け付けられた。識別情報はISIMから読んだもの。
- カーネルの変更は不要だった。ESPはプログラム側で組み立てた (raw socket、プロトコル50)。
- 試したのは1回、モバイルデータを止めた状態、1つ目のP-CSCFのみ。データ通信と同時に実際の通信を流す試験は未実施。

### つまずいた点: wwan1にパケットが流れない
- 接続は成功しIPアドレスも付くのに、送受信とも無反応。普通のAPN (rakuten.jp) でも同じだった。
- 原因: モデムの受け渡し形式の初期値がEthernetで、bam-dmuxが使うraw IPと違う。設定は制御口ごとに別で、
  wwan0はDATA5_CNTL (ModemManagerが設定)、wwan1はDATA6_CNTL。DATA5_CNTL側で設定してもwwan1には効かない。
- 対処: rpmsg_ctrlでDATA6_CNTLを開き、WDA Set Data Format (0x0020) でraw IP (TLV 0x11 = 2) にしてから、同じ口でWDSを使う。
  口を閉じると設定は初期値に戻る。
- 副作用: 新しいrpmsgデバイスが現れるとModemManagerがモデムを作り直し、データ通信が切れる。
  試験では ModemManager を SIGSTOP で止めた。実用化にはudevで無視させる設定が必要 (未検証)。

## 案の比較

| | A: Linux側 | B: モデム内蔵 |
|---|---|---|
| モデム設定領域(EFS)への書き込み | 不要 | 約54項目 |
| 音声 | 通常の音声出力とAMRコーデック | q6voiceにVoLTE用の経路を追加 |
| 実績 | Fairphone 6で5事業者 (imsd) | Passport (MSM8974)で1事業者 |
| 他機種への応用 | 見込みあり | 機種とファームウェアごとに調査が必要 |
| スリープ中の着信 | CPUを起こす必要がある。未検証 | モデムが受けるので有利 |
| ライセンス | imsdはGPL-3.0-only | qcom32-volteは非商用限定。コードは流用しない |

## 段階2の結果: 発信は合格 (2026-12-13)、着信も合格 (2026-12-14)

- データ通信とModemManagerを動かしたまま登録できた。wwan0のpingは続いた。
- ModemManagerの作り直しは `78-ims-test.rules` で防げた。ID_MM_PORT_IGNORE だけでは効かず、
  ID_MM_CANDIDATE と ID_MM_PHYSDEV_UID などを空にする必要があった。
- 117: INVITE → 100 → 183 → 200 OK → ACK → 5秒通話 → BYE → 200 OK。
  相手はAMR (8 kHz、mode-set 0,2,4,7) を選択。音声パケット125個を受信 (5秒分に相当)。こちらからは音声を送っていない。
- 111: 183 (100rel) → PRACK → 200 OK、AMR-WB (mode-set 0,1,2) の案内音声を232個受信 → 480 (Q.850 cause 31)。
  折り返しは60秒待っても来なかった。
- 着信: 2026-12-14 01:06ごろ (PCの時計)、別の電話から636へかけてもらい、`call.py --wait 1800` で確認した。1回のみ。kernel 6.16.12-r6039、モバイルデータとModemManagerは動いたまま。
  - INVITE (precondition、100relつき) → 100 → 180 → PRACK → 200 → ACK。5.3秒つながり、636側からBYE、応答200。登録解除も200。
  - 相手側の提示: AMR、AMR-WB、telephone-event。受信した音声は257パケット (種類102)。
  - 636は音を鳴らさず、何も送話していない。画面は消えない設定 (スリープ中は未確認)。相手側から切る場合も未確認。

## 段階3の結果 (2026-12-14): 受話、送話、同時の通話とも合格

- 受話: 01:11ごろ `call.py 117 --sound -12`。時報をスピーカーで12.1秒再生し、持ち主が「聞き取れた、途切れや雑音なし、音量はちょうどいい」と確認。1回のみ。
  kernel 6.16.12-r6039。AMR 418フレーム、欠落0、カード側の途切れ0。元の音声は約-15 dBFS、再生は-12 dB (cheipsystem、RX3 Digital Volume 78)。
- opencore-amr、vo-amrwbenc、alsa-libは端末に最初から入っている。Pythonのctypesで使い、CPUは1コアの2割以下 (自己テスト)。
- マイク: 入力1 (ADC1) だけが声に反応。約-55 dBFS (ADC1 Volume 6)、静かな時は約-82 dBFS (`mics.py`)。
- 送話: 01:26ごろ `call.py --wait 600 --mic 28`。AMR-WB 997フレームを20.3秒で送信、エラーなし。送った大きさは約-40〜-50 dBFSで小さめ。
- 送話2回目: 01:30ごろ `--mic 36`。996フレーム、話し声は約-13〜-19 dBFS、頭打ち1304個。持ち主が「聞こえた、途切れや雑音や音割れなし、音量はだいたいいいが少し大きい」と確認。kernel 6.16.12-r6039。
- 受話口: 01:30〜01:35の間 `call.py 117 --sound -12 --ear --echo` (RX1 Digital Volume 78)。持ち主が「上から聞こえた、音量はちょうどいい、雑音や途切れなし」と確認。その間マイクは-52〜-63 dBFS (周囲の音か受話口の音かは未区別)。
- 同時の通話: 01:36ごろ `call.py --wait 600 --talk`。受話口とマイクを30.4秒同時に使用。AMR-WB、受信の欠落0、途切れ0、送信1495フレーム、頭打ち3個、反響対策は676フレームで動作。
  持ち主が「両方向とも聞こえた、こだまや途切れや雑音なし、音量はちょうどいい」と確認。1回のみ。kernel 6.16.12-r6039。
  反響対策は片側を18 dB下げるだけの簡単なもの。スピーカー通話での反響、同時に話した時の聞こえ方は未確認。
- 未確認: 消音、スピーカー通話、長い通話、相手側からの切断、スリープ中の着信。

## 段階と判定 (段階1は合格、段階2は相手側からの切断だけ未確認)

### 1. 登録だけを試す (最初の関門)
- 使い捨ての試作。カーネルは変えない。UDPのSIPとESPを利用者側プログラムで組み立て、
  raw socketで送る。または、ESP入りカーネルでimsdをarmv7向けに移植して使う。
- 手順: ims接続 → P-CSCF取得 → REGISTER → 401 → USIMでAKA → ESP → REGISTER → 200 OK → 登録解除。
- 合格: 200 OK。不合格(403など): 応答の理由を調べ、User-Agentやヘッダーの差を確かめる。
  それでも拒否されるなら、案Bへ移る前に中止も含めて相談する。
- 再送は控えめにする。失敗時は間隔を空け、1回の試験で3回まで。

### 2. 発信と着信 (音声なし)
- 117へ発信し、応答(200 OK)と切断(BYE)を確認。次に111で折り返し着信を確認。
- 合格: 発信、着信、双方からの切断ができる。

### 3. 音声
- AMR-WB / AMRで送受信し、受話口、スピーカー、マイク、消音を確認。音の試験は毎回、説明してOKを得てから行う。
- 636のコーデック経路(voice.rsのもの)は通常再生と共用。反響の抑制は別途必要。モデム側の処理は使えない。

### 4. Cheipへの組み込み
- 常駐プログラムを作り、modem.rsの発信、着信、切断、DTMFをD-Bus経由でつなぐ。
- imsdの移植かRustでの新規作成かは、段階2の結果で決める。imsdはaarch64、systemd、PipeWire、QRTR前提で、
  636はarmv7、OpenRC、ALSA、SMD接続なので、そのままでは動かない。
- 必要なら共通カーネルにXFRMとESPを追加する (全msm8226機種に影響する共通変更)。

### 5. 実用化
- スリープ中の着信、Wi-Fi切り替え、圏外からの復帰、電池の消費。
- SMS over IMS。imsdの資料にはSMS対応の記載が見当たらず、自作になる見込み。
- 緊急通報(110 / 118 / 119)は対象外。試験発信もしない。使えないことを画面に明記する。

## 守ること
- EFSには書き込まない。rmtfsは読み取り専用のまま使う。
- 加入者番号、電話番号、IPアドレス、SIPの生ログは公開しない。
- SCM service 8 (ヒューズ) は呼ばない。

## 作業量の目安 (見積もりであり、根拠は規模感のみ)
段階1: 1〜3日 / 段階2: 2〜4日 / 段階3: 2〜5日 / 段階4〜5: 数週間

## 出典
- imsd (Catcrafts): https://forgejo.catcrafts.net/Catcrafts/imsd 、写し https://github.com/URunDEAD/imsd
- 作者の報告: https://lemmy.wtf/post/46328227
- qcom32-volte (Passport): https://github.com/Octo-o-o-o/qcom32-volte
- 81voltd: https://gitlab.postmarketos.org/modem/81voltd
- QualcommのIMS解説: https://codeberg.org/flamingradian/imsd
- 楽天で未対応端末をVoLTE化した例 (2020年、MediaTek): https://garumax.com/mediatek-soc-volte-rakuten-mobile-procedure

## 調査に使ったスクリプト
`tools/volte-prototype/` の imsreg.py (段階1の試作)、call.py (段階2、発着信)、78-ims-test.rules、path.py (wwanの疎通確認)、wda.py (受け渡し形式)、ims-probe.sh、pcscf.py、pcscf2.py、uim.sh、at.py。

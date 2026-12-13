# VoLTE試作 (Lumia 636、楽天モバイル)

Linux側でIMSの処理を行う方式の試験用プログラム。**記録と実験用で、製品には入れない。**

- 手順と結果: [docs/volte/VOLTE-REPORT-2026-12-14.md](../../docs/volte/VOLTE-REPORT-2026-12-14.md)
- 計画と方式の比較: [docs/volte/PLAN.md](../../docs/volte/PLAN.md)

緊急通報 (110 / 118 / 119) には対応していない。発信できるのは117と111だけにしてある。
`--raw` を付けると、加入者番号などを含む通信内容が636の `/run/imsreg-raw.log` に残る。公開せず、使い終わったら消す。

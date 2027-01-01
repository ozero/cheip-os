# Kernel for `samsung-gts3lwifi`

The port uses mainline Linux 7.3.1 (`linux-postmarketos-qcom-msm8996`
7.3.1-r33) from
[wh1ter0z3/gts3lwifi-mainline](https://github.com/wh1ter0z3/gts3lwifi-mainline).
That repository carries the board patches (about 260 files: base
`msm8996-mainline`, the `gts3lwifi` and `gts3llte` device trees, the
`ams968hh01` panel, MDP5, touch and S Pen, battery and charger, Wi-Fi and
Bluetooth, GPU, sensors, cameras, suspend). [`build.sh`](../build.sh) copies
the kernel package from that repository over
`device/testing/linux-postmarketos-qcom-msm8996`, so the patches are not
duplicated here.

Patches added in this folder go in `kernel/NNNN-*.patch` (four digits, with a
header that says what the change does and why). Extra kernel options go in
`kernel/config-additions`. No proprietary firmware is kept here.

Pinned: commit 2f7425911323c3261133bed6aeacfe368ff5f83a of that repository, tarball sha512 `681d01850282860f901bfba2469a9dde3e7161fa7ab44264b960a1fa65c61b2f14c0663ba2e9cee763a25b6eb8613c9def390a312d6ac948a2bb78474362786d` (enforced in `build.sh`; it refuses any other checkout). The kernel package (266 patches for the shared msm8996 family) stays in that original repository, checked out at that commit; this folder adds no kernel patches of its own yet.

# Kernel patches for `samsung-starlte`

Numbered patches (`0001-*.patch`, `0002-*.patch`, …) against the mainline
kernel, in the order they must be applied. Each patch carries a header
saying what it does and why (see `docs/PORTING.md`).

Nothing here yet — the port starts from upstream mainline `exynos9810`
support (DTS in `arch/arm64/boot/dts/exynos/`, Linux 6.14+) and adds
drivers `samsung-jflte` never needed: DECON/DSI display, touch, USB, UFS,
I²C. Harvest the stock board data first (see the device README); panel
timings, GPIOs and regulator/I²C addresses come from the stock DTB and
Samsung's `universal9810` kernel source.

A driver that can crash the boot goes in behind a module parameter, off by
default.

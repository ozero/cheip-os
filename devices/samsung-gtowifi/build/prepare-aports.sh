#!/bin/sh
# Prepares a pmaports clone for the gtowifi image build.
#   prepare-aports.sh <pmaports-dir> [<repo-dir>]
#
# postmarketOS archived the first sm-t290 port, so device/archived carries
# device-samsung-gtowifi and linux-samsung-gtowifi with the same names as
# the packages this port puts into device/testing. pmbootstrap refuses a
# package name in two folders of one repository, and nothing in pmaports
# depends on the archived copies, so drop them before anything walks the
# package tree. Everything else in device/archived stays untouched.
set -eu
PMA="$1"
rm -rf "$PMA/device/archived/linux-samsung-gtowifi" \
	"$PMA/device/archived/device-samsung-gtowifi"
echo "prepared: archived sm-t290 packages removed from $PMA/device/archived"

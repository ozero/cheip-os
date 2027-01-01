#!/bin/sh
[ "$1" = post-commit ] && /usr/libexec/s8/s8-fix-helper
exit 0

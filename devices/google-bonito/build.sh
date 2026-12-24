#!/bin/sh
# Called by .github/workflows/port-images.yml before the image is made.
# The Pixel 3a XL was sold with two screens and Nura has one kernel package
# for each. This is the Samsung one (dsi_sofef00_sdc_1080p_cmd); phones with
# the Tianma screen need "tianma".
pmbootstrap config kernel sdc

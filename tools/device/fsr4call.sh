#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
#
# fsr4call.sh <method> [json-args...]: call an FSR4 Injector backend method like the panel does.
m=$1; shift; args=$(IFS=,; echo "$*")
python3 -I ~/fsr4test/cdp.py eval "window.__DECKY_SECRET_INTERNALS_DO_NOT_USE_OR_YOU_WILL_BE_FIRED_deckyLoaderAPIInit.connect(1, \"FSR4 Injector\").call(\"$m\"${args:+, $args}).then(r => JSON.stringify(r), e => \"ERR \" + e)"

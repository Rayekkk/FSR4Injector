#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
#
# A/B/C session scenarios for Spider-Man Remastered with the plugin enabled.
G="$HOME/.local/share/Steam/steamapps/common/Marvel's Spider-Man Remastered"
PLUGIN="WINEDLLOVERRIDES=amdxc64=n,b ~/.dlo/run %command%"
cdp() { python3 -I ~/fsr4test/cdp.py eval "$1"; }
set_opts() { cdp "SteamClient.Apps.SetAppLaunchOptions(1817070, $(python3 -c 'import json,sys;print(json.dumps(sys.argv[1]))' "$1")), 'set'" >/dev/null; }
toasts() {  # Steam's own list: a toast is on the screen for 5 s only; $1 = the session's start, epoch seconds
  t=$(cdp "(NotificationStore.m_rgNotificationTray || []).flatMap(g => g.notifications).filter(n => n.rtCreated >= $1 * 1000 && n.data?.title === 'FSR4 not active').map(n => String(n.data.body)).join(' ')")
  echo "  toast: ${t:-none}" | cut -c1-220
}
# What the game had before, as JSON; given back at the end, also after Ctrl+C.
before=$(cdp "new Promise(r => { const g = SteamClient.Apps.RegisterForAppDetails(1817070, d => { setTimeout(() => g?.unregister?.(), 0); r(d?.strLaunchOptions ?? null); }); })")
[[ $before == \"* ]] || { echo "could not read the game's launch options: $before"; exit 1; }
restore() { cdp "SteamClient.Apps.SetAppLaunchOptions(1817070, $before), 'set'" >/dev/null; }
trap restore EXIT
scenario() {
  label=$1 opts=$2
  echo "== $label: $opts"
  set_opts "$opts"
  since=$(date '+%Y-%m-%d %H:%M:%S') epoch=$(date +%s)
  ~/fsr4test/play.sh "$label" 1817070 Spider-Man.exe 70 >/dev/null
  toasts "$epoch"
  journalctl -u plugin_loader --since "$since" --no-pager | grep -a "FSR4 not active for" | sed 's/.*FSR4 not active/  log: FSR4 not active/' | cut -c1-260
  python3 -c 'import json,sys; s=json.load(open(sys.argv[1])); print("  status:", s["started"], "active=", s["active"], "family=", s["family"])' "$G/fsr4injector.status.json" 2>/dev/null
}
scenario A_normal "$PLUGIN"
# shellcheck disable=SC2088  # deliberate: the text goes to Steam, whose shell expands the ~
scenario B_token_removed "~/.dlo/run %command%"
scenario C_dll_rejects "FSR4I_FAMILY=1 FSR4I_REV=1 $PLUGIN"
~/fsr4test/fsr4call.sh get_state | python3 -c 'import json,sys; s=json.loads(json.loads(sys.stdin.read()))["state"]; g=[g for g in s["games"] if g["appid"]==1817070][0]; print("panel view:", g["enabled"], g["verdict"], g["reason"])'

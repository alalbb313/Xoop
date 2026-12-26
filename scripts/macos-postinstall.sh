#!/bin/sh
# Only open the installed copy on the running system's desktop.
case "${3:-}" in
    /|/System/Volumes/Data) ;;
    *) exit 0 ;;
esac
app=/Applications/Xoop.app
[ -x "$app/Contents/MacOS/Xoop" ] || exit 0

console=$(/usr/bin/stat -f '%u:%Su' /dev/console) || exit 0
case "${console#*:}" in
    ''|root|loginwindow|_mbsetupuser) exit 0 ;;
esac
user_id=${console%%:*}
[ "$user_id" -gt 0 ] || exit 0
/bin/launchctl print "gui/$user_id" >/dev/null 2>&1 || exit 0

# asuser selects the GUI session. Drop Installer's root privileges separately.
/bin/launchctl asuser "$user_id" /usr/bin/sudo -n -H -u "#$user_id" \
    /usr/bin/open "$app" || echo "Xoop was installed but could not be opened." >&2
exit 0

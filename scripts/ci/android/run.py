#!/usr/bin/env python3
"""First look: what does this emulator offer?"""
import subprocess, sys
from pathlib import Path
out = Path(sys.argv[2]); out.mkdir(exist_ok=True)
def sh(*a, **k):
    r = subprocess.run(["adb", "shell", *a], capture_output=True, text=True, timeout=120, **k)
    print("$", *a); print(r.stdout[-6000:], r.stderr[-2000:], flush=True); return r.stdout
def shot(n):
    (out / f"{n}.png").write_bytes(subprocess.run(["adb", "exec-out", "screencap", "-p"], capture_output=True).stdout)
import time
sh("getprop", "ro.build.fingerprint"); sh("getprop", "persist.sys.locale"); sh("dumpsys", "webviewupdate"); sh("ip", "addr"); sh("wm", "size"); sh("wm", "density")
sh("pm", "list", "packages"); sh("dumpsys print"); sh("settings get secure disabled_print_services")
print(subprocess.run(["adb", "root"], capture_output=True, text=True)); time.sleep(3)
subprocess.run(["adb", "wait-for-device"])
sh("setprop persist.sys.locale zh-TW; setprop sys.boot_completed 0; stop; sleep 1; start")
for i in range(90):
    time.sleep(1)
    if subprocess.run(["adb", "shell", "getprop", "sys.boot_completed"], capture_output=True, text=True).stdout.strip() == "1": break
print("restarted after", i); time.sleep(5); shot("home")
for a in ("app", "tester"):
    print(subprocess.run(["adb", "install", "-r", f"{sys.argv[1]}/{a}.apk"], capture_output=True, text=True))
sh("am start -W -n tw.swiftprint.app/.MainActivity"); shot("start-0"); time.sleep(2); shot("start-2"); time.sleep(6); shot("start-8")
sh("cat /proc/net/unix | grep devtools"); sh("dumpsys activity tw.swiftprint.app | grep -A40 'View Hierarchy'")
sh("uiautomator dump /sdcard/ui.xml"); sh("cat /sdcard/ui.xml")
sh("dumpsys input_method | head -60"); sh("dumpsys print"); sh("dumpsys meminfo tw.swiftprint.app")
(out / "logcat.txt").write_text(subprocess.run(["adb", "logcat", "-d"], capture_output=True, text=True, errors="replace").stdout)

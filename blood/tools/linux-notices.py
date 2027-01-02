# The notification service of a trial's session bus: writes each notification as a line of JSON, and clicks it once the file
# <log>.click exists. Usage: linux-notices.py <log>
import json, os, sys
from gi.repository import Gio, GLib

NODE = Gio.DBusNodeInfo.new_for_xml("""<node><interface name="org.freedesktop.Notifications">
<method name="Notify"><arg type="s" direction="in"/><arg type="u" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/>
<arg type="as" direction="in"/><arg type="a{sv}" direction="in"/><arg type="i" direction="in"/><arg type="u" direction="out"/></method>
<method name="CloseNotification"><arg type="u" direction="in"/></method>
<method name="GetCapabilities"><arg type="as" direction="out"/></method>
<method name="GetServerInformation"><arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/></method>
<signal name="ActionInvoked"><arg type="u"/><arg type="s"/></signal><signal name="NotificationClosed"><arg type="u"/><arg type="u"/></signal>
</interface></node>""")
log, last = sys.argv[1], [0]

def call(bus, sender, path, interface, method, args, answer):
    if method == "Notify":
        name, replaces, icon, summary, body, actions, hints, timeout = args.unpack()
        last[0] = replaces or last[0] + 1
        with open(log, "a") as f: f.write(json.dumps({"id": last[0], "app": name, "summary": summary, "body": body, "actions": actions, "hints": sorted(hints)}) + "\n")
        answer.return_value(GLib.Variant("(u)", (last[0],)))
    elif method == "GetCapabilities": answer.return_value(GLib.Variant("(as)", (["body", "actions"],)))
    elif method == "GetServerInformation": answer.return_value(GLib.Variant("(ssss)", ("trial", "trial", "1", "1.2")))
    else: answer.return_value(None)

def click():
    if os.path.exists(log + ".click"):
        os.remove(log + ".click")
        bus.emit_signal(None, "/org/freedesktop/Notifications", "org.freedesktop.Notifications", "ActionInvoked", GLib.Variant("(us)", (last[0], "default")))
    return True

bus = Gio.bus_get_sync(Gio.BusType.SESSION)
bus.register_object("/org/freedesktop/Notifications", NODE.interfaces[0], call, None, None)
Gio.bus_own_name_on_connection(bus, "org.freedesktop.Notifications", 0, None, None)
GLib.timeout_add(200, click)
GLib.MainLoop().run()

"""Drives the reference discovery client the way a headless native host does, inside a fixture.

Run with `python -I -B` from the private fixture root. Reads the action, RPC input, config directory and attested
daemon port on stdin. The audit hook limits connections and file accesses before they happen and reports allowed accesses
with the discovery results.
The token arrives on stdin and is never printed.
"""

# Load the reference client's standard-library dependencies before fencing its file reads.
import encodings.idna
import hashlib
import importlib.util
import json
import os
import sys
import urllib.request

source = os.path.join(os.path.dirname(os.path.realpath(__file__)), "vendor", "opencode_service.py")
spec = importlib.util.spec_from_file_location("opencode_service", source)
import_files = {os.path.normcase(file) for file in (spec.origin, spec.cached)}

accesses = []
# Audit events whose string arguments are paths. Metadata reads (os.stat, os.path.exists) raise no audit event:
# the fixture environment keeps the home, profile and XDG folders those would resolve inside the fixture.
PATH_EVENTS = {"open": "open", "os.listdir": "list", "os.scandir": "list"}
WRITE_EVENTS = ("os.mkdir", "os.rmdir", "os.remove", "os.rename", "os.replace", "os.chmod", "os.chown", "os.utime",
                "os.truncate", "os.link", "os.symlink", "os.chdir", "os.chflags", "os.lchflags", "os.removexattr", "os.setxattr")
TWO_PATH_EVENTS = ("os.rename", "os.replace", "os.link", "os.symlink")
RESOLVE_EVENTS = ("socket.getaddrinfo", "socket.gethostbyname", "socket.gethostbyaddr", "socket.getnameinfo")
# Block alternate process, network and filesystem entry points used outside the reference client.
FORBIDDEN_PREFIXES = ("subprocess.", "os.system", "os.exec", "os.posix_spawn", "os.spawn", "os.startfile", "os.fork",
                      "_winapi.CreateProcess", "ctypes.", "socket.bind", "socket.sendto", "socket.sendmsg", "shutil.", "winreg.")


def audit_path(event, kind, arg):
    # The open audit event omits dir_fd, so only absolute paths can be checked.
    if not isinstance(arg, (str, bytes)) or not os.path.isabs(arg):
        raise RuntimeError(f"Fixture refused {kind} without an absolute path: {event}")
    path = os.path.realpath(os.fsdecode(arg))
    resolved = os.path.normcase(path)
    if resolved == root or resolved.startswith(root + os.sep):
        accesses.append({"kind": kind, "event": event, "path": path})
    elif kind != "open" or resolved not in import_files:
        raise RuntimeError(f"Fixture refused {kind} outside its private root: {event}")


def audit(event, args):
    if event.startswith(FORBIDDEN_PREFIXES):
        raise RuntimeError(f"Fixture refused operation: {event}")
    if event in PATH_EVENTS:
        # open() passes its mode; os.open passes None and its flags.
        writing = event == "open" and (any(flag in str(args[1]) for flag in "wax+") if args[1] is not None
                                        else bool(args[2] & (os.O_WRONLY | os.O_RDWR | os.O_CREAT | os.O_APPEND | os.O_TRUNC)))
        audit_path(event, "write" if writing else PATH_EVENTS[event], args[0])
    elif event in WRITE_EVENTS:
        for arg in args[:2 if event in TWO_PATH_EVENTS else 1]:
            audit_path(event, "write", arg)
    if event == "socket.connect":
        address = args[1]
        if address != daemon_address:
            raise RuntimeError("Fixture refused connection outside its private daemon")
        accesses.append({"kind": "connect", "address": "%s:%s" % address})
    elif event in RESOLVE_EVENTS:
        address = args[0][0] if event == "socket.getnameinfo" else args[0]
        if address != daemon_address[0]:
            raise RuntimeError("Fixture refused resolution outside loopback")
        accesses.append({"kind": "resolve", "address": address})


request = json.load(sys.stdin)
root = os.path.normcase(os.path.realpath(os.getcwd()))
daemon_address = ("127.0.0.1", request["daemon_port"])
sys.addaudithook(audit)
opencode_service = importlib.util.module_from_spec(spec)
spec.loader.exec_module(opencode_service)

services = [service.url for service in opencode_service.discover()]
if request["action"] == "advertise":
    results = opencode_service.advertise_all(request["rpc_id"], request["offer"], config_dir_setting=request["config_dir"])
else:
    offer = request["offer"]
    results = opencode_service.withdraw_all(request["rpc_id"], offer["offer_key"], offer["token"], config_dir_setting=request["config_dir"])
print(json.dumps({
    "services": services,
    "results": results,
    "candidates": opencode_service.location_candidates(request["config_dir"]),
    "accesses": accesses,
}))

"""Drives the reference discovery client the way a headless native host does, inside a fixture.

Run with `python -I -B` from the private fixture root. Reads the action, RPC input, config directory and attested
daemon port on stdin. The audit hook limits connections and writes before they happen and reports allowed accesses
with the discovery results.
The token arrives on stdin and is never printed.
"""

import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
VENDOR = os.path.join(HERE, "vendor")
sys.path.insert(0, VENDOR)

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


def strings(args):
    return [os.fsdecode(arg) for arg in args if isinstance(arg, (str, bytes))]


def audit_write(event, args):
    for arg in args[:2 if event in TWO_PATH_EVENTS else 1]:
        # The open audit event omits dir_fd, so only absolute write paths can be checked.
        if not isinstance(arg, (str, bytes)) or not os.path.isabs(arg):
            raise RuntimeError(f"Fixture refused write without an absolute path: {event}")
        path = os.fsdecode(arg)
        resolved = os.path.normcase(os.path.realpath(path))
        if resolved != root and not resolved.startswith(root + os.sep):
            raise RuntimeError(f"Fixture refused write outside its private root: {event}")
        accesses.append({"kind": "write", "event": event, "path": path})


def audit(event, args):
    if event.startswith(FORBIDDEN_PREFIXES):
        raise RuntimeError(f"Fixture refused operation: {event}")
    if event in PATH_EVENTS:
        # open() passes its mode; os.open passes None and its flags.
        writing = event == "open" and (any(flag in str(args[1]) for flag in "wax+") if args[1] is not None
                                        else bool(args[2] & (os.O_WRONLY | os.O_RDWR | os.O_CREAT | os.O_APPEND | os.O_TRUNC)))
        if writing:
            audit_write(event, args)
        else:
            for path in strings(args[:1]):
                accesses.append({"kind": PATH_EVENTS[event], "event": event, "path": path})
    elif event in WRITE_EVENTS:
        audit_write(event, args)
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
import opencode_service  # noqa: E402  imported under the hook, so its own reads are recorded too

prefixes = tuple(os.path.normcase(os.path.realpath(prefix)) for prefix in {sys.base_prefix, sys.prefix, sys.exec_prefix, HERE})


# Reads of the Python installation and of this script folder are expected; writes are reported wherever they land.
def outside_python(access):
    if access["kind"] not in ("open", "list"):
        return True
    path = os.path.normcase(os.path.realpath(access["path"]))
    return not any(path == prefix or path.startswith(prefix + os.sep) for prefix in prefixes)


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
    "accesses": [access for access in accesses if outside_python(access)],
}))

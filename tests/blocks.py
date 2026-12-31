"""usage: blocks.py <v2rayr.exe> <folder with the cores> - does a test of a server work when Windows reserves blocks of ports?"""
import os, subprocess, sys, tempfile

v2rayr, cores = map(os.path.abspath, sys.argv[1:])
folder = tempfile.mkdtemp()
env = {**os.environ, "V2RAYR_CONFIG_DIR": folder}


def run(*args):
    done = subprocess.run([v2rayr, *args], env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, errors="replace")
    return " | ".join((done.stdout + done.stderr).split("\n")).strip(" |")


def netsh(*args):
    done = subprocess.run(["netsh", "int", "ipv4", *args], capture_output=True, text=True, errors="replace")
    return " ".join((done.stdout + done.stderr).split())


def test():
    for _ in range(3):
        print("     test:", run("speed", "ping", "closed", "--real")[:230])


run("config", "set", "general.notifications", "false")
run("config", "set", "core.xray_path", os.path.join(cores, "xray.exe"))
# Nothing listens there, so a test that really happens says that there is no answer
run("import", "vless://b831381d-6324-4d53-ad4f-8cda48b30811@127.0.0.1:1#closed")
print("nothing reserved by me, Windows has:", netsh("show", "excludedportrange", "protocol=udp"))
test()
for first, count in [(49152, 16384), (12000, 7000), (12000, 8000)]:
    block = ["excludedportrange", "protocol=udp", f"startport={first}", f"numberofports={count}"]
    print(f"UDP {first} to {first + count - 1} reserved:", netsh("add", *block))
    test()
    print("   ", netsh("delete", *block))

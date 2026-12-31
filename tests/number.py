"""usage: number.py <v2rayr> <folder with the cores> - does v2rayr end a foreign core that got the number of its own?"""
import json, os, re, subprocess, sys, tempfile, time

v2rayr, cores = map(os.path.abspath, sys.argv[1:])
windows = os.name == "nt"
xray = os.path.join(cores, "xray.exe" if windows else "xray")
folder = tempfile.mkdtemp()
env = {**os.environ, "V2RAYR_CONFIG_DIR": folder}
quiet = {"stdin": subprocess.DEVNULL, "stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL}


def run(*args):
    done = subprocess.run([v2rayr, *args], env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, errors="replace")
    return (done.stdout + done.stderr).strip()


def number(name):
    return int(re.match(r"\w+:(\d+):", open(os.path.join(folder, name)).read())[1])


def end(pid):
    subprocess.run(["taskkill", "/F", "/PID", str(pid)] if windows else ["kill", "-9", str(pid)], **quiet)


run("config", "set", "general.notifications", "false")
run("config", "set", "core.xray_path", xray)
run("import", "vless://b831381d-6324-4d53-ad4f-8cda48b30811@127.0.0.1:1#dead")
print("connect:", run("connect", "dead").replace("\n", " | "))
core, monitor = number("xray.pid"), number("monitor.pid")


def state():
    status = json.loads(run("status", "--output", "json"))
    return f"connected {status.get('connected')}, pid {status.get('pid')}"


if windows:
    def clock(minutes):
        change = f"Set-Date (Get-Date).AddMinutes({minutes}) | Out-Null"
        done = subprocess.run(["powershell", "-NoProfile", "-Command", change], capture_output=True, text=True)
        print(f"clock {minutes:+} minutes, now {time.strftime('%H:%M:%S')} {done.stderr.strip()[:200]}")

    print("own core", core, "normal clock:", state())
    clock(10)
    print("    ", state())
    clock(-20)
    print("    ", state())
    clock(10)
    print("    ", state())
end(monitor)
end(core)
print(f"v2rayr's own core had the number {core}, it crashed")

idle = os.path.join(folder, "idle.json")
json.dump({"inbounds": [], "outbounds": [{"protocol": "freedom"}]}, open(idle, "w"))
starts, stranger = 0, None
while starts < 5000 and not (stranger and stranger.pid == core):
    if stranger:
        stranger.kill()
        stranger.wait()
        stranger = None
    if not windows:
        open("/proc/sys/kernel/ns_last_pid", "w").write(str(core - 1))
    stranger = subprocess.Popen([xray, "run", "-c", idle], **quiet)
    starts += 1
if stranger.pid != core:
    sys.exit(f"The number did not come back after {starts} starts")
print(f"a foreign core has that number now, it was started program number {starts} after the crash")
time.sleep(2.5)
print("status:", state())
print("disconnect:", run("disconnect").replace("\n", " | "))
time.sleep(1)
print("THE FOREIGN CORE", "still runs" if stranger.poll() is None else "WAS ENDED BY V2RAYR")
stranger.kill()

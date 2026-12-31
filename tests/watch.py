"""Only for the experiment: how many ports of this computer are used up while the tests run."""
import collections, socket, subprocess, sys, time

while True:
    out = subprocess.run(["netstat", "-an", "-p", "tcp"], capture_output=True, text=True).stdout
    lines = [l.split() for l in out.splitlines() if l.strip().startswith("TCP")]
    count = collections.Counter(l[3] for l in lines)
    used = {l[1].rsplit(":", 1)[1] for l in lines}
    dynamic = sum(1 for port in used if int(port) >= 49152)
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    print(time.strftime("%H:%M:%S", time.gmtime()), f"next port {port}, {dynamic} of 16384 used,", dict(count), flush=True)
    time.sleep(4)

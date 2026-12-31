"""Only for the experiment: how Windows hands out ports and process numbers."""
import collections, socket, subprocess, sys, time

server = socket.create_server(("127.0.0.1", 0), backlog=512)


def bound():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        s.listen(1)
        return s.getsockname()[1]


def connected():
    with socket.create_connection(server.getsockname()) as s:
        server.accept()[0].close()
        return s.getsockname()[1]


print("ports for listeners:  ", [bound() for _ in range(16)])
print("ports for connections:", [connected() for _ in range(16)])
print("in turn:              ", [(bound(), connected()) for _ in range(8)])
gaps, last = collections.Counter(), {}
for i in range(20000):
    port = bound() if i % 8 else connected()
    if port in last:
        gap = i - last[port]
        limits = [1, 10, 100, 1000, 10000]
        gaps[next((f"up to {n}" for n in limits if gap <= n), "more")] += 1
    last[port] = i
print(f"a port came again after so many others: {dict(gaps)}, {len(last)} different ports")
own = tries = 0
end = time.time() + 15
while time.time() < end:
    port = bound()
    for _ in range(4):
        with socket.socket() as s:
            s.settimeout(0.02)
            tries += 1
            try:
                s.connect(("127.0.0.1", port))
                own += s.getsockname() == s.getpeername()
            except OSError:
                pass
print(f"connections that reached themselves: {own} of {tries}", flush=True)

# Programs that have ended, each with a child that lives on. Then others get their numbers
START = (
    "import os, subprocess, sys; c = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(400)'],"
    "creationflags=0x08000200, stdin=-3, stdout=-3, stderr=-3); print(os.getpid(), c.pid)"
)
children = {}
for _ in range(40):
    words = subprocess.run([sys.executable, "-c", START], capture_output=True, text=True).stdout.split()
    children[int(words[0])] = int(words[1])


def alive(pid):
    command = ["tasklist", "/NH", "/FO", "CSV", "/FI", f"PID eq {pid}"]
    return f'"{pid}"' in subprocess.run(command, capture_output=True, text=True).stdout


seen, started, end = 0, 0, time.time() + 60
while time.time() < end and seen < 3:
    program = subprocess.Popen(["cmd", "/c", "pause"], stdin=subprocess.PIPE, stdout=-3)
    started += 1
    if program.pid in children:
        seen += 1
        child = children.pop(program.pid)
        before = alive(child)
        command = ["taskkill", "/F", "/T", "/PID", str(program.pid)]
        said = subprocess.run(command, capture_output=True, text=True)
        time.sleep(1)
        print(f"number {program.pid} came again after {started} programs. A stranger's child {child}:",
              f"alive before {before}, after taskkill /T {alive(child)}. It said {said.stdout + said.stderr!r}")
    program.kill()
    program.wait()
print(f"{started} programs started, {seen} got the number of an ended one", flush=True)

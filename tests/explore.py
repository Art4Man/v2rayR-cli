"""Only for the experiment: when does Windows run out of ports, and what happens then?"""
import collections, socket, subprocess, threading, time


def show(*command):
    print("$", " ".join(command))
    print(subprocess.run(command, capture_output=True, text=True).stdout.strip(), flush=True)


show("netsh", "int", "ipv4", "show", "dynamicport", "tcp")
show("netsh", "int", "ipv4", "show", "excludedportrange", "protocol=tcp")
show("netsh", "int", "ipv4", "show", "excludedportrange", "protocol=udp")

server = socket.create_server(("127.0.0.1", 20001), backlog=8192)
kept = []


def serve():
    while True:
        client = server.accept()[0]
        kept.append(client)


threading.Thread(target=serve, daemon=True).start()


def bound():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def go_to(port):
    """Moves the system's counter on until it is shortly before this port."""
    n = 0
    while not port - 12 <= bound() < port:
        n += 1
        if n > 40000:
            return f"never reached {port}"
    return f"{n} ports later"


def connect(count, keep=None):
    errors, ports = collections.Counter(), []
    for _ in range(count):
        s = socket.socket()
        try:
            s.connect(("127.0.0.1", 20001))
            ports.append(s.getsockname()[1])
        except OSError as e:
            errors[e.winerror] += 1
        if keep is None:
            s.close()
        else:
            keep.append(s)
    return dict(errors), ports


def states():
    out = subprocess.run(["netstat", "-an", "-p", "tcp"], capture_output=True, text=True).stdout
    return dict(collections.Counter(l.split()[3] for l in out.splitlines() if l.strip().startswith("TCP")))


print("\n1. A block of listeners on 127.0.0.1, then connections when the counter comes there again")
listeners = []
for _ in range(200):
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    s.listen(1)
    listeners.append(s)
first = listeners[0].getsockname()[1]
print("listeners on", first, "to", listeners[-1].getsockname()[1], "|", go_to(first))
errors, ports = connect(260)
print("errors:", errors, "| ports", ports[:14], "...", ports[-3:], flush=True)
for s in listeners:
    s.close()

print("\n2. The same with a block of open connections")
open_ones = []
errors, ports = connect(200, open_ones)
first = ports[0]
print("connections from", first, "to", ports[-1], "|", go_to(first))
errors, ports = connect(260)
print("errors:", errors, "| ports", ports[:14], "...", ports[-3:], flush=True)

print("\n3. The same with a block of connections closed a moment ago (TIME_WAIT)")
errors, ports = connect(200)
first = ports[0]
print("connections from", first, "to", ports[-1], "|", go_to(first), "|", states())
errors, ports = connect(260)
print("errors:", errors, "| ports", ports[:14], "...", ports[-3:], flush=True)

print("\n4. As many connections as possible, one after the other")
start, total = time.time(), collections.Counter()
for round in range(60):
    errors, ports = connect(1000)
    total.update(errors)
    if errors or round % 4 == 0:
        print(f"{time.time() - start:5.1f} s, {round * 1000 + 1000} connections, errors {errors}, last port {ports[-1:]}, {states()}", flush=True)
    if time.time() - start > 60 or sum(total.values()) > 3000:
        break
for _ in range(16):
    time.sleep(10)
    errors, ports = connect(200)
    print(f"{time.time() - start:5.1f} s, 200 connections, errors {errors}, {states()}", flush=True)

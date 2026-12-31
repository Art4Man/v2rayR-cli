"""Only for the experiment: does Windows count its ports up for all programs together?"""
import multiprocessing, socket, subprocess, sys, time


def take(number, start, out):
    found = []
    while time.time() < start:
        pass
    for _ in range(4000):
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            found.append((time.perf_counter_ns(), s.getsockname()[1]))
    out.put((number, found))


def main():
    out = multiprocessing.Queue()
    start = time.time() + 2
    workers = [multiprocessing.Process(target=take, args=(n, start, out)) for n in range(4)]
    for w in workers: w.start()
    results = dict(out.get() for _ in workers)
    for w in workers: w.join()
    for n in sorted(results): print("program", n, "got", [p for _, p in results[n][1000:1024]])
    everything = sorted((at, port, n) for n, found in results.items() for at, port in found)
    print("all in the order of time:", [(n, p) for _, p, n in everything[6000:6040]])
    last, soon, near = {}, 0, []
    for i, (at, port, n) in enumerate(everything):
        if port in last and last[port][2] != n:
            gap = (at - last[port][0]) / 1e6
            if gap < 300: soon += 1; near.append(gap)
        last[port] = (at, i, n)
    near.sort()
    print(f"{len(everything)} ports, {soon} times a program got a port that another one had less than 300 ms before",
          f"(half of them after {near[len(near) // 2]:.1f} ms)" if near else "")
    # UDP ports in use, and whether they stand in a row
    lines = subprocess.run(["netstat", "-ano", "-p", "udp"], capture_output=True, text=True).stdout.splitlines()
    used = sorted({int(l.split()[1].rsplit(":", 1)[1]) for l in lines if l.strip().startswith("UDP")})
    print("UDP ports in use:", used)


if __name__ == "__main__":
    main()

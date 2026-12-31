"""usage: blocks.py <v2rayr.exe> <folder with the cores> - does the test of a server work when Windows reserves blocks of ports?"""
import ctypes, os, socket, struct, subprocess, sys, tempfile

v2rayr, cores = map(os.path.abspath, sys.argv[1:])
folder = tempfile.mkdtemp()
env = {**os.environ, "V2RAYR_CONFIG_DIR": folder}
winsock = ctypes.WinDLL("ws2_32")
held = []


def run(*args):
    done = subprocess.run([v2rayr, *args], env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, errors="replace")
    return (done.stdout + done.stderr).strip()


def reserve(first, count):
    """Like WSL and Docker: SIO_ACQUIRE_PORT_RESERVATION. It ends together with the socket."""
    owner = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    wanted = struct.pack("!H", first) + struct.pack("<H", count)
    answer, size = ctypes.create_string_buffer(16), ctypes.c_uint32()
    failed = winsock.WSAIoctl(ctypes.c_size_t(owner.fileno()), ctypes.c_uint32(0x98000064), wanted, 4, answer, 16, ctypes.byref(size), None, None)
    if failed:
        return winsock.WSAGetLastError()
    held.append(owner)
    return 0


def try_port(port):
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        try:
            s.bind(("127.0.0.1", port))
            return "free"
        except OSError as e:
            return f"refused with {e.winerror}"


def next_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def test():
    for _ in range(3):
        print("      test:", run("speed", "ping", "closed", "--real").split("\n")[-1])


run("config", "set", "general.notifications", "false")
run("config", "set", "core.xray_path", os.path.join(cores, "xray.exe"))
# Nothing listens there, so a test that really happens says "failed": there is no answer
run("import", "vless://b831381d-6324-4d53-ad4f-8cda48b30811@127.0.0.1:1#closed")
print("nothing reserved, next port", next_port())
test()
first = next_port() + 2
errors = [reserve(first + i * 100, 100) for i in range(8)]
print(f"8 blocks of 100 UDP ports reserved from {first} on, results {errors}. Port {first + 5}: {try_port(first + 5)}, next port {next_port()}")
test()
errors = [reserve(port, 100) for port in range(12000, 19000, 100)]
print(f"also 12000 to 18999, {errors.count(0)} of 70 blocks worked. Port 12005: {try_port(12005)}, 19500: {try_port(19500)}")
test()
errors = [reserve(port, 100) for port in range(19000, 20000, 100)]
print(f"also 19000 to 19999, {errors.count(0)} of 10 blocks worked. Port 19500: {try_port(19500)}")
test()

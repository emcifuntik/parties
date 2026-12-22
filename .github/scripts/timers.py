"""How late macOS wakes a thread that sleeps, by what the thread asked for."""
import ctypes, os, select, sys, threading, time

libc = ctypes.CDLL(None, use_errno=True)


def nap(ms):
    libc.usleep(int(ms * 1000))


def queue_nap(ms, queue=select.kqueue()):
    queue.control(None, 1, ms / 1000)


def late(sleep):
    out = []
    for ms in (2, 16, 33):
        over = []
        for _ in range(60):
            at = time.perf_counter()
            sleep(ms)
            over.append((time.perf_counter() - at) * 1000 - ms)
        over.sort()
        out.append(f"{ms} ms: +{over[30]:.1f}/{over[57]:.1f}/{over[-1]:.1f}")
    return ", ".join(out)


def nothing():
    return 0


def quality(value):
    return lambda: libc.pthread_set_qos_class_self_np(value, 0)


def highest():
    class Param(ctypes.Structure):
        _fields_ = [("priority", ctypes.c_int), ("opaque", ctypes.c_char * 4)]

    libc.pthread_self.restype = ctypes.c_void_p
    param = Param(libc.sched_get_priority_max(1))
    return libc.pthread_setschedparam(ctypes.c_void_p(libc.pthread_self()), 1, ctypes.byref(param))


def policy(flavor, *values):
    def ask():
        libc.mach_thread_self.restype = ctypes.c_uint
        words = (ctypes.c_int * len(values))(*values)
        return libc.thread_policy_set(libc.mach_thread_self(), flavor, words, len(values))

    return ask


def activity():
    ctypes.CDLL("/System/Library/Frameworks/Foundation.framework/Foundation")
    objc = ctypes.CDLL("/usr/lib/libobjc.dylib")
    objc.objc_getClass.restype = objc.sel_registerName.restype = ctypes.c_void_p
    send = lambda *types: ctypes.CFUNCTYPE(ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p, *types)(
        ("objc_msgSend", objc))
    sel = lambda name: ctypes.c_void_p(objc.sel_registerName(name))
    cls = lambda name: ctypes.c_void_p(objc.objc_getClass(name))
    info = send()(cls(b"NSProcessInfo"), sel(b"processInfo"))
    text = send(ctypes.c_char_p)(cls(b"NSString"), sel(b"stringWithUTF8String:"), b"a call")
    options = 0xFF00000000 | 0x00FFFFFF
    token = send(ctypes.c_uint64, ctypes.c_void_p)(
        info, sel(b"beginActivityWithOptions:reason:"), options, text)
    send()(token, sel(b"retain"))
    return 0


def measure(name, ask):
    def run():
        answer = ask()
        print(f"::notice title={sys.argv[1]} {name}::answer {answer}; sleep {late(nap)}; "
              f"queue {late(queue_nap)}", flush=True)

    thread = threading.Thread(target=run)
    thread.start()
    thread.join()


libc.qos_class_self.restype = ctypes.c_uint
print(f"::notice title={sys.argv[1]} start::class {libc.qos_class_self():#x}, "
      f"nice {os.getpriority(os.PRIO_PROCESS, 0)}")
cases = [
    ("default", nothing),
    ("highest priority", highest),
    ("user interactive", quality(0x21)),
    ("latency tier 0", policy(7, 0x00FF0001)),
    ("time constraint", policy(2, 240_000, 60_000, 120_000, 1)),
    ("activity", activity),
]
if sys.argv[1] == "off":
    cases = cases[:2]
for case in cases:
    measure(*case)

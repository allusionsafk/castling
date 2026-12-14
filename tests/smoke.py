"""Starts the real exe on an invisible desktop, waits for its window, closes it, and checks it left cleanly.

Usage: python tests/smoke.py path/to/Castling.exe
"""
import ctypes
import os
import sys
import tempfile
import time
from ctypes import wintypes as w
from pathlib import Path

user, kernel = ctypes.WinDLL("user32", use_last_error=True), ctypes.WinDLL("kernel32", use_last_error=True)
user.CreateDesktopW.restype = w.HANDLE
user.CreateDesktopW.argtypes = [w.LPCWSTR, w.LPCWSTR, w.LPVOID, w.DWORD, w.DWORD, w.LPVOID]


class Startup(ctypes.Structure):
    _fields_ = [("cb", w.DWORD), ("reserved", w.LPWSTR), ("desktop", w.LPWSTR), ("title", w.LPWSTR)] + [
        (n, w.DWORD) for n in ("x", "y", "cx", "cy", "chars_x", "chars_y", "fill", "flags")
    ] + [("show", w.WORD), ("reserved2", w.WORD), ("reserved3", w.LPVOID), ("stdin", w.HANDLE), ("stdout", w.HANDLE), ("stderr", w.HANDLE)]


class Process(ctypes.Structure):
    _fields_ = [("process", w.HANDLE), ("thread", w.HANDLE), ("pid", w.DWORD), ("tid", w.DWORD)]


Callback = ctypes.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)


def windows(desktop):
    found = []

    def each(hwnd, _):
        text = ctypes.create_unicode_buffer(256)
        user.GetWindowTextW(hwnd, text, 256)
        if user.IsWindowVisible(hwnd) and text.value:
            found.append((hwnd, text.value))
        return True

    user.EnumDesktopWindows(w.HANDLE(desktop), Callback(each), 0)
    return found


exe = str(Path(sys.argv[1]).resolve())
os.environ["CASTLING_STATE"] = tempfile.mkdtemp(prefix="castling-smoke-")
name = f"castling-smoke-{os.getpid()}"
desktop = user.CreateDesktopW(name, None, None, 0, 0x10000000, None)
assert desktop, ctypes.WinError(ctypes.get_last_error())
start, process = Startup(cb=ctypes.sizeof(Startup), desktop=name), Process()
assert kernel.CreateProcessW(exe, None, None, None, False, 0, None, None, ctypes.byref(start), ctypes.byref(process)), ctypes.WinError(ctypes.get_last_error())
handle, code = w.HANDLE(process.process), w.DWORD()
try:
    deadline = time.time() + 20
    while not (seen := [x for x in windows(desktop) if "Castling" in x[1]]):
        kernel.GetExitCodeProcess(handle, ctypes.byref(code))
        assert code.value == 259, f"exited early with {code.value:#x}"
        assert time.time() < deadline, "no window after 20 seconds"
        time.sleep(0.1)
    time.sleep(4)  # Long enough to draw, look for a phone, and settle.
    kernel.GetExitCodeProcess(handle, ctypes.byref(code))
    assert code.value == 259, f"stopped on its own with {code.value:#x}"
    print("window:", [title for _, title in seen])
    user.PostMessageW(w.HWND(seen[0][0]), 0x0010, 0, 0)
    assert kernel.WaitForSingleObject(handle, 10000) == 0, "did not close when asked"
    kernel.GetExitCodeProcess(handle, ctypes.byref(code))
    assert code.value == 0, f"closed with {code.value:#x}"
    print("closed cleanly")
finally:
    kernel.TerminateProcess(handle, 1)
    user.CloseDesktop(w.HANDLE(desktop))

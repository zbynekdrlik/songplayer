"""Which program has the window in front on this Windows PC (#272).

Prints one line, `<exe> (<window class>)`, never a title: a title can hold
private text. Read-only. Arena loses about ten times more refreshes while
another window is in front (26.12.2026), so the wall frame gate names it.
"""

import ctypes
import ntpath
import sys

PROCESS_QUERY_LIMITED_INFORMATION = 0x1000


def line(image: str, window_class: str) -> str:
    """The one line: the program's file name and the window's class."""
    return f"{ntpath.basename(image) or 'unknown'} ({window_class or 'unknown'})"


def main() -> int:
    from ctypes import wintypes

    user32 = ctypes.WinDLL("user32", use_last_error=True)
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    user32.GetForegroundWindow.restype = wintypes.HWND
    user32.GetClassNameW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
    user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, wintypes.LPDWORD]
    kernel32.OpenProcess.restype = wintypes.HANDLE
    kernel32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    kernel32.QueryFullProcessImageNameW.argtypes = [
        wintypes.HANDLE,
        wintypes.DWORD,
        wintypes.LPWSTR,
        wintypes.LPDWORD,
    ]
    kernel32.CloseHandle.argtypes = [wintypes.HANDLE]

    window = user32.GetForegroundWindow()
    if not window:
        print("no window is in front", file=sys.stderr)
        return 1
    name = ctypes.create_unicode_buffer(256)
    user32.GetClassNameW(window, name, len(name))
    pid = wintypes.DWORD()
    user32.GetWindowThreadProcessId(window, ctypes.byref(pid))
    image = ctypes.create_unicode_buffer(1024)
    process = kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid.value)
    if process:
        size = wintypes.DWORD(len(image))
        kernel32.QueryFullProcessImageNameW(process, 0, image, ctypes.byref(size))
        kernel32.CloseHandle(process)
    print(line(image.value, name.value))
    return 0


if __name__ == "__main__":
    sys.exit(main())

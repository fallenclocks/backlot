"""Open the offline Skyrim SE body set picker directly on Windows."""

import sys


def main():
    try:
        from skyrim_parts_picker import PartsPicker
    except ImportError as error:
        text = (f"Could not start the body set picker.\n\n{error}\n\n"
                "Use Python 3.11+ with Tcl/Tk installed. Install NumPy for this Python "
                "from Command Prompt with:\n\n"
                f'"{sys.executable.replace("pythonw.exe", "python.exe")}" -m pip install "numpy>=2,<3"')
        if sys.platform == "win32":
            # Tk itself may be missing, and pythonw has no console.
            import ctypes
            ctypes.windll.user32.MessageBoxW(None, text, "Backlot", 0x10)
        else:
            print(text, file=sys.stderr)
        return 1
    PartsPicker().window.mainloop()
    return 0


if __name__ == "__main__":
    sys.exit(main())

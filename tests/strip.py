"""How each QuickJS release leaves out debug information (`--strip`)."""

import subprocess


def strip_with(qjsc):
    """The options for qjsc and the first line of the script."""
    # QuickJS 2025 replaced the directive by an option
    usage = subprocess.run([qjsc, "-h"], capture_output=True, text=True)
    if "\n-s " in usage.stdout + usage.stderr:
        return ["-s"], ""
    return [], '"use strip";\n'

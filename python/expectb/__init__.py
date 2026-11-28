"""Run expectb scripts from Python.

A script is parsed once, then run as often as wanted, each time on an I/O
object written as on expectb's command line::

    import expectb

    script = expectb.Script('expect "login: "; send "admin\\r";')
    if not script.run("socket:inet,stream,tcp", ["device:23"]):
        print("the script ran exit failure")

Scripts and I/O objects are described in expectb(1), and this interface in
libexpectb(3).
"""

from .expectb_native import Error, Function, Script, Xtce

__all__ = ["Error", "Function", "Script", "Xtce"]

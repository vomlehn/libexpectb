# expectb for Python
Runs expectb scripts from Python: conversations held over an I/O object,
such as a network socket, a serial line, a pipe to a program, a FIFO or
a file, following expect(1). A script sends bytes, expects a reply that
matches a pattern, and acts on what came back, so a test can play the
other end of a protocol and see at once when the software it talks to
says something unexpected. It is
[libexpectb](https://github.com/vomlehn/libexpectb), the Rust library the
`expectb` command is built on, as a Python extension module.

> **Warning:** expectb is an alpha release. It is not fully tested, it is
> not feature complete, and it is subject to rapid change.

## Installing

    pip install expectb

**PyPI publication is pending.** Until expectb is on PyPI, pip answers
`No matching distribution found for expectb`; build the wheel from an
[expectb](https://github.com/vomlehn/expectb) checkout instead, and
install it, in a virtual environment:

    pip install maturin
    (cd libexpectb/python && maturin build --release)
    pip install libexpectb/python/target/wheels/expectb-*.whl

One wheel serves every Python from 3.10 on, as it uses Python's stable
ABI.

## Using it

```python
import expectb

script = expectb.Script('send "hello\r\n"; expect "HELLO";')
try:
    ok = script.run("socket:inet,dgram,udp", ["127.0.0.1:9999"])
except expectb.Error as e:
    print(e)

login = expectb.Script('expect "login: "; send $user "\r";',
                       variables={"user": "admin"})
```

- **`Script(text, ...)`** parses a script once; it can then be run as
  often as wanted. It takes the variables the script starts with,
  functions it may call, written in Python as `expectb.Function`s,
  whether a procedure may call itself, and an XTCE document, as
  `expectb.Xtce(text, name)`, whose names the script may use; the
  name, such as the document's file, is what messages call it by.
- **`run(io, args, ...)`** runs it on an I/O object written as on
  expectb's command line, such as `"socket:inet,stream,tcp"` with
  `["127.0.0.1:9999"]`, or `"tty:115200:8n1"` with `["/dev/ttyUSB0"]`.
  It gives True if the script succeeded and False if it ran
  `exit failure`, and raises `expectb.Error` if a command fails. Its
  keywords are the settings of expectb's command line options: the
  timeout, `log_user`, the memory policy and the rest.
- **The memory a script needs** is worked out when it is parsed, and by
  default it is refused if it would allocate while it runs.

A `Script` and an `Xtce` may be used from any thread; runs of a script
that holds XTCE take turns.

## License

Licensed under either of the Apache License, Version 2.0
(<http://www.apache.org/licenses/LICENSE-2.0>) or the MIT license
(<http://opensource.org/licenses/MIT>), at your option.

## Deliverables

- **PyPI:**
  - `expectb`, Python's interface to libexpectb: the `expectb` package,
    with the extension module `expectb.expectb_native`, and no executable
    (not yet published). Needs:
    - Python 3.10 or later: the system; not supplied.
    - to build from source, a Rust toolchain: [rustup](https://rustup.rs)
      or the system; not supplied.
    - to build from source, maturin 1: PyPI; pip fetches it.
    - to build from source, `libexpectb`: the checkout this package is
      in; Cargo builds it.
    - to build from source, `pyo3`, `nix` and, for libexpectb,
      `tcsxtce-parse`: crates.io; Cargo fetches them.

## See also

- [libexpectb](https://crates.io/crates/libexpectb): the Rust library
  this package is, with the API documentation.
- [expectb](https://crates.io/crates/expectb): the command, with the
  manual page for the script language.
- [tcs-xtce](https://crates.io/crates/tcs-xtce): the XTCE compiler, whose
  run-time codec libexpectb reads the documents `expectb.Xtce` holds
  with.
- [TCSpecial](https://vomlehn.github.io/tcspecial/): flight software that
  relays commands and telemetry between an operations center and a
  vehicle's devices; expectb is one of the TCS projects around it.

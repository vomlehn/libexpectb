# libexpectb
Runs expectb scripts: conversations held over an I/O object, such as a
network socket, a serial line, a pipe to a program, a FIFO or a file,
following expect(1). A script sends bytes, expects a reply that matches
a pattern, and acts on what came back, so a program can play the other
end of a protocol and see at once when the software it talks to says
something unexpected. It is the library the `expectb` command is built
on, for a program that wants to run scripts as part of its own work.

It suits protocol verification: a script can use an XTCE document,
which specifies each piece of a protocol bit for bit, to build, match
and read messages by name, checked against the document when the script
is parsed, read with tcsxtce-parse's run-time codec.
It also injects bit errors, dropping datagrams and flipping stream bits
at a bit error rate set for input and output. The memory a script needs
is worked out when it is parsed and allocated before it runs, so a run
allocates nothing, which it checks.

> **Warning:** libexpectb is an alpha release. It is not fully tested, it is
> not feature complete, and it is subject to rapid change. Comments and
> contributions are encouraged, even at this stage: open an issue at
> https://github.com/vomlehn/libexpectb/issues.

## Using it

```rust
use libexpectb::{io, parse, Expectb, RunOptions};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cmds = parse::compile(r#"send "hello\r\n"; expect "HELLO";"#)?;
    let io = io::open("socket:inet,dgram,udp", &["127.0.0.1:9999"])?;
    // RunOptions::default() checks that the run allocates nothing, which
    // needs libexpectb::alloc::Counting as the global allocator
    let options = RunOptions {
        check_allocation: false,
        ..RunOptions::default()
    };
    let mut run = Expectb::new(io, cmds, &options)?;
    run.execute()?;
    Ok(())
}
```

A script is parsed once and run as often as wanted, each run on an I/O
object written as on expectb's command line.

With XTCE, a script is compiled with a `Codec`, which an `XtceDoc` gives
each script, holding its parameters' current values:

```rust
use libexpectb::functions::Functions;
use libexpectb::parse::{compile_with_xtce, CompileOptions};
use libexpectb::xtce::XtceDoc;

let doc = XtceDoc::read(&std::fs::read("mission.xtce")?)?;
let codec = doc.codec();
let script = "$p: /SC/Tlm/Hk = expect within 1; println $p;";
let compiled = compile_with_xtce(
    script,
    &CompileOptions::default(),
    &Functions::builtin(),
    &[],
    Some(&codec),
)?;
let mut run = Expectb::new(io, compiled.cmds, &options)?;
run.set_xtce(Box::new(codec));
run.execute()?;
```

`XtceDoc::read_all` reads a mission split across documents. The same library is used
from C and C++, through one header, and from Python, as the `expectb`
package.

## License

Licensed under either of the Apache License, Version 2.0
([LICENSE-APACHE][apache] or
<http://www.apache.org/licenses/LICENSE-2.0>) or the MIT license
([LICENSE-MIT][mit] or <http://opensource.org/licenses/MIT>), at your
option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.

[apache]: https://github.com/vomlehn/libexpectb/blob/main/LICENSE-APACHE
[mit]: https://github.com/vomlehn/libexpectb/blob/main/LICENSE-MIT

## Deliverables

- **crates.io:**
  - `libexpectb`, the Rust library that parses and runs expectb scripts,
    XTCE included, with the C API that `expectb.h` declares (not yet
    published: the crate is `publish = false`). Needs:
    - a Rust toolchain: [rustup](https://rustup.rs) or the system; not
      supplied.
    - `tcsxtce-parse`, which reads XTCE and has its run-time codec:
      [tcs-xtce](https://github.com/vomlehn/tcs-xtce), from crates.io;
      Cargo fetches it.
    - `tcscrc`, CRC software, a Rust library with C/C++ and Python
      bridges, whose catalogue gives the CRC presets:
      [tcscrc](https://github.com/vomlehn/tcscrc), from crates.io; Cargo
      fetches it.
    - `dns-lookup`, `lalrpop-util`, `libc`, `nix`, `num-traits`,
      `termios` and `thiserror`, and `lalrpop` to build: crates.io; Cargo
      fetches them.

## See also

- [expectb](https://crates.io/crates/expectb): the command built on
  this library, with the manual page for the script language.
- [tcs-xtce](https://crates.io/crates/tcs-xtce): the XTCE parser, whose
  library, tcsxtce-parse, has the run-time codec and model this library
  reads XTCE with.
- [expectb on PyPI](https://pypi.org/project/expectb/): this library
  from Python.
- [The API documentation](https://docs.rs/libexpectb).
- [TCSpecial](https://vomlehn.github.io/tcspecial/): flight software that
  relays commands and telemetry between an operations center and a
  vehicle's devices; expectb is one of the TCS projects around it.
- [expectb](https://github.com/vomlehn/expectb): the repository holding
  this library and the command, with the rpm and deb packages of the C
  and C++ library.

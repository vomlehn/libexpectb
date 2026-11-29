# libexpectb-xtce
Gives [libexpectb](https://crates.io/crates/libexpectb)'s scripts an XTCE
document, read and resolved with tcs-xtce's run-time codec,
[tcs-dynxtce](https://github.com/vomlehn/tcs-xtce). XTCE specifies each
piece of a protocol bit for bit: every field's size, encoding, byte order
and position, and the values that tell one message from another. With
it, a script names messages and fields by their XTCE paths, such as
`${/SC/Tlm/Temp}` and `$p: /SC/Tlm/Hk = expect;`, rather than writing
their bytes out by hand, and every name and value is checked against the
document when the script is parsed.

libexpectb defines the `Xtce` trait a script's XTCE comes through, so
that it doesn't itself depend on an XTCE codec; this crate implements it.
Checking a value, packing, unpacking and matching a container allocate
nothing while a script runs, a packet that doesn't decode included.

> **Warning:** libexpectb-xtce is an alpha release. It is not fully
> tested, it is not feature complete, and it is subject to rapid change.
> It builds against tcs-xtce's crates from a checkout beside expectb's
> until they are published.

## Using it

```rust
use libexpectb::functions::Functions;
use libexpectb::parse::{compile_with_xtce, CompileOptions};
use libexpectb::{io, Expectb, RunOptions};
use libexpectb_xtce::XtceDoc;

fn main() -> Result<(), Box<dyn std::error::Error>> {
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
    let io = io::open("socket:inet,dgram,udp", &["127.0.0.1:9999"])?;
    let options = RunOptions {
        check_allocation: false,
        ..RunOptions::default()
    };
    let mut run = Expectb::new(io, compiled.cmds, &options)?;
    run.set_xtce(Box::new(codec));
    run.execute()?;
    Ok(())
}
```

`XtceDoc::read_all` reads a mission split across documents. Each script
gets a codec of its own, holding its parameters' current values.

## See also

- [libexpectb](https://crates.io/crates/libexpectb): the library whose
  scripts this gives XTCE.
- [tcs-xtce](https://crates.io/crates/tcs-xtce): the XTCE compiler,
  whose run-time codec, tcs-dynxtce, and model, tcs-xtce-model, this
  crate uses.
- [expectb](https://crates.io/crates/expectb): the command, whose `-x`
  option reads XTCE with this crate.
- [TCSpecial](https://vomlehn.github.io/tcspecial/): flight software that
  relays commands and telemetry between an operations center and a
  vehicle's devices; expectb is one of the TCS projects around it.

## License

Licensed under either of the Apache License, Version 2.0
(<http://www.apache.org/licenses/LICENSE-2.0>) or the MIT license
(<http://opensource.org/licenses/MIT>), at your option.

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in the work by you, as defined in the Apache-2.0
license, shall be dual licensed as above, without any additional terms
or conditions.

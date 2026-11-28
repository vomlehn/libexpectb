# libexpectb
Library support send/expect operations similar to the UNIX/Linux expect(1) command, but useful for testing communication protocols. It works with sockets, ptys, ttys, FIFOs, etc. It's used by expectb but if you don't like expectb's language or what to build it into something, you can use this.

It suits protocol verification: a script can use an XTCE document, which specifies each piece of a protocol bit for bit, to build, match and read messages by name, checked against the document when the script is parsed. It also injects bit errors, dropping datagrams and flipping stream bits at a bit error rate set for input and output.

> **Warning:** libexpectb is an alpha release. It is not fully tested, it is
> not feature complete, and it is subject to rapid change. Comments and
> contributions are encouraged, even at this stage: open an issue at
> https://github.com/vomlehn/libexpectb/issues.

## License

Licensed under either of the Apache License, Version 2.0 ([LICENSE-APACHE](https://github.com/vomlehn/libexpectb/blob/main/LICENSE-APACHE)
or <http://www.apache.org/licenses/LICENSE-2.0>) or the MIT license
([LICENSE-MIT](https://github.com/vomlehn/libexpectb/blob/main/LICENSE-MIT) or <http://opensource.org/licenses/MIT>), at your
option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.

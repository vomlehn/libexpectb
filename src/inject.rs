//! Bit error injection: errors put into what a script reads and writes,
//! at a bit error rate set with `config input_ber` and `config
//! output_ber`, to see how the other end copes with a noisy link.
//!
//! On an I/O object that reads and writes messages, such as datagrams, a
//! message that would hold one or more errors, judged by its whole length
//! on the link, headers and trailers included, is dropped, as a link layer
//! that checks its frames would drop it. On a stream, the bits are
//! flipped, as an unchecked link would flip them. Nothing here allocates,
//! so it runs with --mem-alloc=parsing-only.

use crate::fdio::socket_option;
use nix::sys::socket::{getpeername, getsockname, SockaddrStorage};
use std::fmt;
use std::net::{IpAddr, Ipv6Addr};
use std::os::unix::io::RawFd;

/// The bytes Ethernet II adds to a packet: a 14-byte header and a 4-byte
/// frame check sequence
const ETHERNET: usize = 18;

/// A protocol layer's part of a message's length on the link.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layer {
    /// What it is, for debugging output
    name: &'static str,
    /// The bytes of its header and trailer
    bytes: usize,
}

/// A layer that adds nothing
const NO_LAYER: Layer = Layer {
    name: "none",
    bytes: 0,
};

/// What a link carries with each message, beside the bytes that are read
/// or written.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Overhead {
    /// The transport layer, such as UDP
    transport: Layer,
    /// The IP layer
    ip: Layer,
    /// True if what is read already holds the IP header
    ip_read: bool,
    /// True if what is written already holds the IP header
    ip_written: bool,
    /// The layers below IP
    link: Layer,
}

impl Overhead {
    /// Find what a socket's messages carry.
    ///
    /// # Arguments
    ///
    /// * `fd` - The socket, or None if the I/O object has no descriptor
    ///
    /// # Returns
    ///
    /// The overhead, which is nothing for what isn't an IP socket.
    fn find(fd: Option<RawFd>) -> Overhead {
        let mut overhead = Overhead {
            transport: NO_LAYER,
            ip: NO_LAYER,
            ip_read: false,
            ip_written: false,
            link: NO_LAYER,
        };
        let Some((fd, local)) = fd.and_then(|fd| {
            let local = getsockname::<SockaddrStorage>(fd).ok()?;
            Some((fd, ip_addr(&local)?))
        }) else {
            return overhead;
        };
        let peer = getpeername::<SockaddrStorage>(fd)
            .ok()
            .and_then(|peer| ip_addr(&peer));
        let option = |option| socket_option(fd, libc::SOL_SOCKET, option);
        if option(libc::SO_TYPE) == Some(libc::SOCK_RAW) {
            // A raw IPv4 socket reads the IP header, and writes it if
            // told to; an IPv6 one does neither
            overhead.ip_read = local.is_ipv4();
            overhead.ip_written = local.is_ipv4()
                && socket_option(fd, libc::IPPROTO_IP, libc::IP_HDRINCL)
                    .is_some_and(|on| on != 0);
        } else if matches!(
            option(libc::SO_PROTOCOL),
            Some(libc::IPPROTO_UDP | libc::IPPROTO_UDPLITE)
        ) {
            overhead.transport = Layer {
                name: "UDP",
                bytes: 8,
            };
        }
        overhead.ip = match peer.unwrap_or(local) {
            IpAddr::V4(_) => Layer {
                name: "IPv4, no options assumed",
                bytes: 20,
            },
            IpAddr::V6(_) => Layer {
                name: "IPv6, no extension headers assumed",
                bytes: 40,
            },
        };
        // A host reaches its own addresses by loopback too
        let loopback = local.is_loopback()
            || peer.is_some_and(|peer| peer.is_loopback() || peer == local);
        overhead.link = match loopback {
            true => Layer {
                name: "loopback",
                bytes: 0,
            },
            false => Layer {
                name: "Ethernet, assumed",
                bytes: ETHERNET,
            },
        };
        overhead
    }

    /// Give the bytes to add to the length of a message that is read.
    ///
    /// # Returns
    ///
    /// The bytes.
    pub(crate) fn input(&self) -> usize {
        self.total(self.ip_read)
    }

    /// Give the bytes to add to the length of a message that is written.
    ///
    /// # Returns
    ///
    /// The bytes.
    fn output(&self) -> usize {
        self.total(self.ip_written)
    }

    /// Add up the layers.
    ///
    /// # Arguments
    ///
    /// * `has_ip` - True if the message already holds the IP header
    ///
    /// # Returns
    ///
    /// The bytes.
    fn total(&self, has_ip: bool) -> usize {
        let ip = if has_ip { 0 } else { self.ip.bytes };
        self.transport.bytes + ip + self.link.bytes
    }
}

impl fmt::Display for Overhead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "transport {} ({}) + IP {} ({}) + link {} ({}): {} bytes added \
             to each message read, {} to each written",
            self.transport.bytes,
            self.transport.name,
            self.ip.bytes,
            self.ip.name,
            self.link.bytes,
            self.link.name,
            self.input(),
            self.output()
        )
    }
}

/// Give a socket address's IP address.
///
/// # Arguments
///
/// * `addr` - The socket address
///
/// # Returns
///
/// The IP address, an IPv4 one if it is mapped into IPv6, or None for
/// another family.
fn ip_addr(addr: &SockaddrStorage) -> Option<IpAddr> {
    if let Some(addr) = addr.as_sockaddr_in() {
        return Some(IpAddr::V4(addr.ip().into()));
    }
    let ip: Ipv6Addr = addr.as_sockaddr_in6()?.ip();
    Some(match ip.to_ipv4_mapped() {
        Some(ip) => IpAddr::V4(ip),
        None => IpAddr::V6(ip),
    })
}

/// The link messages are judged to cross.
#[derive(Clone, Debug, Default)]
pub(crate) struct Link {
    /// The bytes the layers below IP add to each message, from config
    /// link_overhead, or None to go by the socket
    setting: Option<usize>,
    /// What each message carries, once it has been needed
    overhead: Option<Overhead>,
}

impl Link {
    /// Give the bytes set for the layers below IP.
    ///
    /// # Returns
    ///
    /// The bytes, or None to go by the socket.
    pub(crate) fn setting(&self) -> Option<usize> {
        self.setting
    }

    /// Set the bytes the layers below IP add to each message.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The bytes, or None to go by the socket
    pub(crate) fn set(&mut self, bytes: Option<usize>) {
        self.setting = bytes;
        self.overhead = None;
    }

    /// Give what each message carries, found the first time it is needed.
    ///
    /// # Arguments
    ///
    /// * `io` - The I/O object
    ///
    /// # Returns
    ///
    /// The overhead.
    pub(crate) fn overhead(&mut self, io: &dyn crate::io::Io) -> Overhead {
        let setting = self.setting;
        *self.overhead.get_or_insert_with(|| {
            let mut overhead = Overhead::find(io.raw_fd());
            if let Some(bytes) = setting {
                overhead.link = Layer {
                    name: "config link_overhead",
                    bytes,
                };
            }
            crate::debug!("injecting errors: {}", overhead);
            overhead
        })
    }
}

/// A small, seedable random number generator, SplitMix64, so that a run
/// with a given seed injects the same errors each time.
#[derive(Clone, Debug)]
pub(crate) struct Rng {
    /// Its state, advanced on each number
    state: u64,
}

impl Rng {
    /// Make a generator.
    ///
    /// # Arguments
    ///
    /// * `seed` - Its seed
    ///
    /// # Returns
    ///
    /// The generator.
    pub(crate) fn new(seed: u64) -> Rng {
        Rng { state: seed }
    }

    /// Give the next number.
    ///
    /// # Returns
    ///
    /// A number, uniform over every u64.
    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Give a number in (0, 1].
    ///
    /// # Returns
    ///
    /// The number, never 0, so that its logarithm is finite.
    fn uniform(&mut self) -> f64 {
        ((self.next_u64() >> 11) + 1) as f64 / (1u64 << 53) as f64
    }
}

/// Give a seed for a run that didn't set one: from the time and the
/// process, so that runs differ.
///
/// # Returns
///
/// The seed, no more than 2^53, so that a number can hold it exactly.
pub(crate) fn default_seed() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut rng = Rng::new(nanos ^ ((std::process::id() as u64) << 32));
    rng.next_u64() >> 11
}

/// The errors injected in one direction, input or output.
#[derive(Clone, Debug, Default)]
pub(crate) struct BitErrors {
    /// The bit error rate: the chance that any one bit is wrong, from 0,
    /// for none, the default, to 1
    ber: f64,
    /// On a stream, the good bits left before the next error, once drawn
    next: Option<u64>,
}

impl BitErrors {
    /// Give the bit error rate.
    ///
    /// # Returns
    ///
    /// The rate.
    pub(crate) fn ber(&self) -> f64 {
        self.ber
    }

    /// Set the bit error rate, starting the stream of errors again.
    ///
    /// # Arguments
    ///
    /// * `ber` - The rate, from 0 to 1
    pub(crate) fn set_ber(&mut self, ber: f64) {
        self.ber = ber;
        self.next = None;
    }

    /// Start the stream of errors again, as a new seed does.
    pub(crate) fn restart(&mut self) {
        self.next = None;
    }

    /// Say whether any errors are injected.
    ///
    /// # Returns
    ///
    /// True if the rate isn't 0.
    pub(crate) fn active(&self) -> bool {
        self.ber > 0.0
    }

    /// Decide whether a message would hold one or more errors, and so is
    /// dropped: the chance is 1 - (1 - ber)^bits.
    ///
    /// # Arguments
    ///
    /// * `rng` - The generator
    /// * `len` - The message's whole length on the link, in bytes
    ///
    /// # Returns
    ///
    /// True to drop it.
    pub(crate) fn drops(&self, rng: &mut Rng, len: usize) -> bool {
        if !self.active() {
            return false;
        }
        let bits = 8.0 * len as f64;
        let chance = -(bits * (-self.ber).ln_1p()).exp_m1();
        rng.uniform() <= chance
    }

    /// Flip bits of part of a stream, each with the chance the rate gives,
    /// carrying the distance to the next error on to the next part.
    ///
    /// # Arguments
    ///
    /// * `rng`   - The generator
    /// * `bytes` - The part, changed in place
    ///
    /// # Returns
    ///
    /// The number of bits flipped.
    pub(crate) fn flip(&mut self, rng: &mut Rng, bytes: &mut [u8]) -> usize {
        if !self.active() {
            return 0;
        }
        let bits = 8 * bytes.len() as u64;
        let mut at = match self.next {
            Some(next) => next,
            None => self.gap(rng),
        };
        let mut flipped = 0;
        while at < bits {
            bytes[(at / 8) as usize] ^= 0x80 >> (at % 8);
            flipped += 1;
            at = at.saturating_add(1).saturating_add(self.gap(rng));
        }
        self.next = Some(at - bits);
        flipped
    }

    /// Draw the number of good bits before the next error, which is
    /// geometric: so a low rate costs one draw for each error, not one for
    /// each bit.
    ///
    /// # Arguments
    ///
    /// * `rng` - The generator
    ///
    /// # Returns
    ///
    /// The number of good bits.
    fn gap(&self, rng: &mut Rng) -> u64 {
        if self.ber >= 1.0 {
            return 0;
        }
        // A float too big for a u64 saturates, as it should
        (rng.uniform().ln() / (-self.ber).ln_1p()).floor() as u64
    }
}

/// Write bytes to an I/O object, with the errors config output_ber asks
/// for: a message, such as a datagram, that would hold an error isn't
/// written, though it counts as written, and the bits of a stream are
/// flipped, in a copy made a piece at a time, so that nothing is
/// allocated.
///
/// # Arguments
///
/// * `io`     - The I/O object
/// * `link`   - The link it goes over
/// * `errors` - The errors to inject
/// * `rng`    - The generator
/// * `bytes`  - The bytes
///
/// # Returns
///
/// The number of bytes written.
///
/// # Errors
///
/// Returns an error if the write fails.
pub(crate) fn write(
    io: &mut dyn crate::io::Io,
    link: &mut Link,
    errors: &mut BitErrors,
    rng: &mut Rng,
    bytes: &[u8],
) -> Result<usize, crate::ExpectbExecutorError> {
    if !errors.active() {
        return io.write(bytes);
    }
    if io.messages() {
        let added = link.overhead(io).output();
        if errors.drops(rng, bytes.len().saturating_add(added)) {
            crate::debug!(
                "injected: dropped a {}-byte message, with {} more on the \
                 link",
                bytes.len(),
                added
            );
            return Ok(bytes.len());
        }
        return io.write(bytes);
    }
    let mut copy = [0u8; 256];
    let mut written = 0;
    for piece in bytes.chunks(copy.len()) {
        let copy = &mut copy[..piece.len()];
        copy.copy_from_slice(piece);
        errors.flip(rng, copy);
        let mut at = 0;
        while at < copy.len() {
            match io.write(&copy[at..])? {
                0 => return Ok(written + at),
                n => at += n,
            }
        }
        written += copy.len();
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::UdpSocket;
    use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};

    #[test]
    fn test_seeded() {
        // A seed gives the same numbers each time
        let (mut a, mut b) = (Rng::new(7), Rng::new(7));
        for _ in 0..10 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
        let u = Rng::new(1).uniform();
        assert!(u > 0.0 && u <= 1.0);
    }

    #[test]
    fn test_flip_rate() {
        // Flips come at about the rate, across parts
        let mut errors = BitErrors::default();
        errors.set_ber(1e-3);
        let mut rng = Rng::new(42);
        let mut flipped = 0;
        let mut bytes = [0u8; 1000];
        for _ in 0..100 {
            bytes.fill(0);
            let n = errors.flip(&mut rng, &mut bytes);
            let ones: u32 = bytes.iter().map(|b| b.count_ones()).sum();
            assert_eq!(ones as usize, n);
            flipped += n;
        }
        // 800,000 bits at 1e-3: 800 expected
        assert!((700..900).contains(&flipped), "{}", flipped);
        // A rate of 1 flips every bit, and 0 none
        errors.set_ber(1.0);
        bytes.fill(0);
        assert_eq!(errors.flip(&mut rng, &mut bytes[..4]), 32);
        assert_eq!(bytes[..4], [0xff; 4]);
        errors.set_ber(0.0);
        assert_eq!(errors.flip(&mut rng, &mut bytes[..4]), 0);
    }

    /// Open a socket.
    ///
    /// # Arguments
    ///
    /// * `family` - The address family
    /// * `kind`   - The socket type
    /// * `proto`  - The protocol
    ///
    /// # Returns
    ///
    /// The socket, or None if it isn't allowed, as a raw one may not be.
    fn socket(
        family: libc::c_int,
        kind: libc::c_int,
        proto: libc::c_int,
    ) -> Option<OwnedFd> {
        // SAFETY: socket takes no pointers, and what it opens is owned here
        unsafe {
            let fd = libc::socket(family, kind, proto);
            (fd >= 0).then(|| OwnedFd::from_raw_fd(fd))
        }
    }

    #[test]
    fn test_overhead_udp() {
        let find = |s: &UdpSocket| {
            let o = Overhead::find(Some(s.as_raw_fd()));
            (o.input(), o.output())
        };
        // Loopback has no link layer, but has UDP's header and IP's
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        assert_eq!(find(&sock), (28, 28));
        // One that isn't known to use loopback is taken to use Ethernet
        let sock = UdpSocket::bind("0.0.0.0:0").unwrap();
        assert_eq!(find(&sock), (46, 46));
        sock.connect("127.0.0.1:9").unwrap();
        assert_eq!(find(&sock), (28, 28));
        // IPv6, where there is any
        if let Ok(sock) = UdpSocket::bind("[::1]:0") {
            assert_eq!(find(&sock), (48, 48));
        }
        if let Ok(sock) = UdpSocket::bind("[::]:0") {
            assert_eq!(find(&sock), (66, 66));
            // An IPv4 address mapped into IPv6 uses IPv4
            if sock.connect("[::ffff:127.0.0.1]:9").is_ok() {
                assert_eq!(find(&sock), (28, 28));
            }
        }
    }

    #[test]
    fn test_overhead_others() {
        let find = |s: &OwnedFd| {
            let o = Overhead::find(Some(s.as_raw_fd()));
            (o.input(), o.output())
        };
        // Neither a Unix-domain socket nor no descriptor has any
        let unix = socket(libc::AF_UNIX, libc::SOCK_DGRAM, 0).unwrap();
        assert_eq!(find(&unix), (0, 0));
        assert_eq!(Overhead::find(None).input(), 0);
        // A raw IPv4 socket reads the IP header, but doesn't write it
        // unless told to. Only root may open one
        let icmp = libc::IPPROTO_ICMP;
        if let Some(raw) = socket(libc::AF_INET, libc::SOCK_RAW, icmp) {
            assert_eq!(find(&raw), (18, 38));
        }
        let proto = libc::IPPROTO_RAW;
        if let Some(raw) = socket(libc::AF_INET, libc::SOCK_RAW, proto) {
            assert_eq!(find(&raw), (18, 18));
        }
        let icmp = libc::IPPROTO_ICMPV6;
        if let Some(raw) = socket(libc::AF_INET6, libc::SOCK_RAW, icmp) {
            assert_eq!(find(&raw), (58, 58));
        }
    }

    #[test]
    fn test_drop_rate() {
        // A 125-byte message at 1e-3 holds an error with chance
        // 1 - 0.999^1000, about 0.632
        let mut errors = BitErrors::default();
        errors.set_ber(1e-3);
        let mut rng = Rng::new(3);
        let dropped =
            (0..10_000).filter(|_| errors.drops(&mut rng, 125)).count();
        assert!((6000..6650).contains(&dropped), "{}", dropped);
        errors.set_ber(0.0);
        assert!(!errors.drops(&mut rng, 125));
        errors.set_ber(1.0);
        assert!(errors.drops(&mut rng, 1));
    }
}

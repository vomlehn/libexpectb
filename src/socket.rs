//! iupport network objects using socket interfaces

use crate::ExpectbExecutorError;
//use crate::ExpectbExecutorError::LookupError;
use crate::io::{Input, Output};
use crate::Io;
use dns_lookup::{getaddrinfo, AddrInfoHints, AddrInfoIter};
use libc::{getprotobyname, AI_ADDRCONFIG, AI_PASSIVE, AI_V4MAPPED};
use nix::sys::socket::{recv, AddressFamily, MsgFlags, SockType};
use std::ffi::CString;
use std::io;
use std::io::{ErrorKind, Read, Write};
use std::net::{
    IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, UdpSocket,
};
use std::os::unix::io::AsRawFd;
use std::str;
use std::time::Duration;

pub trait SocketIo: Io {
    fn local_addr(&self) -> Result<SocketAddr, io::Error>;
}

pub struct Socket {
    io: Box<dyn SocketIo>,
}

impl Socket {
    pub fn open(
        attributes: &[&str],
        address: &[&str],
    ) -> Result<Box<dyn Io>, ExpectbExecutorError> {
        const EMPTY: &str = "";

        // Start with the attributes of the socket
        let address_family = if attributes.is_empty() {
            EMPTY
        } else {
            attributes[0]
        };
        let socktype = if attributes.len() <= 1 {
            EMPTY
        } else {
            attributes[1]
        };
        let protocol = if attributes.len() <= 2 {
            EMPTY
        } else {
            attributes[2]
        };
        let flags = if attributes.len() <= 3 {
            EMPTY
        } else {
            attributes[3]
        };
        let socket_config =
            SocketConfig::new(address_family, socktype, protocol, flags)?;

        let hints = socket_config.addrinfo_hints();
        let host_ports = host_ports(address)?;
        let given_host =
            host_ports.first().and_then(|hp| hp.host).map(String::from);
        let passive = socket_config.flags & AI_PASSIVE == AI_PASSIVE;
        let mut addrinfo_iters = Vec::<AddrInfoIter>::new();

        for host_port in host_ports {
            let addrinfo_iter = match getaddrinfo(
                host_port.host,
                host_port.port,
                Some(hints),
            ) {
                Err(e) => {
                    return Err(ExpectbExecutorError::DnsLookupError(
                        host_port.to_string(),
                        io::Error::from(e),
                    ))
                }
                Ok(addrinfo_iter) => addrinfo_iter,
            };
            addrinfo_iters.push(addrinfo_iter);
        }

        let io_res = match socket_config.socktype {
            SockType::Stream => Stream::connect(&socket_config, addrinfo_iters),
            SockType::Datagram => Datagram::open(addrinfo_iters),
            _ => panic!(
                "Internal error: unknown socket type {:?}",
                socket_config.socktype
            ),
        };
        let io = io_res?;
        // A socket that connects reports the host as it was given; a
        // passive one, the address the connection came from
        let mut info = io.describe();
        if !passive && given_host.is_some() {
            info.peer_host = given_host;
        }
        Ok(Box::new(Described { io, info }))
    }
}

/// An I/O object, with what it says about where it talks to.
struct Described {
    /// The I/O object
    io: Box<dyn Io>,
    /// What it says, with the host as it was given
    info: crate::io::IoInfo,
}

impl Io for Described {
    fn describe(&self) -> crate::io::IoInfo {
        self.info.clone()
    }
    fn runs_without_allocating(&self) -> bool {
        self.io.runs_without_allocating()
    }
}

impl Input for Described {
    fn pin(&self) {
        self.io.pin()
    }
    fn unpin(&self) {
        self.io.unpin()
    }
    fn default_read_size(&self) -> usize {
        self.io.default_read_size()
    }
    fn raw_fd(&self) -> Option<std::os::unix::io::RawFd> {
        self.io.raw_fd()
    }
    fn enter_is_newline(&self) -> bool {
        self.io.enter_is_newline()
    }
    fn messages(&self) -> bool {
        self.io.messages()
    }
    fn message_len(&self) -> Option<usize> {
        self.io.message_len()
    }
    fn read(
        &mut self,
        buf: &mut [u8],
        timeout: Option<Duration>,
    ) -> Result<Option<usize>, ExpectbExecutorError> {
        self.io.read(buf, timeout)
    }
}

impl Output for Described {
    fn write(&mut self, buf: &[u8]) -> Result<usize, ExpectbExecutorError> {
        self.io.write(buf)
    }
    fn controls(&self) -> &'static [&'static str] {
        self.io.controls()
    }
    fn control(
        &mut self,
        action: &str,
        args: &[crate::cmd::ControlArg],
    ) -> Result<(), ExpectbExecutorError> {
        self.io.control(action, args)
    }
}

/// Describe a socket from its addresses.
///
/// # Arguments
///
/// * `peer`  - The address at the other end, if known
/// * `local` - The address of this end, if known
///
/// # Returns
///
/// The description.
fn describe_addrs(
    peer: Option<SocketAddr>,
    local: Option<SocketAddr>,
) -> crate::io::IoInfo {
    crate::io::IoInfo {
        peer_host: peer.map(|a| a.ip().to_string()),
        peer_port: peer.map(|a| a.port()),
        local_host: local.map(|a| a.ip().to_string()),
        local_port: local.map(|a| a.port()),
    }
}

impl Io for Socket {
    /// recv and send, and setting a read's timeout, allocate nothing
    fn runs_without_allocating(&self) -> bool {
        true
    }
}

impl Input for Socket {
    fn pin(&self) {
        self.io.pin()
    }
    fn messages(&self) -> bool {
        self.io.messages()
    }
    fn message_len(&self) -> Option<usize> {
        self.io.message_len()
    }
    fn unpin(&self) {
        self.io.unpin()
    }
    fn default_read_size(&self) -> usize {
        self.io.default_read_size()
    }
    fn raw_fd(&self) -> Option<std::os::unix::io::RawFd> {
        self.io.raw_fd()
    }
    fn read(
        &mut self,
        buf: &mut [u8],
        timeout: Option<Duration>,
    ) -> Result<Option<usize>, ExpectbExecutorError> {
        self.io.read(buf, timeout)
    }
}

impl Output for Socket {
    fn write(&mut self, buf: &[u8]) -> Result<usize, ExpectbExecutorError> {
        self.io.write(buf)
    }
}

impl SocketIo for Socket {
    fn local_addr(&self) -> Result<SocketAddr, io::Error> {
        self.io.local_addr()
    }
}

// FIXME: it's not clear why this has to be public
#[derive(Copy, Clone, Debug)]
pub struct SocketConfig {
    address: AddressFamily,
    socktype: SockType,
    protocol: i32,
    flags: i32,
}

impl SocketConfig {
    pub fn new(
        address_str: &str,
        socktype_str: &str,
        protocol_str: &str,
        flags_str: &str,
    ) -> Result<SocketConfig, ExpectbExecutorError> {
        let socktype = socket_type(socktype_str)?;
        let protocol = protocol(protocol_str)?;
        check_protocol(socktype, protocol, protocol_str)?;
        let address = address_family(address_str)?;
        let mut flags = flags(flags_str)?;
        // AI_ADDRCONFIG leaves out a family only loopback has an address
        // of, which is wrong if it was asked for, as for ::1
        if address != AddressFamily::Unspec {
            flags &= !AI_ADDRCONFIG;
        }
        Ok(SocketConfig {
            address,
            socktype,
            protocol,
            flags,
        })
    }

    fn addrinfo_hints(&self) -> AddrInfoHints {
        // Now get addresses for the socket
        AddrInfoHints {
            socktype: self.socktype as i32,
            protocol: self.protocol,
            address: self.address as i32,
            flags: self.flags,
        }
    }
}

/// Find an address family, also known as a domain, by name. Only the IP
/// families are taken, as TcpStream and UdpSocket do the work.
///
/// # Arguments
///
/// * `name` - The name, or nothing for the family of the address
///
/// # Returns
///
/// The family.
///
/// # Errors
///
/// Returns `UnsupportedAddressFamily` for any other.
fn address_family(name: &str) -> Result<AddressFamily, ExpectbExecutorError> {
    match name {
        "" | "unspec" => Ok(AddressFamily::Unspec),
        "inet" => Ok(AddressFamily::Inet),
        "inet6" => Ok(AddressFamily::Inet6),
        _ => Err(ExpectbExecutorError::UnsupportedAddressFamily(
            name.to_string(),
        )),
    }
}

/// Find a socket type by name.
///
/// # Arguments
///
/// * `name` - The name, or nothing for a stream
///
/// # Returns
///
/// The type.
///
/// # Errors
///
/// Returns `UnsupportedSocketType` for any but a stream or datagrams.
fn socket_type(name: &str) -> Result<SockType, ExpectbExecutorError> {
    match name {
        "" | "stream" => Ok(SockType::Stream),
        "dgram" => Ok(SockType::Datagram),
        _ => Err(ExpectbExecutorError::UnsupportedSocketType(
            name.to_string(),
        )),
    }
}

/// Check that a socket type carries a protocol: TCP for a stream and UDP
/// for datagrams, the only ones TcpStream and UdpSocket use.
///
/// # Arguments
///
/// * `socktype` - The type
/// * `protocol` - The protocol's number, or 0 for the type's own
/// * `name`     - The protocol's name
///
/// # Errors
///
/// Returns `UnsupportedProtocol` if it doesn't.
fn check_protocol(
    socktype: SockType,
    protocol: i32,
    name: &str,
) -> Result<(), ExpectbExecutorError> {
    let own = match socktype {
        SockType::Stream => libc::IPPROTO_TCP,
        _ => libc::IPPROTO_UDP,
    };
    if protocol == 0 || protocol == own {
        return Ok(());
    }
    Err(ExpectbExecutorError::UnsupportedProtocol(name.to_string()))
}

fn flags(name: &str) -> Result<i32, ExpectbExecutorError> {
    if name.is_empty() {
        return Ok(AI_V4MAPPED | AI_ADDRCONFIG);
    }

    for flag_info in FLAG_INFO {
        if flag_info.name == name {
            return Ok(flag_info.flag);
        }
    }

    Err(ExpectbExecutorError::UnknownSocketFlag(name.to_string()))
}

struct FlagInfo {
    name: &'static str,
    flag: i32,
}

const FLAG_INFO: [FlagInfo; 1] = [FlagInfo {
    name: "passive",
    flag: AI_PASSIVE,
}];

/*

Protocol
See getprotoent(3)
*/
fn protocol(name: &str) -> Result<i32, ExpectbExecutorError> {
    if name.is_empty() {
        return Ok(0);
    }

    let c_name = CString::new(name).unwrap();
    let namep = c_name.as_ptr();
    unsafe {
        let proto_entry = getprotobyname(namep);
        if !proto_entry.is_null() {
            return Ok((*proto_entry).p_proto);
        }
    }
    Err(ExpectbExecutorError::UnknownProtocol(name.to_string()))
}

/// Split addresses, each written host:port.
///
/// # Arguments
///
/// * `address` - The addresses, at most two
///
/// # Returns
///
/// Their hosts and ports.
///
/// # Errors
///
/// Returns `TooManyAddresses`, or `InvalidAddress` for one that isn't
/// written so.
fn host_ports<'a>(
    address: &[&'a str],
) -> Result<Vec<HostPort<'a>>, ExpectbExecutorError> {
    if address.len() > 2 {
        return Err(ExpectbExecutorError::TooManyAddresses);
    }
    address.iter().map(|addr| HostPort::parse(addr)).collect()
}

/// A host and port, as given on the command line.
#[derive(Debug, PartialEq)]
struct HostPort<'a> {
    /// The host, an IPv6 address without its brackets
    host: Option<&'a str>,
    /// The port's number or name, if it was given
    port: Option<&'a str>,
}

impl<'a> HostPort<'a> {
    /// Split an address: host:port, or [host]:port for an IPv6 address,
    /// whose own colons the brackets set apart, as a URL has it. The port
    /// may be left out.
    ///
    /// # Arguments
    ///
    /// * `addr` - The address
    ///
    /// # Returns
    ///
    /// The host and port.
    ///
    /// # Errors
    ///
    /// Returns `InvalidAddress` for an IPv6 address without brackets, or
    /// brackets around anything else.
    fn parse(addr: &'a str) -> Result<HostPort<'a>, ExpectbExecutorError> {
        let invalid = || ExpectbExecutorError::InvalidAddress(addr.to_string());
        let (host, port) = match addr.strip_prefix('[') {
            Some(rest) => {
                let (host, rest) = rest.split_once(']').ok_or_else(invalid)?;
                // A link-local address may name its interface after a %
                let ip = host.split_once('%').map_or(host, |(ip, _)| ip);
                ip.parse::<Ipv6Addr>().map_err(|_| invalid())?;
                match rest {
                    "" => (host, None),
                    _ => (
                        host,
                        Some(rest.strip_prefix(':').ok_or_else(invalid)?),
                    ),
                }
            }
            None => match addr.split_once(':') {
                None => (addr, None),
                Some((host, port)) => (host, Some(port)),
            },
        };
        if port.is_some_and(|port| port.contains(':')) {
            return Err(invalid());
        }
        Ok(HostPort {
            host: Some(host),
            port,
        })
    }
}

impl<'a> std::fmt::Display for HostPort<'a> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.host.unwrap_or("") {
            host if host.contains(':') => write!(f, "[{}]", host)?,
            host => write!(f, "{}", host)?,
        }
        match self.port {
            None => Ok(()),
            Some(port) => write!(f, ":{}", port),
        }
    }
}

// Handle datagram operations

pub struct Datagram {
    /// The socket
    sock: UdpSocket,
    /// The real length of the datagram the last read gave
    last_len: Option<usize>,
}

impl Datagram {
    /// Make a UDP socket for sending and receiving datagrams.
    ///
    /// # Arguments
    ///
    /// * `addrinfo_iters` - The addresses the remote socket's resolves to
    ///                      and, if there is a second entry, those the
    ///                      local socket's does
    ///
    /// # Returns
    ///
    /// The I/O object.
    ///
    /// # Errors
    ///
    /// Returns an error if there is no remote address or more than one
    /// local one, or the last failure if no address works.
    pub fn open(
        mut addrinfo_iters: Vec<AddrInfoIter>,
    ) -> Result<Box<dyn Io>, ExpectbExecutorError> {
        let (remotes, locals) = match addrinfo_iters.as_mut_slice() {
            [] => return Err(ExpectbExecutorError::TooFewAddresses),
            [remotes] => (remotes, None),
            [remotes, locals] => (remotes, Some(locals)),
            _ => return Err(ExpectbExecutorError::TooManyAddresses),
        };
        let locals: Option<Vec<SocketAddr>> =
            locals.map(|l| l.flatten().map(|a| a.sockaddr).collect());

        // Try each address, reporting the last failure if none work
        let mut error = ExpectbExecutorError::RemoteSocketCreateFailed;
        for addrinfo in remotes {
            let sockaddr = match addrinfo {
                Err(_) => continue,
                Ok(addrinfo) => addrinfo.sockaddr,
            };
            crate::debug!("connect to {}", sockaddr);
            match connected_socket(locals.as_deref(), sockaddr) {
                Err(e) => error = e,
                Ok(sock) => {
                    return Ok(Box::new(Datagram {
                        sock,
                        last_len: None,
                    }))
                }
            }
        }
        Err(error)
    }
}

/// The size of a read for a datagram socket, big enough for any UDP
/// datagram short of an IPv6 jumbogram
const DATAGRAM_READ_SIZE: usize = 65536;

impl Input for Datagram {
    fn pin(&self) {}

    fn raw_fd(&self) -> Option<std::os::unix::io::RawFd> {
        Some(self.sock.as_raw_fd())
    }

    fn unpin(&self) {}

    fn default_read_size(&self) -> usize {
        DATAGRAM_READ_SIZE
    }

    fn messages(&self) -> bool {
        true
    }

    fn message_len(&self) -> Option<usize> {
        self.last_len
    }

    /// Read one datagram. One too long for the buffer is cut short, with
    /// a warning on stderr giving the size needed to receive it whole.
    ///
    /// # Arguments
    ///
    /// * `buf`     - Where to put the datagram
    /// * `timeout` - How long to wait, or None to wait forever
    ///
    /// # Returns
    ///
    /// Ok(None) on timeout, or Ok(Some(n)) if n bytes were put in buf.
    ///
    /// # Errors
    ///
    /// Returns an error if the read fails.
    fn read(
        &mut self,
        buf: &mut [u8],
        timeout: Option<Duration>,
    ) -> Result<Option<usize>, ExpectbExecutorError> {
        self.sock.set_read_timeout(timeout)?;
        // With MSG_TRUNC, Linux gives the datagram's real length
        let res = recv(self.sock.as_raw_fd(), buf, MsgFlags::MSG_TRUNC)
            .map_err(|errno| io::Error::from_raw_os_error(errno as i32));
        let res = read_result(res)?;
        self.last_len = res;
        match res {
            Some(len) if len > buf.len() => {
                eprintln!(
                    "expectb: warning: a {}-byte datagram was cut to {} \
                     bytes; use --max-buffer {} or more to receive it whole",
                    len,
                    buf.len(),
                    len
                );
                Ok(Some(buf.len()))
            }
            other => Ok(other),
        }
    }
}

impl Output for Datagram {
    fn write(&mut self, buf: &[u8]) -> Result<usize, ExpectbExecutorError> {
        match self.sock.send(buf) {
            Err(e) => Err(ExpectbExecutorError::IoError(e)),
            Ok(size) => Ok(size),
        }
    }
}

impl Io for Datagram {
    fn describe(&self) -> crate::io::IoInfo {
        describe_addrs(self.sock.peer_addr().ok(), self.sock.local_addr().ok())
    }
    /// recv and send, and setting a read's timeout, allocate nothing
    fn runs_without_allocating(&self) -> bool {
        true
    }
}

impl SocketIo for Datagram {
    fn local_addr(&self) -> Result<SocketAddr, io::Error> {
        self.sock.local_addr()
    }
}

// Handle stream operations

pub struct Stream {
    stream: TcpStream,
}

impl Stream {
    pub fn connect(
        socket_config: &SocketConfig,
        mut addrinfo_iters: Vec<AddrInfoIter>,
    ) -> Result<Box<dyn Io>, ExpectbExecutorError> {
        if addrinfo_iters.is_empty() {
            return Err(ExpectbExecutorError::TooFewAddresses);
        }

        // Try each address, reporting the last failure if none work
        let mut error = ExpectbExecutorError::StreamCreateFailed;

        match socket_config.flags & AI_PASSIVE {
            AI_PASSIVE => {
                if addrinfo_iters.len() > 1 {
                    return Err(ExpectbExecutorError::TooManyAddresses);
                }

                for addrinfo in addrinfo_iters[0].by_ref() {
                    let sockaddr = match addrinfo {
                        Err(_) => continue,
                        Ok(addrinfo) => addrinfo.sockaddr,
                    };
                    let listener = match TcpListener::bind(sockaddr) {
                        Err(e) => {
                            error =
                                ExpectbExecutorError::ListenFailed(sockaddr, e);
                            continue;
                        }
                        Ok(listener) => listener,
                    };
                    // Said only once it is so, so that a peer may wait
                    // for it and then connect
                    crate::debug!("listening on {}", sockaddr);

                    match listener.accept() {
                        Ok((stream, _addr)) => {
                            return Ok(Box::new(Stream { stream }))
                        }
                        Err(e) => {
                            error =
                                ExpectbExecutorError::ListenFailed(sockaddr, e)
                        }
                    }
                }
            }
            _ => {
                if addrinfo_iters.len() > 2 {
                    return Err(ExpectbExecutorError::TooManyAddresses);
                }

                for addrinfo in addrinfo_iters[0].by_ref() {
                    let sockaddr = match addrinfo {
                        Err(_) => continue,
                        Ok(addrinfo) => addrinfo.sockaddr,
                    };
                    crate::debug!("connecting to {}", sockaddr);
                    match TcpStream::connect(sockaddr) {
                        Err(e) => {
                            error =
                                ExpectbExecutorError::ConnectFailed(sockaddr, e)
                        }
                        Ok(stream) => return Ok(Box::new(Stream { stream })),
                    };
                }
            }
        }

        Err(error)
    }
}

impl Input for Stream {
    fn pin(&self) {}
    fn unpin(&self) {}

    fn raw_fd(&self) -> Option<std::os::unix::io::RawFd> {
        Some(self.stream.as_raw_fd())
    }

    fn read(
        &mut self,
        buf: &mut [u8],
        timeout: Option<Duration>,
    ) -> Result<Option<usize>, ExpectbExecutorError> {
        self.stream.set_read_timeout(timeout)?;
        read_result(self.stream.read(buf))
    }
}

// Convert the result of a read with a timeout set to the form returned by
// Input::read(). Depending on the platform, a timeout is reported as either
// WouldBlock or TimedOut.
fn read_result(
    res: io::Result<usize>,
) -> Result<Option<usize>, ExpectbExecutorError> {
    match res {
        Ok(size) => Ok(Some(size)),
        Err(e)
            if e.kind() == ErrorKind::WouldBlock
                || e.kind() == ErrorKind::TimedOut =>
        {
            Ok(None)
        }
        Err(e) => Err(ExpectbExecutorError::IoError(e)),
    }
}

impl Output for Stream {
    fn write(&mut self, buf: &[u8]) -> Result<usize, ExpectbExecutorError> {
        match self.stream.write(buf) {
            Err(e) => Err(ExpectbExecutorError::IoError(e)),
            Ok(size) => Ok(size),
        }
    }
}

impl Io for Stream {
    fn describe(&self) -> crate::io::IoInfo {
        describe_addrs(
            self.stream.peer_addr().ok(),
            self.stream.local_addr().ok(),
        )
    }
    /// recv and send, and setting a read's timeout, allocate nothing
    fn runs_without_allocating(&self) -> bool {
        true
    }
}

impl SocketIo for Stream {
    fn local_addr(&self) -> Result<SocketAddr, io::Error> {
        self.stream.local_addr()
    }
}

/// Make a UDP socket connected to an address.
///
/// # Arguments
///
/// * `locals` - The local addresses to choose from, of which those of the
///              remote one's family are tried in turn, or None to let the
///              system choose one that reaches the remote address
/// * `remote` - The address to connect to
///
/// # Returns
///
/// The socket.
///
/// # Errors
///
/// Returns the last failure if it can't be made or connected.
fn connected_socket(
    locals: Option<&[SocketAddr]>,
    remote: SocketAddr,
) -> Result<UdpSocket, ExpectbExecutorError> {
    // Connecting replaces the unspecified address with the one the route
    // to the remote address uses
    let any = [SocketAddr::new(
        match remote {
            SocketAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            SocketAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        },
        0,
    )];
    let mut error = ExpectbExecutorError::LocalSocketCreateFailed;
    for local in locals.unwrap_or(&any) {
        if local.is_ipv4() != remote.is_ipv4() {
            continue;
        }
        let sock = match UdpSocket::bind(local) {
            Err(e) => {
                error = ExpectbExecutorError::BindFailed(*local, e);
                continue;
            }
            Ok(sock) => sock,
        };
        if let Err(e) = sock.connect(remote) {
            error = ExpectbExecutorError::ConnectFailed(remote, e);
            continue;
        }
        if let Ok(addr) = sock.local_addr() {
            crate::debug!("local socket is {}", addr);
        }
        return Ok(sock);
    }
    Err(error)
}

#[cfg(test)]
mod test {
    use super::{address_family, protocol, socket_type, HostPort};
    use crate::ExpectbExecutorError;
    use nix::sys::socket::{AddressFamily, SockType};
    use std::net::UdpSocket;

    #[test]
    fn test_address_family() {
        for (name, af) in [
            ("", AddressFamily::Unspec),
            ("unspec", AddressFamily::Unspec),
            ("inet", AddressFamily::Inet),
            ("inet6", AddressFamily::Inet6),
        ] {
            assert_eq!(address_family(name).unwrap(), af);
        }
        for name in ["unix", "vsock", "no_such_address_family"] {
            let err = address_family(name).unwrap_err();
            assert!(
                matches!(
                    &err,
                    ExpectbExecutorError::UnsupportedAddressFamily(n)
                        if n == name
                ),
                "{:?}",
                err
            );
        }
    }

    #[test]
    fn test_socket_type() {
        for (name, sock) in [
            ("", SockType::Stream),
            ("stream", SockType::Stream),
            ("dgram", SockType::Datagram),
        ] {
            assert_eq!(socket_type(name).unwrap(), sock);
        }
        for name in ["raw", "rdm", "seqpacket", "no_such_socket_type"] {
            let err = socket_type(name).unwrap_err();
            assert!(
                matches!(
                    &err,
                    ExpectbExecutorError::UnsupportedSocketType(n)
                        if n == name
                ),
                "{:?}",
                err
            );
        }
    }

    #[test]
    fn test_refused() {
        // What would need another kind of socket is refused, not given a
        // TCP or UDP one, and the error says what to use
        for attrs in [
            "unix,stream",
            "unix,dgram",
            "inet,raw,icmp",
            "inet,seqpacket,sctp",
            "inet,stream,sctp",
            "inet,dgram,icmp",
            "inet,dgram,tcp",
        ] {
            let spec = format!("socket:{}", attrs);
            let err = match crate::io::open(&spec, &["127.0.0.1:9"]) {
                Ok(_) => panic!("{} was opened", spec),
                Err(e) => e.to_string(),
            };
            assert!(err.contains("the fd I/O type"), "{}: {}", spec, err);
        }
    }

    #[test]
    fn test_datagram_local_address() {
        // Without a local address, the one the route uses is chosen
        let open = |args: &[&str]| crate::io::open("socket:inet,dgram", args);
        let info = open(&["127.0.0.1:9"]).unwrap().describe();
        assert_eq!(info.local_host.as_deref(), Some("127.0.0.1"));
        // So another host can be reached, if there is a route to it.
        // Connecting a UDP socket sends nothing
        match open(&["192.0.2.1:9"]) {
            Ok(io) => {
                let local = io.describe().local_host.unwrap();
                assert!(!local.starts_with("127."), "{}", local);
            }
            Err(e) => {
                let e = e.to_string();
                assert!(e.contains("unreachable"), "{}", e);
            }
        }
        // One that is given is used
        let info = open(&["127.0.0.1:9", "127.0.0.2:0"]).unwrap().describe();
        assert_eq!(info.local_host.as_deref(), Some("127.0.0.2"));
    }

    #[test]
    fn test_ipv6() {
        use std::net::TcpListener;
        // Where there is any IPv6, it works as IPv4 does
        let Ok(listener) = TcpListener::bind("[::1]:0") else {
            return;
        };
        let port = listener.local_addr().unwrap().port();
        let remote = format!("[::1]:{}", port);
        for spec in [
            "socket:inet6,dgram,udp",
            "socket:unspec,dgram",
            "socket:inet6,stream,tcp",
            "socket",
        ] {
            let info = crate::io::open(spec, &[&remote]).unwrap().describe();
            assert_eq!(info.peer_host.as_deref(), Some("::1"), "{}", spec);
            assert_eq!(info.peer_port, Some(port), "{}", spec);
            assert_eq!(info.local_host.as_deref(), Some("::1"), "{}", spec);
        }
        // With a local address too, and one of the other family refused
        let open =
            |local| crate::io::open("socket:unspec,dgram", &[&remote, local]);
        let sock = UdpSocket::bind("[::1]:0").unwrap();
        let free = sock.local_addr().unwrap().port();
        drop(sock);
        let local = format!("[::1]:{}", free);
        let info = open(&local).unwrap().describe();
        assert_eq!(info.local_port, Some(free));
        assert!(open("127.0.0.1:0").is_err());
    }

    #[test]
    fn test_host_port() {
        for (addr, host, port) in [
            ("h", "h", None),
            ("h:7", "h", Some("7")),
            ("127.0.0.1:http", "127.0.0.1", Some("http")),
            ("[::1]", "::1", None),
            ("[::1]:7", "::1", Some("7")),
            ("[::]:http", "::", Some("http")),
            ("[fe80::1%eth0]:7", "fe80::1%eth0", Some("7")),
            ("[::ffff:127.0.0.1]:7", "::ffff:127.0.0.1", Some("7")),
        ] {
            let got = HostPort::parse(addr).unwrap();
            let host = Some(host);
            assert_eq!(got, HostPort { host, port });
            assert_eq!(got.to_string(), addr);
        }
        for addr in [
            "::1",
            "::1:7",
            "fe80::1%eth0",
            "[::1",
            "[::1]7",
            "[::1]:7:8",
            "[h]:7",
            "[127.0.0.1]:7",
            "[]:7",
            "h:7:8",
        ] {
            let err = HostPort::parse(addr).unwrap_err().to_string();
            assert!(err.contains("[::1]:7000"), "{}: {}", addr, err);
        }
    }

    #[test]
    fn test_protocol() {
        let expected = "no_such_protocol";
        let prot = protocol(expected);
        assert!(prot.is_err());
        if let Err(err) = prot {
            if let ExpectbExecutorError::UnknownProtocol(actual) = err {
                assert_eq!(actual, expected);
            } else {
                panic!("Unexpected Error value {:?}", err);
            }
        }

        let prot = protocol("ip").unwrap();
        assert_eq!(prot, 0);

        let prot = protocol("tcp").unwrap();
        assert_eq!(prot, 6);

        let prot = protocol("rohc").unwrap();
        assert_eq!(prot, 142);
    }
}

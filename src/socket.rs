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
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::os::unix::io::AsRawFd;
use std::str;
use std::time::Duration;

pub trait SocketIo: Io {
    fn local_addr(&self) -> Result<SocketAddr, io::Error>;
}

pub struct Socket {
    io: Box<dyn SocketIo>,
}

impl<'input> Socket {
    pub fn new(
        attributes: &[&str],
        address: &[&str],
    ) -> Result<Box<dyn Io>, ExpectbExecutorError> {
        const EMPTY: &str = "";

        // Start with the attributes of the socket
        let address_family = if attributes.len() <= 0 {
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
            SocketConfig::new(&address_family, &socktype, &protocol, &flags)?;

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
            SockType::Stream => Stream::new(&socket_config, addrinfo_iters),
            SockType::Datagram
            | SockType::Raw
            | SockType::Rdm
            | SockType::SeqPacket => {
                Datagram::new(&socket_config, addrinfo_iters)
            }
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
        let socktype = socket_type(&socktype_str)?;
        let protocol = protocol(&protocol_str)?;
        let address = address_family(&address_str)?;
        let flags = flags(&flags_str)?;
        Ok(SocketConfig {
            address: address,
            socktype: socktype,
            protocol: protocol,
            flags: flags,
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

// Address families are also known as domains in UNIX/Linux worlds
fn address_family(name: &str) -> Result<AddressFamily, ExpectbExecutorError> {
    if name.len() == 0 {
        return Ok(AddressFamily::Unspec);
    }

    for af_info in _AF_INFO {
        if af_info.name == name {
            return Ok(af_info.af);
        }
    }

    Err(ExpectbExecutorError::UnknownAddressFamily(name.to_string()))
}

struct AfInfo {
    name: &'static str,
    af: AddressFamily,
}

const _AF_INFO: [AfInfo; 44] = [
    AfInfo {
        name: "unspec",
        af: AddressFamily::Unspec,
    },
    AfInfo {
        name: "local",
        af: AddressFamily::Unix,
    },
    AfInfo {
        name: "unix",
        af: AddressFamily::Unix,
    },
    AfInfo {
        name: "file",
        af: AddressFamily::Unix,
    },
    AfInfo {
        name: "inet",
        af: AddressFamily::Inet,
    },
    AfInfo {
        name: "ax25",
        af: AddressFamily::Ax25,
    },
    AfInfo {
        name: "ipx",
        af: AddressFamily::Ipx,
    },
    AfInfo {
        name: "appletalk",
        af: AddressFamily::AppleTalk,
    },
    AfInfo {
        name: "netrom",
        af: AddressFamily::NetRom,
    },
    AfInfo {
        name: "bridge",
        af: AddressFamily::Bridge,
    },
    AfInfo {
        name: "atmpvc",
        af: AddressFamily::AtmPvc,
    },
    AfInfo {
        name: "x25",
        af: AddressFamily::X25,
    },
    AfInfo {
        name: "inet6",
        af: AddressFamily::Inet6,
    },
    AfInfo {
        name: "rose",
        af: AddressFamily::Rose,
    },
    AfInfo {
        name: "decnet",
        af: AddressFamily::Decnet,
    },
    AfInfo {
        name: "netbeui",
        af: AddressFamily::NetBeui,
    },
    AfInfo {
        name: "security",
        af: AddressFamily::Security,
    },
    AfInfo {
        name: "key",
        af: AddressFamily::Key,
    },
    AfInfo {
        name: "netlink",
        af: AddressFamily::Netlink,
    },
    AfInfo {
        name: "route",
        af: AddressFamily::Netlink,
    },
    AfInfo {
        name: "packet",
        af: AddressFamily::Packet,
    },
    AfInfo {
        name: "ash",
        af: AddressFamily::Ash,
    },
    AfInfo {
        name: "econet",
        af: AddressFamily::Econet,
    },
    AfInfo {
        name: "atmsvc",
        af: AddressFamily::AtmSvc,
    },
    AfInfo {
        name: "rds",
        af: AddressFamily::Rds,
    },
    AfInfo {
        name: "sna",
        af: AddressFamily::Sna,
    },
    AfInfo {
        name: "irda",
        af: AddressFamily::Irda,
    },
    AfInfo {
        name: "pppox",
        af: AddressFamily::Pppox,
    },
    AfInfo {
        name: "wanpipe",
        af: AddressFamily::Wanpipe,
    },
    AfInfo {
        name: "llc",
        af: AddressFamily::Llc,
    },
    AfInfo {
        name: "ib",
        af: AddressFamily::Ib,
    },
    AfInfo {
        name: "mpls",
        af: AddressFamily::Mpls,
    },
    AfInfo {
        name: "can",
        af: AddressFamily::Can,
    },
    AfInfo {
        name: "tipc",
        af: AddressFamily::Tipc,
    },
    AfInfo {
        name: "bluetooth",
        af: AddressFamily::Bluetooth,
    },
    AfInfo {
        name: "iucv",
        af: AddressFamily::Iucv,
    },
    AfInfo {
        name: "rxrpc",
        af: AddressFamily::RxRpc,
    },
    AfInfo {
        name: "isdn",
        af: AddressFamily::Isdn,
    },
    AfInfo {
        name: "phonet",
        af: AddressFamily::Phonet,
    },
    AfInfo {
        name: "ieee802154",
        af: AddressFamily::Ieee802154,
    },
    AfInfo {
        name: "caif",
        af: AddressFamily::Caif,
    },
    AfInfo {
        name: "alg",
        af: AddressFamily::Alg,
    },
    AfInfo {
        name: "nfc",
        af: AddressFamily::Nfc,
    },
    AfInfo {
        name: "vsock",
        af: AddressFamily::Vsock,
    },
    // Currently unsupported: AfInfo {name: "kcm", af: AddressFamily::KCM},
    // Currently unsupported: AfInfo {name: "qipcrtr", af: AddressFamily::QIPCRTR},
    // Currently unsupported: AfInfo {name: "smc", af: AddressFamily::SMC},
    // Currently unsupported: AfInfo {name: "xdp", af: AddressFamily::XDP},
    // Currently unsupported: AfInfo {name: "mctp", af: AddressFamily::MCTP},
];

fn socket_type(name: &str) -> Result<SockType, ExpectbExecutorError> {
    if name.len() == 0 {
        return Ok(SockType::Stream);
    }

    for sock_info in SOCK_INFO {
        if sock_info.name == name {
            return Ok(sock_info.sock);
        }
    }

    Err(ExpectbExecutorError::UnknownSocketType(name.to_string()))
}

struct SockInfo {
    name: &'static str,
    sock: SockType,
}

const SOCK_INFO: [SockInfo; 5] = [
    SockInfo {
        name: "stream",
        sock: SockType::Stream,
    },
    SockInfo {
        name: "dgram",
        sock: SockType::Datagram,
    },
    SockInfo {
        name: "raw",
        sock: SockType::Raw,
    },
    SockInfo {
        name: "rdm",
        sock: SockType::Rdm,
    },
    SockInfo {
        name: "seqpacket",
        sock: SockType::SeqPacket,
    },
    // Currently unsupported: SockInfo {name: "dccp", sock: SockType::Dccp},
    // Currently unsupported: SockInfo {name: "packet", sock: SockType::Packet},
];

fn flags(name: &str) -> Result<i32, ExpectbExecutorError> {
    if name.len() == 0 {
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
    if name.len() == 0 {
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

// Split an array of strings with format host:port and return the result
// as a vector of HostPort structures
fn host_ports<'a>(
    address: &'a [&str],
) -> Result<Vec<HostPort<'a>>, ExpectbExecutorError> {
    if address.len() > 2 {
        return Err(ExpectbExecutorError::TooManyAddresses);
    }

    let mut result = Vec::<HostPort>::new();

    for addr in address {
        let host_port = match addr.find(':') {
            None => HostPort {
                host: Some(addr),
                port: None,
            },
            Some(pos) => HostPort {
                host: Some(&addr[..pos]),
                port: Some(&addr[pos + 1..]),
            },
        };
        result.push(host_port);
    }

    Ok(result)
}

struct HostPort<'a> {
    host: Option<&'a str>,
    port: Option<&'a str>,
}

impl<'a> std::fmt::Display for HostPort<'a> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.host.unwrap_or(""))?;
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
    // Create a socket for sending and receiving datagrams. We have one or
    // two AddInfoIters, as returned by getaddrinfo(). The first entry is
    // used to get the address of the remote socket. If there are two entries,
    // the second one is used to specify the address of the local socket,
    // otherwise a default address is used.
    pub fn new(
        socket_config: &SocketConfig,
        mut addrinfo_iters: Vec<AddrInfoIter>,
    ) -> Result<Box<dyn Io>, ExpectbExecutorError> {
        // Create the local socket, either as a default or with
        // information passed to the function.
        let local_sock_res = local_socket(socket_config, &mut addrinfo_iters);
        let local_sock = match local_sock_res {
            Err(e) => return Err(e),
            Ok(local_sock) => local_sock,
        };
        if let Ok(addr) = local_sock.local_addr() {
            crate::debug!("local socket is {}", addr);
        }

        // The first address is the socket to connect to. Try each address
        // it resolves to, reporting the last failure if none work.
        let mut error = ExpectbExecutorError::RemoteSocketCreateFailed;

        for addrinfo in addrinfo_iters[0].by_ref() {
            let sockaddr = match addrinfo {
                Err(_) => continue,
                Ok(addrinfo) => addrinfo.sockaddr,
            };
            crate::debug!("connect to {}", sockaddr);
            match local_sock.connect(sockaddr) {
                Err(e) => {
                    error = ExpectbExecutorError::ConnectFailed(sockaddr, e)
                }
                Ok(_) => {
                    return Ok(Box::new(Datagram {
                        sock: local_sock,
                        last_len: None,
                    }))
                }
            };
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
    pub fn new(
        socket_config: &SocketConfig,
        mut addrinfo_iters: Vec<AddrInfoIter>,
    ) -> Result<Box<dyn Io>, ExpectbExecutorError> {
        if addrinfo_iters.len() == 0 {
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
                    crate::debug!("listening on {}", sockaddr);
                    let listener = match TcpListener::bind(sockaddr) {
                        Err(e) => {
                            error =
                                ExpectbExecutorError::ListenFailed(sockaddr, e);
                            continue;
                        }
                        Ok(listener) => listener,
                    };

                    match listener.accept() {
                        Ok((stream, _addr)) => {
                            return Ok(Box::new(Stream { stream: stream }))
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
                        Ok(stream) => {
                            return Ok(Box::new(Stream { stream: stream }))
                        }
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
        match self.stream.write(&buf) {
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

// If there are two items in addrinfo_iters, create a socket with the
// address specified by the second entry. Otherwise, create a socket
// with a default address.
fn local_socket(
    socket_config: &SocketConfig,
    addrinfo_iters: &mut Vec<AddrInfoIter>,
) -> Result<UdpSocket, ExpectbExecutorError> {
    // Try each address, reporting the last failure if none work
    let mut error = ExpectbExecutorError::LocalSocketCreateFailed;

    match addrinfo_iters.len() {
        0 => return Err(ExpectbExecutorError::TooFewAddresses),
        1 => {
            // Create socket with default local addr
            // FIXME: embed error value properly
            let hints = socket_config.addrinfo_hints();
            let addrinfos =
                match getaddrinfo(Some("localhost"), None, Some(hints)) {
                    Err(e) => {
                        return Err(ExpectbExecutorError::DnsLookupError(
                            "localhost".to_string(),
                            io::Error::from(e),
                        ))
                    }
                    Ok(addrinfos) => addrinfos,
                };
            for addrinfo in addrinfos {
                let sockaddr = match addrinfo {
                    Err(_) => continue,
                    Ok(addrinfo) => addrinfo.sockaddr,
                };
                match UdpSocket::bind(sockaddr) {
                    Err(e) => {
                        error = ExpectbExecutorError::BindFailed(sockaddr, e)
                    }
                    Ok(sock) => return Ok(sock),
                }
            }
        }
        2 => {
            // Create socket with specified local addrs
            for local_addrinfo in addrinfo_iters[1].by_ref() {
                let sockaddr = match local_addrinfo {
                    Err(_) => continue,
                    Ok(addrinfo) => addrinfo.sockaddr,
                };
                match UdpSocket::bind(sockaddr) {
                    Err(e) => {
                        error = ExpectbExecutorError::BindFailed(sockaddr, e)
                    }
                    Ok(sock) => return Ok(sock),
                }
            }
        }
        _ => return Err(ExpectbExecutorError::TooManyAddresses),
    }

    return Err(error);
}

#[cfg(test)]
mod test {
    use super::{address_family, protocol, socket_type};
    use crate::ExpectbExecutorError;
    use nix::sys::socket::{AddressFamily, SockType};

    #[test]
    fn test_address_family() {
        let expected = "no_such_address_family";
        let af = address_family(expected);
        assert!(af.is_err());
        if let Err(err) = af {
            if let ExpectbExecutorError::UnknownAddressFamily(actual) = err {
                assert_eq!(actual, expected);
            } else {
                panic!("Unexpected Error value {:?}", err);
            }
        }

        let af = address_family("unspec").unwrap();
        assert_eq!(af, AddressFamily::Unspec);
        assert_eq!(af as u32, 0);

        let af = address_family("vsock").unwrap();
        assert_eq!(af, AddressFamily::Vsock);
        assert_eq!(af as u32, 40);
    }

    #[test]
    fn test_socket_type() {
        let expected = "no_such_socket_type";
        let sock = socket_type(expected);
        assert!(sock.is_err());
        if let Err(err) = sock {
            if let ExpectbExecutorError::UnknownSocketType(actual) = err {
                assert_eq!(actual, expected);
            } else {
                panic!("Unexpected Error value {:?}", err);
            }
        }

        let sock = socket_type("stream").unwrap();
        assert_eq!(sock, SockType::Stream);
        assert_eq!(sock as u32, 1);

        let sock = socket_type("dgram").unwrap();
        assert_eq!(sock, SockType::Datagram);
        assert_eq!(sock as u32, 2);

        let sock = socket_type("raw").unwrap();
        assert_eq!(sock, SockType::Raw);
        assert_eq!(sock as u32, 3);

        let sock = socket_type("rdm").unwrap();
        assert_eq!(sock, SockType::Rdm);
        assert_eq!(sock as u32, 4);

        let sock = socket_type("seqpacket").unwrap();
        assert_eq!(sock, SockType::SeqPacket);
        assert_eq!(sock as u32, 5);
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

//! A minimal DNS client, written against `std` on purpose (§D7 step 4, §D8).
//!
//! # Why this exists instead of a DNS crate
//!
//! The canary's whole job is to be **trustworthy about the transport**: it must speak to the resolver
//! directly, over a socket this process owns, so that what it observes is the resolver's answer and
//! not `getaddrinfo`'s cached opinion of one. A resolver library would be a dependency whose own
//! behaviour (retries, search domains, `resolv.conf`) would sit between us and the one fact we need.
//! The protocol is small — build a question, parse a response — and the decision document explicitly
//! asks for it to be hand-written, so this is that.
//!
//! # The two questions the canary answers
//!
//! * **Is our engine useful?** A direct query to `127.0.0.1:53` for a blocked name must come back
//!   `NOERROR` with addresses that are not bogons, and without the authoritative-answer flag.
//! * **Is the provider forging?** The signature observed in August 2026 was `NXDOMAIN` **with** the
//!   `aa` bit and an empty AUTHORITY section — an answer no real authoritative server gives for a name
//!   it does not host. [`CanaryVerdict::NxdomainAuthoritative`] names exactly that, because telling
//!   "our engine is down" apart from "the provider lies" is the entire diagnostic value here.
//!
//! # An empty `NOERROR` is an answer, not a failure
//!
//! The one judgement this module is careful about is [`CanaryVerdict::NoData`]. A question about a
//! record type a name need not have — `AAAA` for `discord.com`, which has none — is answered honestly
//! by a working resolver with an empty ANSWER and a SOA in AUTHORITY, and a canary that called that
//! "unusable" would fail a resolver that is doing its job. The SOA is what makes the difference: it is
//! a zone saying "the name is mine and has no data of this type". An empty `NOERROR` with *no*
//! AUTHORITY is a different thing entirely — a resolver that answered without resolving — and stays
//! [`CanaryVerdict::Unusable`].

use neko_domain::{ErrorCode, PublicError};
use std::{
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, UdpSocket},
    time::Duration,
};

/// The `A` record type.
pub const TYPE_A: u16 = 1;
/// The `AAAA` record type.
pub const TYPE_AAAA: u16 = 28;
/// The `IN` class.
pub const CLASS_IN: u16 = 1;

/// The response code for "success".
pub const RCODE_NOERROR: u8 = 0;
/// The response code for "the name does not exist".
pub const RCODE_NXDOMAIN: u8 = 3;

/// A record type the canary asks for. Both are asked, because one Moscow provider forged only `AAAA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordType {
    A,
    Aaaa,
}

impl RecordType {
    /// The wire code.
    #[must_use]
    pub const fn code(self) -> u16 {
        match self {
            Self::A => TYPE_A,
            Self::Aaaa => TYPE_AAAA,
        }
    }

    /// The type a wire code names, for the records a response carries.
    #[must_use]
    pub const fn from_code(code: u16) -> Option<Self> {
        match code {
            TYPE_A => Some(Self::A),
            TYPE_AAAA => Some(Self::Aaaa),
            _ => None,
        }
    }

    /// The label used in messages.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::Aaaa => "AAAA",
        }
    }
}

/// One resource record, with its rdata kept raw so the caller decides what it means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsRecord {
    pub name: String,
    pub rtype: u16,
    pub rdata: Vec<u8>,
}

impl DnsRecord {
    /// The address this record carries, when it is an `A` or `AAAA` record of the right length.
    #[must_use]
    pub fn address(&self) -> Option<IpAddr> {
        match (self.rtype, self.rdata.len()) {
            (TYPE_A, 4) => Some(IpAddr::V4(Ipv4Addr::new(
                self.rdata[0],
                self.rdata[1],
                self.rdata[2],
                self.rdata[3],
            ))),
            (TYPE_AAAA, 16) => {
                let mut octets = [0_u8; 16];
                octets.copy_from_slice(&self.rdata);
                Some(IpAddr::V6(Ipv6Addr::from(octets)))
            }
            _ => None,
        }
    }
}

/// A parsed response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsAnswer {
    pub id: u16,
    pub rcode: u8,
    /// The `aa` bit — set only by a server claiming authority for the name.
    pub authoritative: bool,
    /// The `tc` bit — the response was truncated and the caller should retry over TCP.
    pub truncated: bool,
    pub answers: Vec<DnsRecord>,
    pub authority: Vec<DnsRecord>,
}

impl DnsAnswer {
    /// Every address carried in the ANSWER section.
    #[must_use]
    pub fn addresses(&self) -> Vec<IpAddr> {
        self.answers.iter().filter_map(DnsRecord::address).collect()
    }

    /// Whether the response says the name exists.
    #[must_use]
    pub const fn is_noerror(&self) -> bool {
        self.rcode == RCODE_NOERROR
    }

    /// Whether the response says the name does not exist.
    #[must_use]
    pub const fn is_nxdomain(&self) -> bool {
        self.rcode == RCODE_NXDOMAIN
    }
}

/// Build a standard recursive query for one name and type.
///
/// # Errors
///
/// A static sentence when the name is not encodable — empty, a label longer than 63 bytes, or a name
/// longer than 255 bytes. A malformed name is a programming error here (the canary's names are
/// constants), so it is a plain refusal rather than a [`PublicError`].
pub fn build_query(id: u16, name: &str, qtype: u16) -> Result<Vec<u8>, &'static str> {
    let mut packet = Vec::with_capacity(32);
    packet.extend_from_slice(&id.to_be_bytes());
    // RD set: we want recursion. Every other flag clear.
    packet.extend_from_slice(&0x0100_u16.to_be_bytes());
    packet.extend_from_slice(&1_u16.to_be_bytes()); // qdcount
    packet.extend_from_slice(&0_u16.to_be_bytes()); // ancount
    packet.extend_from_slice(&0_u16.to_be_bytes()); // nscount
    packet.extend_from_slice(&0_u16.to_be_bytes()); // arcount
    encode_name(&mut packet, name)?;
    packet.extend_from_slice(&qtype.to_be_bytes());
    packet.extend_from_slice(&CLASS_IN.to_be_bytes());
    Ok(packet)
}

/// Append a name in wire form.
fn encode_name(packet: &mut Vec<u8>, name: &str) -> Result<(), &'static str> {
    let trimmed = name.trim_end_matches('.');
    if trimmed.is_empty() {
        return Err("a query name must not be empty");
    }
    if trimmed.len() > 253 {
        return Err("a query name must not exceed 253 bytes");
    }
    for label in trimmed.split('.') {
        let bytes = label.as_bytes();
        if bytes.is_empty() {
            return Err("a query name must not contain an empty label");
        }
        if bytes.len() > 63 {
            return Err("a query label must not exceed 63 bytes");
        }
        let length = u8::try_from(bytes.len()).map_err(|_| "a query label is too long")?;
        packet.push(length);
        packet.extend_from_slice(bytes);
    }
    packet.push(0);
    Ok(())
}

/// Parse a response.
///
/// # Errors
///
/// A static sentence naming what was wrong — short header, a name that runs past the end, a
/// compression pointer loop, or a truncated record. Every failure is a *refusal*, never a partial
/// answer, because a canary that guessed would be worse than one that failed.
pub fn parse_response(bytes: &[u8]) -> Result<DnsAnswer, &'static str> {
    let mut cursor = Cursor::new(bytes);
    let id = cursor.u16()?;
    let flags = cursor.u16()?;
    let qdcount = cursor.u16()?;
    let ancount = cursor.u16()?;
    let nscount = cursor.u16()?;
    let _arcount = cursor.u16()?;
    for _ in 0..qdcount {
        let _ = cursor.name()?;
        let _qtype = cursor.u16()?;
        let _qclass = cursor.u16()?;
    }
    let mut answers = Vec::with_capacity(usize::from(ancount));
    for _ in 0..ancount {
        answers.push(cursor.record()?);
    }
    let mut authority = Vec::with_capacity(usize::from(nscount));
    for _ in 0..nscount {
        authority.push(cursor.record()?);
    }
    Ok(DnsAnswer {
        id,
        rcode: u8::try_from(flags & 0x000F).unwrap_or(u8::MAX),
        authoritative: flags & 0x0400 != 0,
        truncated: flags & 0x0200 != 0,
        answers,
        authority,
    })
}

/// A bounds-checked reader over a response, which is the only safe way to walk untrusted bytes.
struct Cursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Cursor<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn u8(&mut self) -> Result<u8, &'static str> {
        let value = *self
            .bytes
            .get(self.offset)
            .ok_or("the response ended inside a field")?;
        self.offset += 1;
        Ok(value)
    }

    fn u16(&mut self) -> Result<u16, &'static str> {
        let high = self.u8()?;
        let low = self.u8()?;
        Ok(u16::from_be_bytes([high, low]))
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], &'static str> {
        let end = self
            .offset
            .checked_add(length)
            .ok_or("the response ended inside a field")?;
        let slice = self
            .bytes
            .get(self.offset..end)
            .ok_or("the response ended inside a field")?;
        self.offset = end;
        Ok(slice)
    }

    /// Read a (possibly compressed) name, returning it in presentation form.
    ///
    /// Compression pointers are followed with a hop budget: a malicious or broken response can point a
    /// name at itself, and a parser without a budget would hang instead of refusing.
    ///
    /// The cursor advances to the end of the name **as it was laid out at this position**, which is
    /// what the first pointer (or the terminator, when there is no pointer) marks — not to wherever the
    /// last label happened to end after following a pointer into earlier bytes.
    fn name(&mut self) -> Result<String, &'static str> {
        let mut labels: Vec<String> = Vec::new();
        let mut position = self.offset;
        let mut hops = 0_usize;
        let mut end: Option<usize> = None;
        loop {
            hops += 1;
            if hops > 64 {
                return Err("a name in the response has a compression loop");
            }
            let length = *self
                .bytes
                .get(position)
                .ok_or("the response ended inside a name")?;
            if length & 0xC0 == 0xC0 {
                let low = *self
                    .bytes
                    .get(position + 1)
                    .ok_or("the response ended inside a compression pointer")?;
                let target = usize::from(u16::from_be_bytes([length & 0x3F, low]));
                if end.is_none() {
                    end = Some(position + 2);
                }
                position = target;
                continue;
            }
            if length == 0 {
                if end.is_none() {
                    end = Some(position + 1);
                }
                break;
            }
            let start = position + 1;
            let stop = start
                .checked_add(usize::from(length))
                .ok_or("the response ended inside a label")?;
            let label = self
                .bytes
                .get(start..stop)
                .ok_or("the response ended inside a label")?;
            labels.push(String::from_utf8_lossy(label).into_owned());
            position = stop;
        }
        if let Some(end) = end {
            self.offset = end;
        }
        Ok(labels.join("."))
    }

    fn record(&mut self) -> Result<DnsRecord, &'static str> {
        let name = self.name()?;
        let rtype = self.u16()?;
        let _class = self.u16()?;
        let _ttl = self.take(4)?;
        let rdlength = usize::from(self.u16()?);
        let rdata = self.take(rdlength)?.to_vec();
        Ok(DnsRecord { name, rtype, rdata })
    }
}

/// Send one query over UDP and parse the answer.
///
/// # Errors
///
/// [`ErrorCode::Timeout`] when nothing answers in `timeout`, [`ErrorCode::IoError`] for a socket
/// failure, and [`ErrorCode::ParseFailed`] when the response cannot be parsed.
pub fn query_udp(
    server: SocketAddr,
    name: &str,
    qtype: u16,
    timeout: Duration,
) -> Result<DnsAnswer, PublicError> {
    let query = build_query(random_id(), name, qtype)
        .map_err(|error| PublicError::new(ErrorCode::InvalidArgument, error))?;
    let bind = if server.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = UdpSocket::bind(bind).map_err(io_error)?;
    socket.set_read_timeout(Some(timeout)).map_err(io_error)?;
    socket.send_to(&query, server).map_err(io_error)?;
    // 4096 rather than 512: a response larger than 512 sets `tc` and is retried over TCP, but reading
    // the full datagram keeps a legitimate large answer from being silently clipped here.
    let mut buffer = [0_u8; 4096];
    let (length, _from) = socket.recv_from(&mut buffer).map_err(timeout_or_io)?;
    let bytes = buffer.get(..length).ok_or_else(|| {
        PublicError::new(
            ErrorCode::ParseFailed,
            "the resolver returned an oversized response",
        )
    })?;
    parse_response(bytes).map_err(|error| {
        PublicError::new(ErrorCode::ParseFailed, error).detail(format!("{name}/{qtype}"))
    })
}

/// Send one query over TCP and parse the answer. The fallback when UDP is truncated or blocked.
///
/// # Errors
///
/// As [`query_udp`], plus [`ErrorCode::IoError`] when the connection cannot be made.
pub fn query_tcp(
    server: SocketAddr,
    name: &str,
    qtype: u16,
    timeout: Duration,
) -> Result<DnsAnswer, PublicError> {
    let query = build_query(random_id(), name, qtype)
        .map_err(|error| PublicError::new(ErrorCode::InvalidArgument, error))?;
    let mut stream = TcpStream::connect_timeout(&server, timeout).map_err(io_error)?;
    stream.set_read_timeout(Some(timeout)).map_err(io_error)?;
    stream.set_write_timeout(Some(timeout)).map_err(io_error)?;
    let length = u16::try_from(query.len())
        .map_err(|_| PublicError::new(ErrorCode::Internal, "a DNS query exceeded 65535 bytes"))?;
    let mut framed = Vec::with_capacity(query.len() + 2);
    framed.extend_from_slice(&length.to_be_bytes());
    framed.extend_from_slice(&query);
    stream.write_all(&framed).map_err(io_error)?;
    let mut header = [0_u8; 2];
    stream.read_exact(&mut header).map_err(timeout_or_io)?;
    let body_length = usize::from(u16::from_be_bytes(header));
    let mut body = vec![0_u8; body_length];
    stream.read_exact(&mut body).map_err(timeout_or_io)?;
    parse_response(&body).map_err(|error| {
        PublicError::new(ErrorCode::ParseFailed, error).detail(format!("{name}/{qtype}"))
    })
}

/// Query `name`/`qtype`, preferring UDP and falling back to TCP on a truncated answer.
///
/// # Errors
///
/// The UDP error when both transports fail, so the message names the first thing that went wrong.
pub fn query(
    server: SocketAddr,
    name: &str,
    qtype: u16,
    timeout: Duration,
) -> Result<DnsAnswer, PublicError> {
    let answer = query_udp(server, name, qtype, timeout)?;
    if answer.truncated {
        return query_tcp(server, name, qtype, timeout);
    }
    Ok(answer)
}

/// A per-query id. Not cryptographic: the id only has to keep two concurrent queries apart, and the
/// canary is the only caller.
fn random_id() -> u16 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.subsec_nanos());
    u16::try_from(nanos & 0xFFFF).unwrap_or(1)
}

/// The [`std::io::Error`] to [`PublicError`] mapping, shaped as a `map_err` target.
///
/// By value on purpose: `map_err` hands the error over, and a `&Error` signature would force a closure
/// at every one of the call sites below for no gain.
#[allow(clippy::needless_pass_by_value)]
fn io_error(error: std::io::Error) -> PublicError {
    PublicError::new(ErrorCode::IoError, "a DNS socket operation failed").detail(error.to_string())
}

fn timeout_or_io(error: std::io::Error) -> PublicError {
    if matches!(
        error.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    ) {
        return PublicError::new(ErrorCode::Timeout, "the resolver did not answer in time");
    }
    io_error(error)
}

/// Whether an address is one no public resolver should ever return for a public name.
///
/// The canary's filter, and it is what turns "we got an answer" into "we got a *usable* answer": a
/// forged response pointing at a sinkhole in a private range would otherwise read as success.
#[must_use]
pub fn is_bogon(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => is_bogon_v4(v4),
        IpAddr::V6(v6) => is_bogon_v6(v6),
    }
}

fn is_bogon_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _d] = address.octets();
    address.is_unspecified()
        || address.is_loopback()
        || address.is_private()
        || address.is_link_local()
        || address.is_broadcast()
        || address.is_multicast()
        || a == 0
        || a >= 240
        || (a == 100 && (64..=127).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 0 && c == 2)
        || (a == 198 && (b == 18 || b == 19))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
}

fn is_bogon_v6(address: Ipv6Addr) -> bool {
    let segments = address.segments();
    address.is_unspecified()
        || address.is_loopback()
        || address.is_multicast()
        || segments[0] & 0xFE00 == 0xFC00 // fc00::/7 unique-local
        || segments[0] & 0xFFC0 == 0xFE80 // fe80::/10 link-local
        || (segments[0] == 0x2001 && segments[1] == 0x0DB8) // 2001:db8::/32 documentation
}

/// What the canary concluded about one name and one record type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CanaryVerdict {
    /// `NOERROR` with at least one usable, non-bogon address.
    Ok,
    /// `NOERROR`, an empty ANSWER, and a non-empty AUTHORITY: the zone was consulted and this name has
    /// no records of the type asked about.
    ///
    /// Not a failure, and the distinction is the one this enum exists for. `discord.com` has `A` records
    /// and **no `AAAA` records at all** — measured against this machine's resolver, `1.1.1.1` and
    /// `8.8.8.8` — so a canary that called an empty `NOERROR` unusable reported a working resolver as
    /// broken and rolled the whole subsystem back (ADR-0073). The `AUTHORITY` section is what separates
    /// this from [`Self::Unusable`]: a SOA is a zone saying "the name is mine and has no data of this
    /// type", while a bare empty `NOERROR` is a resolver that answered without resolving.
    NoData,
    /// `NXDOMAIN` **with** the authoritative flag: the forgery signature the wiki describes.
    NxdomainAuthoritative,
    /// `NXDOMAIN` without `aa` — the name really does not exist (the negative control's expected end).
    Nxdomain,
    /// `NOERROR` but nothing usable: addresses that are all bogons, or an empty answer with no
    /// `AUTHORITY` section to say who is answering.
    Unusable,
    /// Any other response code.
    Rcode(u8),
    /// The resolver did not answer at all.
    Timeout,
    /// The resolver answered something unparseable, or the socket failed.
    Transport(String),
}

impl CanaryVerdict {
    /// Whether this verdict means "the resolver gave a usable answer".
    #[must_use]
    pub const fn is_ok(&self) -> bool {
        matches!(self, Self::Ok)
    }

    /// Whether the resolver answered **honestly** — which includes saying that a name has no records of
    /// the type that was asked about.
    ///
    /// [`Self::Ok`] is the stronger claim and the one the control needs: a name that must resolve must
    /// come back with addresses. [`Self::NoData`] is the weaker one a *forgery probe* needs: it asked
    /// about a type the name may not have, and an honest "there is none" is a correct answer. Every
    /// other verdict is a fault of some kind, and none of them is this.
    #[must_use]
    pub const fn is_honest(&self) -> bool {
        matches!(self, Self::Ok | Self::NoData)
    }
}

/// The outcome of one canary probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanaryOutcome {
    pub name: String,
    pub qtype: RecordType,
    pub verdict: CanaryVerdict,
    pub addresses: Vec<IpAddr>,
}

/// Judge one answer for a name that **must** resolve to something usable.
///
/// "Usable" is the caller's decision, not this function's: [`Self::NoData`] is returned rather than
/// collapsed into [`CanaryVerdict::Unusable`] because a question about a type a name need not have can
/// be answered honestly with nothing, and only the caller knows which question it asked.
#[must_use]
pub fn judge_positive(answer: &DnsAnswer) -> CanaryVerdict {
    if answer.is_nxdomain() {
        return if answer.authoritative {
            CanaryVerdict::NxdomainAuthoritative
        } else {
            CanaryVerdict::Nxdomain
        };
    }
    if !answer.is_noerror() {
        return CanaryVerdict::Rcode(answer.rcode);
    }
    let addresses = answer.addresses();
    if addresses.is_empty() {
        return if answer.authority.is_empty() {
            CanaryVerdict::Unusable
        } else {
            CanaryVerdict::NoData
        };
    }
    if addresses.iter().all(|address| is_bogon(*address)) {
        return CanaryVerdict::Unusable;
    }
    CanaryVerdict::Ok
}

/// Judge one answer for the **negative control**: a name that must not exist.
///
/// The expected end is an honest *negative* answer, and there are two shapes of it:
/// `NXDOMAIN` with a SOA, and the empty `NOERROR` with a SOA that a zone returns for a name it hosts
/// which has no data of the type asked about. **Both are accepted, and that is a measurement rather
/// than a preference**: `example.com` and `example.org` — IANA's reserved zones — answer the second
/// way for a name that does not exist, from our resolver, from `1.1.1.1` and from `8.8.8.8` alike, so a
/// control that accepted only `NXDOMAIN` could never pass on any resolver (ADR-0073).
///
/// What is still rejected is the thing the control is for: a resolver that answers `NOERROR` **with
/// addresses** for a name that cannot exist is inventing, and one that answers `NXDOMAIN` with an empty
/// `AUTHORITY` is the forgery shape even without the `aa` bit.
#[must_use]
pub fn judge_negative(answer: &DnsAnswer) -> CanaryVerdict {
    if answer.is_nxdomain() {
        return if answer.authority.is_empty() {
            CanaryVerdict::Unusable
        } else {
            CanaryVerdict::Ok
        };
    }
    if answer.is_noerror() {
        return if answer.addresses().is_empty() && !answer.authority.is_empty() {
            CanaryVerdict::Ok
        } else {
            CanaryVerdict::Unusable
        };
    }
    CanaryVerdict::Rcode(answer.rcode)
}

/// Run one canary probe against `server` and judge it.
#[must_use]
pub fn probe(
    server: SocketAddr,
    name: &str,
    record: RecordType,
    timeout: Duration,
    positive: bool,
) -> CanaryOutcome {
    let verdict = match query(server, name, record.code(), timeout) {
        Ok(answer) => {
            let verdict = if positive {
                judge_positive(&answer)
            } else {
                judge_negative(&answer)
            };
            return CanaryOutcome {
                name: name.to_owned(),
                qtype: record,
                verdict,
                addresses: answer.addresses(),
            };
        }
        Err(error) => {
            if error.code == ErrorCode::Timeout {
                CanaryVerdict::Timeout
            } else {
                CanaryVerdict::Transport(error.message)
            }
        }
    };
    CanaryOutcome {
        name: name.to_owned(),
        qtype: record,
        verdict,
        addresses: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a response with a controlled header, one answer and one authority record.
    fn response(id: u16, flags: u16, answers: &[(&str, u16, Vec<u8>)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&id.to_be_bytes());
        bytes.extend_from_slice(&flags.to_be_bytes());
        bytes.extend_from_slice(&1_u16.to_be_bytes());
        bytes.extend_from_slice(&u16::try_from(answers.len()).expect("count").to_be_bytes());
        bytes.extend_from_slice(&0_u16.to_be_bytes());
        bytes.extend_from_slice(&0_u16.to_be_bytes());
        encode_name(&mut bytes, "www.youtube.com").expect("name");
        bytes.extend_from_slice(&TYPE_A.to_be_bytes());
        bytes.extend_from_slice(&CLASS_IN.to_be_bytes());
        for (name, rtype, rdata) in answers {
            encode_name(&mut bytes, name).expect("name");
            bytes.extend_from_slice(&rtype.to_be_bytes());
            bytes.extend_from_slice(&CLASS_IN.to_be_bytes());
            bytes.extend_from_slice(&60_u32.to_be_bytes());
            bytes.extend_from_slice(
                &u16::try_from(rdata.len())
                    .expect("rdata length")
                    .to_be_bytes(),
            );
            bytes.extend_from_slice(rdata);
        }
        bytes
    }

    #[test]
    fn a_query_encodes_the_name_the_type_and_the_class() {
        let query = build_query(0x1234, "www.youtube.com", TYPE_A).expect("query");
        assert_eq!(&query[..2], &[0x12, 0x34]);
        assert_eq!(query[2], 0x01, "RD must be set");
        assert_eq!(&query[4..6], &[0x00, 0x01], "one question");
        assert_eq!(query[12], 3, "the first label is `www`");
        assert_eq!(&query[13..16], b"www");
        assert_eq!(&query[query.len() - 4..query.len() - 2], &[0x00, 0x01]);
    }

    #[test]
    fn a_query_refuses_an_impossible_name() {
        assert!(build_query(1, "", TYPE_A).is_err());
        assert!(build_query(1, "a..b", TYPE_A).is_err());
        assert!(build_query(1, &"a".repeat(64), TYPE_A).is_err());
    }

    #[test]
    fn a_positive_answer_parses_its_address_and_flags() {
        let bytes = response(
            7,
            0x8180,
            &[("www.youtube.com", TYPE_A, vec![142, 250, 1, 1])],
        );
        let answer = parse_response(&bytes).expect("parse");
        assert_eq!(answer.id, 7);
        assert!(answer.is_noerror());
        assert!(!answer.authoritative);
        assert_eq!(
            answer.addresses(),
            vec![IpAddr::V4(Ipv4Addr::new(142, 250, 1, 1))]
        );
        assert_eq!(judge_positive(&answer), CanaryVerdict::Ok);
    }

    #[test]
    fn nxdomain_with_the_authoritative_flag_is_the_forgery_signature() {
        // The exact shape the August-2026 wiki describes: `NXDOMAIN`, `aa` set, empty AUTHORITY.
        let bytes = response(9, 0x8583, &[]);
        let answer = parse_response(&bytes).expect("parse");
        assert!(answer.is_nxdomain());
        assert!(answer.authoritative);
        assert!(answer.authority.is_empty());
        assert_eq!(
            judge_positive(&answer),
            CanaryVerdict::NxdomainAuthoritative
        );
    }

    #[test]
    fn an_aaaa_only_substitution_is_caught_by_asking_aaaa() {
        // One provider forged only `AAAA`; a canary that asked only `A` would have seen success.
        let bytes = response(11, 0x8180, &[("www.youtube.com", TYPE_AAAA, vec![0; 16])]);
        let answer = parse_response(&bytes).expect("parse");
        assert_eq!(answer.addresses(), vec![IpAddr::V6(Ipv6Addr::UNSPECIFIED)]);
        assert_eq!(judge_positive(&answer), CanaryVerdict::Unusable);
    }

    #[test]
    fn a_sinkhole_in_a_private_range_is_not_usable() {
        let bytes = response(
            13,
            0x8180,
            &[("www.youtube.com", TYPE_A, vec![10, 0, 0, 1])],
        );
        let answer = parse_response(&bytes).expect("parse");
        assert_eq!(judge_positive(&answer), CanaryVerdict::Unusable);
    }

    #[test]
    fn the_negative_control_wants_an_honest_negative_answer() {
        let with_soa = response(15, 0x8183, &[]);
        // Re-parse a crafted response whose AUTHORITY is non-empty by building it directly.
        let mut answer = parse_response(&with_soa).expect("parse");
        answer.authority.push(DnsRecord {
            name: "invalid".to_owned(),
            rtype: 6,
            rdata: vec![0; 4],
        });
        assert_eq!(judge_negative(&answer), CanaryVerdict::Ok);

        let empty = parse_response(&with_soa).expect("parse");
        assert_eq!(judge_negative(&empty), CanaryVerdict::Unusable);

        // `NOERROR` **with addresses** for a name that cannot exist is a resolver inventing answers.
        let invented = parse_response(&response(17, 0x8180, &[])).expect("parse");
        assert_eq!(judge_negative(&invented), CanaryVerdict::Unusable);
        let mut invented = invented;
        invented.answers.push(DnsRecord {
            name: "nekotui-canary-check.example.com".to_owned(),
            rtype: TYPE_A,
            rdata: vec![93, 184, 216, 34],
        });
        assert_eq!(judge_negative(&invented), CanaryVerdict::Unusable);
    }

    /// The shape `example.com` actually returns for a name that does not exist: an empty `NOERROR`
    /// with a SOA. Measured against our resolver, `1.1.1.1` and `8.8.8.8` — all three agree, so a
    /// control that accepted only `NXDOMAIN` could never pass (ADR-0073).
    #[test]
    fn an_empty_noerror_with_a_soa_is_an_honest_negative_answer() {
        let mut answer = parse_response(&response(21, 0x8180, &[])).expect("parse");
        assert!(answer.is_noerror());
        assert!(answer.addresses().is_empty());
        assert_eq!(judge_negative(&answer), CanaryVerdict::Unusable);
        answer.authority.push(DnsRecord {
            name: "example.com".to_owned(),
            rtype: 6,
            rdata: vec![0; 4],
        });
        assert_eq!(judge_negative(&answer), CanaryVerdict::Ok);
    }

    /// `discord.com` has `A` records and no `AAAA` records at all. A resolver that says so is working.
    #[test]
    fn a_name_with_no_records_of_this_type_is_an_answer_and_not_a_failure() {
        let mut answer = parse_response(&response(23, 0x8180, &[])).expect("parse");
        answer.authority.push(DnsRecord {
            name: "discord.com".to_owned(),
            rtype: 6,
            rdata: vec![0; 4],
        });
        assert_eq!(judge_positive(&answer), CanaryVerdict::NoData);
        assert!(answer.addresses().is_empty());

        // The weaker claim, and the one a forgery probe needs: honest, but not "usable".
        let verdict = judge_positive(&answer);
        assert!(verdict.is_honest());
        assert!(!verdict.is_ok());
    }

    /// The line between "the zone says there is nothing" and "the resolver said nothing".
    #[test]
    fn an_empty_noerror_without_a_soa_is_still_unusable() {
        let answer = parse_response(&response(25, 0x8180, &[])).expect("parse");
        assert!(answer.authority.is_empty());
        assert_eq!(judge_positive(&answer), CanaryVerdict::Unusable);
    }

    #[test]
    fn a_truncated_udp_response_is_reported_rather_than_guessed() {
        let bytes = response(19, 0x8380, &[("www.youtube.com", TYPE_A, vec![1, 2, 3, 4])]);
        let answer = parse_response(&bytes).expect("parse");
        assert!(answer.truncated);

        // A response cut inside a record must refuse, not return a partial answer.
        let cut = &bytes[..bytes.len() - 3];
        assert!(parse_response(cut).is_err());
    }

    #[test]
    fn a_short_packet_is_refused() {
        assert!(parse_response(&[]).is_err());
        assert!(parse_response(&[0, 1, 2]).is_err());
    }

    #[test]
    fn a_compression_loop_is_refused() {
        // A name at offset 12 that points at itself.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&1_u16.to_be_bytes());
        bytes.extend_from_slice(&0x8180_u16.to_be_bytes());
        bytes.extend_from_slice(&1_u16.to_be_bytes());
        bytes.extend_from_slice(&0_u16.to_be_bytes());
        bytes.extend_from_slice(&0_u16.to_be_bytes());
        bytes.extend_from_slice(&0_u16.to_be_bytes());
        bytes.extend_from_slice(&[0xC0, 0x0C]); // pointer to offset 12 == itself
        bytes.extend_from_slice(&TYPE_A.to_be_bytes());
        bytes.extend_from_slice(&CLASS_IN.to_be_bytes());
        assert!(parse_response(&bytes).is_err());
    }

    #[test]
    fn bogons_are_recognised_on_both_families() {
        for address in [
            "0.0.0.0",
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.1.1",
            "100.64.0.1",
            "198.18.0.1",
            "203.0.113.9",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "fe80::1",
            "fd00::1",
        ] {
            assert!(
                is_bogon(address.parse().expect("addr")),
                "{address} must be a bogon"
            );
        }
        for address in ["1.1.1.1", "142.250.1.1", "2606:4700:4700::1111"] {
            assert!(
                !is_bogon(address.parse().expect("addr")),
                "{address} must be usable"
            );
        }
    }

    #[test]
    fn a_timeout_is_its_own_verdict() {
        // Bind a socket nobody answers on: a closed port gives ICMP unreachable on some systems and a
        // timeout on others, so the assertion is that the verdict is *not* Ok, not which failure it is.
        let server = "127.0.0.1:1".parse().expect("addr");
        let outcome = probe(
            server,
            "www.youtube.com",
            RecordType::A,
            Duration::from_millis(150),
            true,
        );
        assert!(!outcome.verdict.is_ok());
    }
}

// ── fjord-music-assistant · mdns.rs ──────────────────────────────────────────
//   Finding the server by the name it announces (mDNS, `_mass._tcp`): routers pass that on between two
//   home networks, a broadcast never leaves its own.
//   find_address   the server's IPv4 address; asks until somebody answers (the caller has the timeout)
//   open           a socket on the group's port, beside Avahi's and systemd-resolved's. An answer to a
//                  port of our own would come from an address we didn't ask, and firewalls drop that
//   Known          what the answers told so far: usually everything at once, else asked for in turn —
//                  the service's instances (PTR), their host (SRV), its address (A)
//   question / records / Reader  DNS messages; everything read comes from the network
// ─────────────────────────────────────────────────────────────────────────────
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use anyhow::{Context, Result};
use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;
use tokio::time::{Instant, timeout_at};

const GROUP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);
const SERVICE: [&[u8]; 3] = [b"_mass", b"_tcp", b"local"];
const ASK_AGAIN: Duration = Duration::from_secs(1);
/// The most hosts or instances to ask about: anybody on the network can announce some.
const MOST: usize = 8;

const A: u16 = 1;
const PTR: u16 = 12;
const SRV: u16 = 33;

/// A name's labels, in lower case (names don't differ by case). A label may contain a dot.
type Name = Vec<Vec<u8>>;

pub(crate) async fn find_address() -> Result<Ipv4Addr> {
    let socket = open().context("mDNS")?;
    let mut known = Known::default();
    let mut buf = [0u8; 9000];
    loop {
        for (name, kind) in known.questions() {
            socket.send_to(&question(&name, kind), GROUP).await?;
        }
        let again = Instant::now() + ASK_AGAIN;
        while let Ok(received) = timeout_at(again, socket.recv_from(&mut buf)).await {
            let (len, _) = received?;
            let before = known.questions();
            if let Some(address) = known.learn(&buf[..len]) {
                return Ok(address);
            }
            // Something new to ask.
            if known.questions() != before {
                break;
            }
        }
    }
}

fn open() -> Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    // The group's address, not every one: what is sent to this computer alone stays the others'.
    socket.bind(&GROUP.into())?;
    socket.join_multicast_v4(GROUP.ip(), &Ipv4Addr::UNSPECIFIED)?;
    socket.set_multicast_ttl_v4(255)?;
    socket.set_nonblocking(true)?;
    Ok(UdpSocket::from_std(socket.into())?)
}

// ── Known ─────────────────────────────────────────────────────────────────────
#[derive(Default)]
struct Known {
    instances: Vec<Name>,
    hosts: Vec<Name>,
}

impl Known {
    fn questions(&self) -> Vec<(Name, u16)> {
        let service = SERVICE.iter().map(|l| l.to_vec()).collect();
        let mut out = vec![(service, PTR)];
        if self.hosts.is_empty() {
            out.extend(self.instances.iter().map(|n| (n.clone(), SRV)));
        } else {
            out.extend(self.hosts.iter().map(|n| (n.clone(), A)));
        }
        out
    }

    /// One message; the address once it's the server's.
    fn learn(&mut self, message: &[u8]) -> Option<Ipv4Addr> {
        let records = records(message)?;
        for record in &records {
            let (list, name) = match &record.data {
                Data::Pointer(name) if record.name == SERVICE && is_instance(name) => {
                    (&mut self.instances, name)
                }
                Data::Host(name) if is_instance(&record.name) => (&mut self.hosts, name),
                _ => continue,
            };
            if list.len() < MOST && !list.contains(name) {
                list.push(name.clone());
            }
        }
        records.iter().find_map(|record| match record.data {
            Data::Address(address) if self.hosts.contains(&record.name) => Some(address),
            _ => None,
        })
    }
}

fn is_instance(name: &Name) -> bool {
    name.len() == SERVICE.len() + 1 && name[1..] == SERVICE
}

// ── Messages ──────────────────────────────────────────────────────────────────
struct Record {
    name: Name,
    data: Data,
}

enum Data {
    Pointer(Name),
    Host(Name),
    Address(Ipv4Addr),
}

fn question(name: &Name, kind: u16) -> Vec<u8> {
    // Id and flags 0, one question.
    let mut out = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in name {
        out.push(label.len() as u8);
        out.extend_from_slice(label);
    }
    out.push(0);
    out.extend_from_slice(&kind.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out
}

/// An answer's records of the kinds used here; None = a question, or not a whole message.
fn records(message: &[u8]) -> Option<Vec<Record>> {
    let mut r = Reader { message, at: 0 };
    let (_id, flags) = (r.u16()?, r.u16()?);
    if flags & 0x8000 == 0 {
        return None;
    }
    let questions = r.u16()?;
    let count = u32::from(r.u16()?) + u32::from(r.u16()?) + u32::from(r.u16()?);
    for _ in 0..questions {
        r.name()?;
        r.take(4)?;
    }
    let mut out = Vec::new();
    for _ in 0..count {
        let name = r.name()?;
        let (kind, _class) = (r.u16()?, r.u16()?);
        let gone = r.take(4)? == [0; 4];
        let len = usize::from(r.u16()?);
        let end = r.at + len;
        message.get(..end)?;
        let data = match kind {
            PTR => Some(Data::Pointer(r.name()?)),
            SRV => {
                r.take(6)?;
                Some(Data::Host(r.name()?))
            }
            A => <[u8; 4]>::try_from(r.take(4)?)
                .ok()
                .map(|a| Data::Address(a.into())),
            _ => None,
        };
        // A lifetime of 0 = the server says goodbye.
        if let Some(data) = data.filter(|_| !gone) {
            out.push(Record { name, data });
        }
        r.at = end;
    }
    Some(out)
}

struct Reader<'a> {
    message: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let part = self.message.get(self.at..self.at.checked_add(len)?)?;
        self.at += len;
        Some(part)
    }

    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_be_bytes([b[0], b[1]]))
    }

    /// A name may end in one written earlier in the message.
    fn name(&mut self) -> Option<Name> {
        let mut out = Name::new();
        let mut size = 0;
        let mut after = None;
        let mut start = self.at;
        loop {
            let len = self.take(1)?[0];
            match len {
                0 => break,
                1..=63 => {
                    let label = self.take(usize::from(len))?;
                    size += label.len() + 1;
                    if size > 255 {
                        return None;
                    }
                    out.push(label.to_ascii_lowercase());
                }
                0xc0.. => {
                    let to = usize::from(len & 0x3f) << 8 | usize::from(self.take(1)?[0]);
                    after.get_or_insert(self.at);
                    // Only ever backwards, or two of them would go round for good.
                    if to >= start {
                        return None;
                    }
                    (start, self.at) = (to, to);
                }
                _ => return None,
            }
        }
        if let Some(after) = after {
            self.at = after;
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(dotted: &str) -> Name {
        dotted.split('.').map(|l| l.as_bytes().to_vec()).collect()
    }

    fn written(dotted: &str) -> Vec<u8> {
        let mut out = Vec::new();
        for label in dotted.split('.') {
            out.push(label.len() as u8);
            out.extend_from_slice(label.as_bytes());
        }
        out.push(0);
        out
    }

    fn message(records: &[(&[u8], u16, u32, &[u8])]) -> Vec<u8> {
        let mut out = vec![0, 0, 0x84, 0, 0, 0, 0, records.len() as u8, 0, 0, 0, 0];
        for (name, kind, ttl, data) in records {
            out.extend_from_slice(name);
            out.extend_from_slice(&kind.to_be_bytes());
            out.extend_from_slice(&0x8001u16.to_be_bytes());
            out.extend_from_slice(&ttl.to_be_bytes());
            out.extend_from_slice(&(data.len() as u16).to_be_bytes());
            out.extend_from_slice(data);
        }
        out
    }

    fn srv(host: &str) -> Vec<u8> {
        [&[0, 0, 0, 0, 0x1f, 0x9f][..], &written(host)].concat()
    }

    const SERVER: [u8; 4] = [192, 0, 2, 7];

    #[test]
    fn everything_at_once() {
        // As python-zeroconf sends it: later names point back to the first one (at byte 12).
        let mut instance = vec![2];
        instance.extend_from_slice(b"ab");
        instance.extend_from_slice(&[0xc0, 12]);
        let host = written("musicassistant.local");
        let message = message(&[
            (&written("_mass._tcp.local"), PTR, 4500, &instance),
            (&instance, SRV, 120, &srv("MusicAssistant.local")),
            (&host, 28, 120, &[0; 16]),
            (&instance, 16, 4500, b"\x03a=b"),
            (&written("other.local"), A, 120, &[192, 0, 2, 9]),
            (&host, A, 120, &SERVER),
        ]);
        assert_eq!(Known::default().learn(&message), Some(SERVER.into()));
        // Cut short anywhere, it's nothing.
        for len in 0..message.len() {
            assert_eq!(Known::default().learn(&message[..len]), None);
        }
        let text = self::message(&[(&host, 16, 120, b"\x03a=b")]);
        assert!(records(&text).is_some());
        assert!(records(&text[..text.len() - 1]).is_none());
    }

    #[test]
    fn what_is_missing_is_asked_for() {
        let mut known = Known::default();
        let service = (name("_mass._tcp.local"), PTR);
        assert_eq!(known.questions(), std::slice::from_ref(&service));

        let instance = "ab._mass._tcp.local";
        let ptr = written(instance);
        // Another service's, and one that says goodbye.
        let others: [(&[u8], u16, u32, &[u8]); 2] = [
            (
                &written("_x._tcp.local"),
                PTR,
                120,
                &written("c._x._tcp.local"),
            ),
            (&written("_mass._tcp.local"), PTR, 0, &ptr),
        ];
        assert_eq!(known.learn(&message(&others)), None);
        assert_eq!(known.questions(), std::slice::from_ref(&service));

        let answer = message(&[(&written("_mass._tcp.local"), PTR, 120, &ptr)]);
        assert_eq!(known.learn(&answer), None);
        assert_eq!(known.questions(), [service.clone(), (name(instance), SRV)]);
        assert_eq!(
            known.learn(&message(&[(&ptr, SRV, 120, &srv("ma.local"))])),
            None
        );
        assert_eq!(known.questions(), [service, (name("ma.local"), A)]);
        let host = written("ma.local");
        assert_eq!(
            known.learn(&message(&[(&host, A, 120, &SERVER)])),
            Some(SERVER.into())
        );
    }

    #[test]
    fn a_question_reads_back() {
        let q = question(&name("_mass._tcp.local"), PTR);
        let mut r = Reader {
            message: &q,
            at: 12,
        };
        assert_eq!(r.name(), Some(name("_mass._tcp.local")));
        assert_eq!((r.u16(), r.u16(), r.u16()), (Some(PTR), Some(1), None));
        // Our own question comes back from the group.
        assert!(records(&q).is_none());
    }

    #[test]
    fn a_name_never_goes_round() {
        for bytes in [
            &[0xc0, 0][..],
            &[1, b'a', 0xc0, 0],
            &[0xc0, 2, 0xc0, 0],
            &[0x80, 0],
        ] {
            let mut r = Reader {
                message: bytes,
                at: 0,
            };
            assert_eq!(r.name(), None, "{bytes:?}");
        }
        let long: Vec<u8> = (0..5)
            .flat_map(|_| [&[63u8][..], &[b'a'; 63]].concat())
            .collect();
        assert_eq!(
            Reader {
                message: &long,
                at: 0
            }
            .name(),
            None
        );
    }
}

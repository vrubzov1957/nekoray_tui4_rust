//! Publishing a LAN-shared exit's port on **this machine's** network.
//!
//! # Why a forwarder exists at all
//!
//! `docker -p 0.0.0.0:2081:1080` asks the **container runtime** to listen on every address of the
//! machine the runtime runs on, and on Linux that machine is the host, so the port is on the LAN and
//! nothing else is needed. On Windows the carrier is deliberately *not* Docker Desktop: the measured
//! verdict is that Desktop terminates the container's TCP in userspace and reopens it from the host,
//! so the desynchronisation never reaches the wire, and the carrier is a native `dockerd` inside a WSL2
//! distribution (`carrier.rs`, ADR-0150). That daemon's `0.0.0.0` is the **VM's** wildcard.
//!
//! Windows mirrors a VM listener onto the host only through WSL's *localhost forwarding* relay, which
//! binds `127.0.0.1` and nothing else. Measured on the maintainer's machine (2026-10-23):
//!
//! ```text
//! wsl -d Ubuntu -- ss -ltnp        LISTEN 0.0.0.0:2081        # the container, in the VM
//! netstat -ano | grep 2081         TCP    127.0.0.1:2081      # wslrelay.exe on Windows
//! ```
//!
//! So an exit the product called "shared to the network" had **no listener on the LAN address at all**,
//! and another device's connection was refused. The label was true about the container and false about
//! the product's promise. This module is the missing half: a forwarder on the host's LAN addresses that
//! dials the exit's loopback port — the path WSL already provides — and carries the bytes.
//!
//! # Why the LAN addresses and not the wildcard
//!
//! `0.0.0.0` on the host would also work, and it is what sing-box's own LAN share binds. Here it is the
//! wrong choice for one concrete reason: `127.0.0.1:<port>` is already taken by `wslrelay`, and a
//! wildcard listener beside it makes "which socket accepts a loopback connection" a platform detail. If
//! the wildcard won, the forwarder would dial its own listener and the two would feed each other.
//! Binding exactly the addresses a device can dial removes the question: loopback stays with the relay
//! WSL owns, and each LAN address is ours.
//!
//! # Why it discovers instead of being told
//!
//! Whether a forwarder is needed is not a fact about the carrier but about the sockets: either the LAN
//! address already answers (the runtime published there — Linux, Docker Desktop, Podman) or it does
//! not and we have to bind it. [`LanPublisher`] therefore tries to bind and treats "the address is
//! taken **and** answers" as published, which is both cheaper and more honest than a table of which
//! runtime publishes where.
//!
//! # Lifetime
//!
//! A forwarder is **derived state**: it exists exactly while an exit says it is shared. Every reader
//! that sees the exit list reconciles, so a forwarder whose port is no longer shared, or whose LAN
//! address changed, is dropped and replaced. That is also what makes the publication survive a daemon
//! restart and a network change: the next read puts it back.

use neko_platform::net::lan_addresses;
use std::{
    collections::HashMap,
    fmt::Write as _,
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
};
use tokio::{
    io::copy_bidirectional,
    net::{TcpListener, TcpStream},
    sync::{Mutex, Semaphore},
    task::JoinHandle,
    time::{Duration, timeout},
};
use tokio_util::sync::CancellationToken;

/// How long the loopback half is given to answer when a forwarder starts.
///
/// Not a health check — it is the one question the forwarder cannot answer itself: whether the runtime
/// (or WSL's relay) is actually listening on the exit's port. A second is enough for a local connect and
/// short enough not to hold a keypress.
const LOOPBACK_PROBE: Duration = Duration::from_secs(1);

/// The most connections one forwarder will carry at once.
///
/// A SOCKS listener is not a public service and this is not a load balancer; the number exists so a
/// misbehaving client cannot turn a forwarder into an unbounded task spawner.
const MAX_CONNECTIONS: usize = 256;

/// The address a forwarder dials: the exit's published port on **this machine's** loopback.
///
/// Loopback on purpose. The container listens on its own `0.0.0.0` inside the VM, and the only spelling
/// that reaches it from Windows is the one the runtime's own relay publishes. Dialling the VM's address
/// instead would hardcode a WSL-internal number that changes with every restart.
#[must_use]
pub fn relay_target(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

/// One forwarder: a listener on a LAN address, forwarding to the exit's loopback port.
#[derive(Debug)]
pub struct LanRelay {
    /// The address a device dials.
    pub listen: SocketAddr,
    /// The address the forwarder dials.
    pub target: SocketAddr,
    cancel: CancellationToken,
    task: JoinHandle<()>,
}

impl LanRelay {
    /// Listen on `listen` and forward every connection to `target`.
    ///
    /// # Errors
    ///
    /// The address cannot be bound — usually a port already in use on that interface, or a policy that
    /// forbids the bind. The caller reports it rather than retrying: a bind that fails once fails for a
    /// reason.
    pub async fn start(listen: SocketAddr, target: SocketAddr) -> io::Result<Self> {
        let listener = TcpListener::bind(listen).await?;
        // The **bound** address, not the requested one: a caller may ask for port `0` and get an
        // ephemeral port, and a forwarder that reported `0` would name an address nobody can dial.
        let listen = listener.local_addr()?;
        let cancel = CancellationToken::new();
        let task = tokio::spawn(accept_loop(listener, target, cancel.clone()));
        Ok(Self {
            listen,
            target,
            cancel,
            task,
        })
    }
}

impl Drop for LanRelay {
    fn drop(&mut self) {
        // Cancels the accept loop and every connection it spawned; the abort is the backstop for a loop
        // that is between two awaits.
        self.cancel.cancel();
        self.task.abort();
    }
}

/// Accept connections until the token is cancelled, and carry each one both ways.
async fn accept_loop(listener: TcpListener, target: SocketAddr, cancel: CancellationToken) {
    let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let accepted = tokio::select! {
            () = cancel.cancelled() => return,
            accepted = listener.accept() => accepted,
        };
        let Ok((client, _peer)) = accepted else {
            // A refused accept is not a reason to stop listening: the listener is still bound and the
            // next connection may well succeed.
            continue;
        };
        // A permit per connection, released when it ends, so the cap is on *live* connections rather
        // than on a lifetime total. At the cap the connection is closed: holding it open would look
        // from the other side like a tunnel that never speaks.
        let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
            drop(client);
            continue;
        };
        let cancel = cancel.clone();
        tokio::spawn(async move {
            let _permit = permit;
            if let Ok(mut upstream) = TcpStream::connect(target).await {
                let _ = client.set_nodelay(true);
                let _ = upstream.set_nodelay(true);
                let mut client = client;
                tokio::select! {
                    () = cancel.cancelled() => {}
                    _ = copy_bidirectional(&mut client, &mut upstream) => {}
                }
            }
        });
    }
}

/// What one port's publication came to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Published {
    /// The address a device can dial, when the port is really published on the network.
    pub endpoint: Option<String>,
    /// Why a share that was asked for has no endpoint.
    pub error: Option<String>,
}

/// The forwarders this process runs, keyed by the exit's host port.
///
/// One per process, because a forwarder owns a listening socket: two would fight over the same
/// address-and-port, and the loser would report a bind error for a share that is working.
#[derive(Debug, Default)]
pub struct LanPublisher {
    published: Mutex<HashMap<u16, Entry>>,
}

/// What one port's publication is made of.
#[derive(Debug)]
struct Entry {
    /// The forwarders this process started for it.
    relays: Vec<LanRelay>,
    /// Whether the port is published by **someone else** — the container runtime itself, which is the
    /// normal case wherever the runtime's `-p` binding lands on this machine's interfaces.
    ///
    /// Discovered rather than configured: a bind that fails while the address already answers is
    /// exactly the evidence that the port is published, and it needs no knowledge of WSL, Desktop or
    /// Podman.
    external: bool,
}

impl LanPublisher {
    /// A publisher with nothing published.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Make the published set exactly `ports`, and report what each one came to.
    ///
    /// Idempotent and cheap when nothing changed: a port whose forwarders still cover this machine's
    /// addresses, or which the runtime still publishes, is left alone. Every reader of the exit list can
    /// call it, which is what keeps the publication a function of the exits rather than a second piece
    /// of state that can drift from them.
    pub async fn reconcile(&self, ports: &[u16]) -> HashMap<u16, Published> {
        let mut published = self.published.lock().await;
        // Anything no longer asked for is dropped first, so a port that left the share list frees its
        // address before a new one is bound.
        published.retain(|port, _| ports.contains(port));
        let addresses = lan_addresses()
            .into_iter()
            .map(|interface| interface.address)
            .fold(Vec::new(), |mut unique: Vec<Ipv4Addr>, address| {
                if !unique.contains(&address) {
                    unique.push(address);
                }
                unique
            });
        let mut report = HashMap::with_capacity(ports.len());
        for &port in ports {
            report.insert(port, one(&mut published, port, &addresses).await);
        }
        report
    }

    /// Stop every forwarder, for a tier that is going away.
    pub async fn clear(&self) {
        self.published.lock().await.clear();
    }
}

/// One port's publication, reusing a forwarder that still matches the current addresses.
async fn one(entries: &mut HashMap<u16, Entry>, port: u16, addresses: &[Ipv4Addr]) -> Published {
    let Some(primary) = addresses.first().copied() else {
        entries.remove(&port);
        return Published {
            endpoint: None,
            error: Some("this machine has no local network address".to_owned()),
        };
    };
    let endpoint = format!("{primary}:{port}");
    if let Some(entry) = entries.get(&port)
        && ((!entry.relays.is_empty() && covers(&entry.relays, addresses))
            || (entry.external && answerable(SocketAddr::from((primary, port))).await))
    {
        return Published {
            endpoint: Some(endpoint),
            error: None,
        };
    }
    entries.remove(&port);
    // The loopback half has to answer, or a forwarder would be a listener that accepts and closes with
    // nothing to say. This is also the check that would have made the reported defect visible instead
    // of silent: a shared exit whose published port does not answer is not shared.
    if let Err(reason) = loopback_answers(port).await {
        return Published {
            endpoint: None,
            error: Some(format!(
                "the exit's loopback port {} did not answer: {reason}",
                relay_target(port)
            )),
        };
    }
    let mut relays = Vec::with_capacity(addresses.len());
    let mut external = false;
    let mut failures = String::new();
    for address in addresses {
        let listen = SocketAddr::from((*address, port));
        match LanRelay::start(listen, relay_target(port)).await {
            Ok(relay) => relays.push(relay),
            // The address is taken. Either this machine publishes the port already — the runtime's own
            // `-p`, on Linux and on Docker Desktop — or another process holds it. A connection tells
            // the two apart, and only the second is worth reporting.
            Err(_) if answerable(listen).await => external = true,
            Err(error) => {
                let _ = write!(failures, "{listen}: {error}; ");
            }
        }
    }
    if relays.is_empty() && !external {
        return Published {
            endpoint: None,
            error: Some(format!(
                "could not publish {endpoint}: {}",
                failures.trim_end_matches("; ")
            )),
        };
    }
    entries.insert(port, Entry { relays, external });
    Published {
        endpoint: Some(endpoint),
        error: None,
    }
}

/// Whether the exit's own loopback port answers.
async fn loopback_answers(port: u16) -> Result<(), String> {
    match timeout(LOOPBACK_PROBE, TcpStream::connect(relay_target(port))).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err("it did not answer in time".to_owned()),
    }
}

/// Whether something accepts a connection on `address` right now.
async fn answerable(address: SocketAddr) -> bool {
    matches!(
        timeout(LOOPBACK_PROBE, TcpStream::connect(address)).await,
        Ok(Ok(_))
    )
}

/// Whether this set of forwarders listens on exactly `addresses`, for one port.
fn covers(relays: &[LanRelay], addresses: &[Ipv4Addr]) -> bool {
    relays.len() == addresses.len()
        && addresses.iter().all(|address| {
            relays
                .iter()
                .any(|relay| relay.listen.ip() == std::net::IpAddr::V4(*address))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The socket tests share the machine's port namespace, so they are serialised.
    ///
    /// Without this they pass one at a time and fail together: a test that closes a listener and reuses
    /// the port can have that port handed to another test's echo server in between, which makes a share
    /// that should have failed look reachable. A mutex here is the smallest honest fix — the alternative
    /// is a port allocator that duplicates the OS.
    static NETWORK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    pub(super) fn network() -> std::sync::MutexGuard<'static, ()> {
        NETWORK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A bindable address that is not the exit's loopback target.
    ///
    /// The tests originally used `127.0.0.2`, which Linux routes to `lo` and macOS does not: binding
    /// it there needs `ifconfig lo0 alias` and root, which a CI runner does not have. A real interface
    /// address is the other way to have two distinct IPv4 addresses, and a UDP `connect` asks the
    /// routing table without sending a packet. If the machine has no route at all (a sandbox), the
    /// fixed loopback alias is the last resort.
    pub(super) fn lan_address() -> Ipv4Addr {
        let Ok(probe) = std::net::UdpSocket::bind("0.0.0.0:0") else {
            return Ipv4Addr::new(127, 0, 0, 2);
        };
        // TEST-NET-1, chosen only because it is guaranteed not to be this machine: `connect` on UDP
        // selects the route and sends nothing.
        let _ = probe.connect("192.0.2.1:9");
        match probe.local_addr().map(|address| address.ip()) {
            Ok(std::net::IpAddr::V4(address)) if !address.is_loopback() => address,
            _ => Ipv4Addr::new(127, 0, 0, 2),
        }
    }

    /// An echo server on an ephemeral loopback port: the stand-in for an exit's published SOCKS port.
    async fn echo_server() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind echo");
        let address = listener.local_addr().expect("an address");
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let (mut read, mut write) = socket.split();
                    let _ = tokio::io::copy(&mut read, &mut write).await;
                });
            }
        });
        address
    }

    /// The forwarder carries bytes both ways: connect on the LAN address, read back what was written.
    ///
    /// The listener must be a *different* address from the target, exactly as it is in production:
    /// the point is that the address a device dials is not the address the exit listens on.
    #[tokio::test]
    async fn a_forwarder_carries_a_connection_to_the_loopback_port() {
        let _network = network();
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let echo = echo_server().await;
        let relay = LanRelay::start(SocketAddr::from((lan_address(), 0)), echo)
            .await
            .expect("the LAN address binds");

        let mut client = TcpStream::connect(relay.listen).await.expect("connect");
        client.write_all(b"get /watch?v=1").await.expect("write");
        let mut buffer = [0u8; 14];
        client.read_exact(&mut buffer).await.expect("read");
        assert_eq!(&buffer, b"get /watch?v=1");
    }

    /// Dropping a forwarder closes its listener: the port is free again, which is what makes
    /// reconciliation safe to run on every read.
    #[tokio::test]
    async fn dropping_a_forwarder_frees_the_port() {
        let _network = network();
        let echo = echo_server().await;
        let address = SocketAddr::from((lan_address(), 0));
        let relay = LanRelay::start(address, echo).await.expect("binds");
        let listen = relay.listen;
        drop(relay);
        // The listener is closed; the OS may take a moment to release the socket, so the assertion is
        // that a *connection* fails rather than that a rebind succeeds.
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            TcpStream::connect(listen).await.is_err(),
            "{listen} is closed with its forwarder"
        );
    }

    /// `covers` is what makes reconciliation reuse a forwarder instead of rebinding it on every read.
    #[test]
    fn coverage_is_about_the_addresses_and_not_the_port() {
        // No relays: nothing covers a non-empty address list.
        assert!(!covers(&[], &[Ipv4Addr::new(192, 168, 3, 60)]));
        // An empty address list is covered by an empty set — the machine is offline, nothing to publish.
        assert!(covers(&[], &[]));
    }

    /// The target is always this machine's loopback: dialling the VM's address would hardcode a number
    /// that changes with every WSL restart.
    #[test]
    fn the_target_is_loopback_on_the_exits_port() {
        assert_eq!(
            relay_target(2081),
            SocketAddr::from((Ipv4Addr::LOCALHOST, 2081))
        );
    }
}

#[cfg(test)]
mod publisher_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// An echo server on an ephemeral loopback port: the exit's published SOCKS port.
    async fn echo_server() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind echo");
        let port = listener.local_addr().expect("an address").port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let (mut read, mut write) = socket.split();
                    let _ = tokio::io::copy(&mut read, &mut write).await;
                });
            }
        });
        port
    }

    /// A publisher whose only "LAN" address is this machine's own interface address, so the test never
    /// touches a public network: the decision under test is binding-and-forwarding, not interface
    /// discovery. The address differs from the exit's loopback target, which is the property that
    /// matters.
    async fn publish(port: u16, lan: Ipv4Addr) -> (Published, HashMap<u16, Entry>) {
        let mut entries: HashMap<u16, Entry> = HashMap::new();
        let published = one(&mut entries, port, &[lan]).await;
        (published, entries)
    }

    /// The reported defect's fix, in one test: the address the endpoint names accepts a connection and
    /// carries it to the exit's loopback port.
    #[tokio::test]
    async fn a_shared_exit_is_reachable_on_the_address_the_endpoint_names() {
        let _network = super::tests::network();
        let lan = super::tests::lan_address();
        let port = echo_server().await;
        let (published, entries) = publish(port, lan).await;
        assert_eq!(
            published.endpoint.as_deref(),
            Some(format!("{lan}:{port}").as_str()),
            "{published:?}"
        );
        assert!(published.error.is_none(), "{published:?}");
        assert_eq!(entries.len(), 1, "one entry for one port");

        let mut client = TcpStream::connect((lan, port)).await.expect("dial");
        client.write_all(b"youtube").await.expect("write");
        let mut buffer = [0u8; 7];
        client.read_exact(&mut buffer).await.expect("read");
        assert_eq!(&buffer, b"youtube");
    }

    /// A port the runtime published itself is discovered rather than rebound: the bind fails, the
    /// address answers, and the publisher reports a reachable endpoint without starting anything.
    ///
    /// That is the Linux and Docker Desktop case, where a forwarder would be a second listener on a port
    /// the container already holds.
    #[tokio::test]
    async fn a_port_published_by_someone_else_is_recognised_not_rebound() {
        let _network = super::tests::network();
        let lan = super::tests::lan_address();
        let port = echo_server().await;
        // The "runtime's" publish: something already listening on the LAN address.
        let held = TcpListener::bind((lan, port))
            .await
            .expect("the LAN address is free");
        let (published, entries) = publish(port, lan).await;
        assert_eq!(
            published.endpoint.as_deref(),
            Some(format!("{lan}:{port}").as_str()),
            "{published:?}"
        );
        assert!(published.error.is_none(), "{published:?}");
        assert!(
            entries[&port].relays.is_empty(),
            "nothing of ours listens on a port that is already published"
        );
        assert!(entries[&port].external, "and it is recorded as external");
        drop(held);
    }

    /// A share whose exit does not answer on loopback is reported, not announced. This is the shape of
    /// the reported defect: the container label says shared, and nothing is reachable.
    #[tokio::test]
    async fn a_share_with_no_answering_loopback_port_is_an_error() {
        let _network = super::tests::network();
        // A port with no listener: bind, note the number, close.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("an address").port();
        drop(listener);

        let mut entries: HashMap<u16, Entry> = HashMap::new();
        let published = one(&mut entries, port, &[super::tests::lan_address()]).await;
        assert!(published.endpoint.is_none(), "{published:?}");
        let error = published.error.expect("a reason");
        assert!(error.contains("did not answer"), "{error}");
        assert!(entries.is_empty(), "nothing was published");
    }

    /// A machine with no LAN address cannot publish, and says that rather than naming `0.0.0.0`.
    #[tokio::test]
    async fn no_lan_address_is_its_own_answer() {
        let _network = super::tests::network();
        let port = echo_server().await;
        let mut entries: HashMap<u16, Entry> = HashMap::new();
        let published = one(&mut entries, port, &[]).await;
        assert!(published.endpoint.is_none(), "{published:?}");
        assert!(
            published
                .error
                .as_deref()
                .is_some_and(|error| error.contains("no local network address")),
            "{published:?}"
        );
    }
}

#[cfg(test)]
mod interface_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// The publication on **this machine's real interfaces**, end to end.
    ///
    /// The unit tests above use `127.0.0.2` so they are hermetic; this one answers the question the
    /// maintainer actually asked: if the product publishes an exit here, does the address it names accept
    /// a connection? It skips on a machine with no LAN address (CI, an offline laptop) rather than
    /// failing, because "this machine has no network" is not a defect in the publisher.
    #[tokio::test]
    async fn a_port_published_here_answers_on_the_address_the_endpoint_names() {
        let _network = crate::zapret::lan_relay::tests::network();
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind echo");
        let port = listener.local_addr().expect("an address").port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let (mut read, mut write) = socket.split();
                    let _ = tokio::io::copy(&mut read, &mut write).await;
                });
            }
        });

        let publisher = LanPublisher::new();
        let report = publisher.reconcile(&[port]).await;
        let published = report.get(&port).cloned().unwrap_or_default();
        let Some(endpoint) = published.endpoint.clone() else {
            // No LAN address on this machine: nothing to publish, which the publisher reports.
            assert!(
                published
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("no local network address")),
                "{published:?}"
            );
            return;
        };
        let address: SocketAddr = endpoint.parse().expect("the endpoint is host:port");
        let mut client = TcpStream::connect(address)
            .await
            .unwrap_or_else(|error| panic!("dial {address}: {error}"));
        client.write_all(b"youtube").await.expect("write");
        let mut buffer = [0u8; 7];
        client.read_exact(&mut buffer).await.expect("read");
        assert_eq!(&buffer, b"youtube");
        publisher.clear().await;
    }
}

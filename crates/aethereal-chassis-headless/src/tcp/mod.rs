//! The TCP capability on the native host: its dialer, names looked up and connected to, and Unix sockets connected to,
//! on threads of its own, each lookup on a thread of its own again so the dial's time holds it, and its bootstrap,
//! which serves the dialer and the host's poller (ADR-0033, ADR-0034).

#[cfg(test)]
mod tests;

use crate::blocking::{BlockingPool, Deliver, Oneshot};
use crate::{Headless, Poller};
use aethereal_actor::Service;
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};
#[cfg(unix)]
use aethereal_tcp::UnixDialing;
use aethereal_tcp::{Dialer, Dialing, Tcp, TcpSettings, Undialed};
use std::io;
#[cfg(unix)]
use std::io::ErrorKind;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::num::NonZeroUsize;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

/// The native host's dialer (ADR-0033): each dial done on one of threads of its own, which looks the name up and tries
/// each of its addresses in turn, or connects to the Unix socket at a path, so a dial never blocks the thread that
/// polls it, and is woken once it has connected or given up. Dropping the last reference to it stops its threads once
/// each has finished what it was dialing; a lookup the resolver has not answered is not waited on past the dial's time.
pub struct Dialers {
    pool: BlockingPool<Asked>,
}

/// How a dial looks a name up: the platform's resolver, or one a test stands in its place. Shared, as each lookup runs
/// on a thread of its own that may outlive the dial.
type Lookup = Arc<dyn Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + Sync>;

/// One dial asked: where to, and where its connection goes.
enum Asked {
    /// To `port` on `host`, over TCP.
    Host { host: String, port: u16, delivery: Deliver<Result<TcpStream, Undialed>> },
    /// To the Unix socket at `path`.
    #[cfg(unix)]
    Path { path: PathBuf, delivery: Deliver<Result<UnixStream, Undialed>> },
}

impl Dialers {
    /// The dialer on `threads` threads, giving a name's lookup, and then each address, at most `within`.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    #[must_use]
    pub fn new(threads: NonZeroUsize, within: Duration) -> Self {
        Self::looking_up(threads, within, Arc::new(resolve))
    }

    /// The dialer on `threads` threads, looking names up with `lookup`, and giving a lookup, and then each address, at
    /// most `within`.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    fn looking_up(threads: NonZeroUsize, within: Duration, lookup: Lookup) -> Self {
        // A connect given no time fails at once, so each address is given a millisecond at the least.
        let within = within.max(Duration::from_millis(1));
        let pool = BlockingPool::new("aethereal-dial", threads, move |asked| match asked {
            Asked::Host { host, port, delivery } => delivery.deliver(connect(&lookup, within, host, port)),
            #[cfg(unix)]
            Asked::Path { path, delivery } => delivery.deliver(connect_unix(&path)),
        });

        Self { pool }
    }

    /// The dialer `settings` describe: as many threads as it says, one at the least, each address tried for as long as
    /// it says.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    #[must_use]
    pub fn of(settings: &TcpSettings) -> Self {
        let threads = usize::try_from(settings.dialers).ok().and_then(NonZeroUsize::new).unwrap_or(NonZeroUsize::MIN);

        Self::new(threads, Duration::from_millis(u64::from(settings.dial_within_millis)))
    }
}

impl Dialer for Dialers {
    fn dial<'a>(&'a self, host: &'a str, port: u16) -> Dialing<'a> {
        let (delivery, oneshot) = Oneshot::pair();
        self.pool.submit(Asked::Host { host: String::from(host), port, delivery });

        Box::pin(async move { oneshot.await.unwrap_or(Err(Undialed::Refused)) })
    }

    #[cfg(unix)]
    fn dial_unix<'a>(&'a self, path: &'a Path) -> UnixDialing<'a> {
        let (delivery, oneshot) = Oneshot::pair();
        self.pool.submit(Asked::Path { path: path.to_path_buf(), delivery });

        Box::pin(async move { oneshot.await.unwrap_or(Err(Undialed::Refused)) })
    }
}

/// The TCP capability on the native host: its dials on threads of the host's own, and its waits for sockets in the
/// poller its thread for waiting sleeps in, each served into the services its runners hand every job (ADR-0034). A
/// host with no system poller serves no `Readiness`.
impl Bootstrap<Headless> for Tcp {
    const SECTION: &'static str = "tcp";
    type Settings = TcpSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: TcpSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Headless, Self>,
    ) -> Result<(), Unbuilt> {
        cx.serve(Service::<dyn Dialer>::of(Arc::new(Dialers::of(&settings))));
        if Poller::WATCHES_SOCKETS {
            let readiness = cx.host().readiness();
            cx.serve(readiness);
        }
        // An interface longer than any address written out could never be bound.
        let config = settings.config().map_err(|why| Unbuilt::Failed(Box::new(why)))?;
        cx.begin(&(), config)?;

        Ok(())
    }
}

/// A connection to `port` on `host`, set not to block: the name looked up within the dial's time, then each address it
/// has tried in turn, for at most that time each.
fn connect(lookup: &Lookup, within: Duration, host: String, port: u16) -> Result<TcpStream, Undialed> {
    let addresses = look_up(Arc::clone(lookup), host, port, within)?;
    let opened = |stream: &TcpStream| stream.set_nonblocking(true).is_ok();

    addresses
        .iter()
        .find_map(|address| TcpStream::connect_timeout(address, within).ok().filter(opened))
        .ok_or(Undialed::Refused)
}

/// The addresses `lookup` finds for `port` on `host`, waited on for at most `within`. The lookup runs on a thread of
/// its own, which is never joined: a resolver that has not answered in time is answered `Refused`, as a connect that
/// has not, and is left to finish alone, what it finds then dropped. So neither the dial nor the dialer's drop waits on
/// a resolver past the dial's time.
fn look_up(lookup: Lookup, host: String, port: u16, within: Duration) -> Result<Vec<SocketAddr>, Undialed> {
    let (found, finding) = mpsc::sync_channel(1);
    #[allow(clippy::disallowed_methods)] // The native host owns the real threads (ADR-0001).
    let spawned = thread::Builder::new().name(String::from("aethereal-lookup")).spawn(move || {
        // A dial that stopped waiting has dropped its end, and what is found then goes nowhere.
        let _ = found.send(lookup(&host, port));
    });
    if spawned.is_err() {
        return Err(Undialed::Refused);
    }

    match finding.recv_timeout(within) {
        Ok(Ok(addresses)) if !addresses.is_empty() => Ok(addresses),
        Ok(_) | Err(RecvTimeoutError::Disconnected) => Err(Undialed::Unresolved),
        Err(RecvTimeoutError::Timeout) => Err(Undialed::Refused),
    }
}

/// The addresses the platform's resolver finds for `port` on `host`, or `host` itself when it is an address written
/// out.
fn resolve(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    Ok((host, port).to_socket_addrs()?.collect())
}

/// A connection to the Unix socket at `path`, set not to block. A path with nothing at it is told from a socket that
/// nothing listens on, so a caller can tell a service that is not there from one that has stopped.
#[cfg(unix)]
fn connect_unix(path: &Path) -> Result<UnixStream, Undialed> {
    let stream = UnixStream::connect(path).map_err(|error| match error.kind() {
        ErrorKind::NotFound => Undialed::Unresolved,
        _ => Undialed::Refused,
    })?;

    stream.set_nonblocking(true).map(|()| stream).map_err(|_| Undialed::Refused)
}

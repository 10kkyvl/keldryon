//! Disposable database link for deterministic loss at a transaction boundary.
//! Only the synthetic owner's local Unix socket is routed through this link.
use crate::pg::Cluster;
use anyhow::{Context, Result, anyhow, bail, ensure};
use std::{
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tempfile::TempDir;

pub(super) const SOCKET: &str = ".s.PGSQL.5432";
pub(super) const MATCH_UPDATE: &[u8] = b"UPDATE keldryon.match_state SET";

#[derive(Clone, Copy, Default)]
enum State {
    #[default]
    Connected,
    BeforeUpdate,
    AfterCommit,
    Offline(Instant),
}

#[derive(Default)]
struct Control {
    state: Mutex<State>,
    stop: AtomicBool,
}

pub(crate) struct Link {
    dir: TempDir,
    control: Arc<Control>,
    task: Option<JoinHandle<Result<()>>>,
}

pub(crate) fn private_link(cluster: &Cluster, statement: &[u8]) -> Result<Link> {
    ensure!(!statement.is_empty(), "A statement prefix is required");
    let dir = tempfile::Builder::new()
        .prefix("link-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(cluster.path())?;
    let listener = UnixListener::bind(dir.path().join(SOCKET))?;
    let target = cluster.path().join(SOCKET);
    let control = Arc::new(Control::default());
    let worker = control.clone();
    let prefix = statement.to_vec();
    let task = thread::spawn(move || serve(listener, target, &prefix, &worker));
    Ok(Link {
        dir,
        control,
        task: Some(task),
    })
}

impl Link {
    pub fn path(&self) -> &Path {
        self.dir.path()
    }
    pub fn url(&self, db: &str, role: &str) -> String {
        format!(
            "host={} port=5432 dbname={db} user={role}",
            self.path().display()
        )
    }
    pub fn arm(&self, fault: &str) -> Result<()> {
        let mut state = self
            .control
            .state
            .lock()
            .map_err(|_| anyhow!("Fixture aborted"))?;
        ensure!(matches!(*state, State::Connected), "Link not available");
        *state = match fault {
            "before_update" => State::BeforeUpdate,
            "after_commit" => State::AfterCommit,
            _ => bail!("Unrecognized link fault"),
        };
        Ok(())
    }
    pub fn armed(&self) -> bool {
        self.control
            .state
            .lock()
            .is_ok_and(|s| matches!(*s, State::BeforeUpdate | State::AfterCommit))
    }
    pub fn cut_at(&self) -> Option<Instant> {
        match *self.control.state.lock().ok()? {
            State::Offline(at) => Some(at),
            _ => None,
        }
    }
    pub fn offline(&self) -> bool {
        self.cut_at().is_some()
    }
    pub fn reconnect(&self) {
        if let Ok(mut state) = self.control.state.lock()
            && matches!(*state, State::Offline(_))
        {
            *state = State::Connected;
        }
    }
    fn stop(&mut self) -> Result<()> {
        self.control.stop.store(true, Ordering::Release);
        if let Some(task) = self.task.take() {
            task.join().map_err(|_| anyhow!("Link aborted"))??;
        }
        Ok(())
    }
    pub fn close(mut self) -> Result<()> {
        self.stop()
    }
}
impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

struct Pair {
    client: UnixStream,
    db: UnixStream,
    updating: bool,
}

fn message(from: &mut UnixStream, startup: bool) -> io::Result<Vec<u8>> {
    // The initial StartupMessage has a length but no tag.
    let tag = usize::from(!startup);
    let mut frame = vec![0; tag + 4];
    from.read_exact(&mut frame)?;
    let mut len = [0u8; 4];
    len.copy_from_slice(&frame[tag..]);
    let n = u32::from_be_bytes(len) as usize;
    if !(4..=1024 * 1024).contains(&n) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    frame.resize(tag + n, 0);
    from.read_exact(&mut frame[tag + 4..])?;
    Ok(frame)
}

impl Pair {
    fn connect(mut client: UnixStream, target: &Path) -> Result<Self> {
        let mut db = UnixStream::connect(target)?;
        for socket in [&client, &db] {
            socket.set_read_timeout(Some(Duration::from_secs(2)))?;
            socket.set_write_timeout(Some(Duration::from_secs(2)))?;
        }
        db.write_all(&message(&mut client, true)?)?;
        Ok(Self {
            client,
            db,
            updating: false,
        })
    }

    fn transmit(&mut self, client: bool, statement: &[u8], control: &Control) -> io::Result<bool> {
        let (source, dest) = if client {
            (&mut self.client, &mut self.db)
        } else {
            (&mut self.db, &mut self.client)
        };
        let frame = message(source, false)?;
        // Parse carries the statement name, a NUL, then the SQL.
        let update = client
            && frame[0] == b'P'
            && frame[5..]
                .splitn(2, |&b| b == 0)
                .nth(1)
                .is_some_and(|sql| sql.starts_with(statement));
        if update {
            self.updating = true;
        }
        let commit = !client && self.updating && frame[0] == b'C' && &frame[5..] == b"COMMIT\0";
        if commit {
            self.updating = false;
        }
        if update || commit {
            let mut state = control
                .state
                .lock()
                .map_err(|_| io::Error::other("Fixture aborted"))?;
            if (update && matches!(*state, State::BeforeUpdate))
                || (commit && matches!(*state, State::AfterCommit))
            {
                *state = State::Offline(Instant::now());
                return Ok(true);
            }
        }
        dest.write_all(&frame)?;
        Ok(false)
    }
}

fn pollfd(socket: &impl AsRawFd) -> libc::pollfd {
    libc::pollfd {
        fd: socket.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    }
}

fn serve(
    listener: UnixListener,
    target: PathBuf,
    statement: &[u8],
    control: &Control,
) -> Result<()> {
    let mut pairs = Vec::<Pair>::new();
    while !control.stop.load(Ordering::Acquire) {
        let mut fds = vec![pollfd(&listener)];
        for pair in &pairs {
            fds.extend([pollfd(&pair.client), pollfd(&pair.db)]);
        }
        // SAFETY: the descriptors and the mutable slice both outlive poll.
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len().try_into()?, 50) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error.into());
        }
        if fds[0].revents != 0 {
            let (client, _) = listener.accept()?;
            let offline = matches!(
                *control
                    .state
                    .lock()
                    .map_err(|_| anyhow!("Fixture aborted"))?,
                State::Offline(_)
            );
            if !offline {
                ensure!(pairs.len() < 64, "Too many fixture clients");
                pairs.push(Pair::connect(client, &target)?);
            }
        }
        // Reverse order leaves indices of not-yet-processed pairs intact.
        'pairs: for (index, set) in fds[1..].as_chunks::<2>().0.iter().enumerate().rev() {
            for (side, fd) in set.iter().enumerate() {
                if fd.revents == 0 {
                    continue;
                }
                match pairs[index].transmit(side == 0, statement, control) {
                    Ok(false) => (),
                    Ok(true) => {
                        pairs.clear();
                        break 'pairs;
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::UnexpectedEof
                                | io::ErrorKind::ConnectionReset
                                | io::ErrorKind::BrokenPipe
                                | io::ErrorKind::ConnectionAborted
                        ) =>
                    {
                        pairs.swap_remove(index);
                        continue 'pairs;
                    }
                    Err(e) => return Err(e).context("Local database forwarding failed"),
                }
            }
        }
    }
    Ok(())
}

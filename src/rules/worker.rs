//! A slow or failed rule invocation must not stall the current-thread runtime.
//! This is an execution deadline for trusted code, not an OS sandbox.
use super::{Fault, Game, STATE_BYTES, Seat, Transition, current, validate};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    env,
    io::{self, Read, Write},
    process::{ExitCode, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::timeout,
};

const MODE: &str = "--keldryon-rules-v1";
const REQUEST_BYTES: usize = 12 * 1024;
const RESPONSE_BYTES: usize = STATE_BYTES + 128;
const LIMIT: Duration = Duration::from_millis(250);

#[derive(Serialize, Deserialize)]
pub(super) struct Event {
    pub actor: usize,
    pub state: Value,
    pub command: Value,
}

#[derive(Serialize, Deserialize)]
struct Request {
    key: String,
    revision: i32,
    roster: Vec<Seat>,
    event: Option<Event>,
}

fn apply<G: Game>(request: Request) -> Result<Transition<G::State>, Fault> {
    let Request {
        key,
        revision,
        roster,
        event,
    } = request;
    validate(&key, revision, &roster)?;
    match event {
        None => Ok(Transition {
            state: G::start(&roster)?,
            winner: None,
        }),
        Some(Event {
            actor,
            state,
            command,
        }) => {
            if actor >= roster.len() {
                return Err(Fault::Rejected);
            }
            G::step(
                &roster,
                actor,
                serde_json::from_value(state).map_err(|_| Fault::Unavailable)?,
                serde_json::from_value(command).map_err(|_| Fault::Rejected)?,
            )
        }
    }
}

// The child receives no database connection, token or environment from the host.
pub(super) fn dispatch<G: Game>() -> Option<ExitCode> {
    let mut args = env::args_os().skip(1);
    if args.next()? != MODE || args.next().is_some() {
        return None;
    }
    let input = io::stdin().lock().take((REQUEST_BYTES + 1) as u64);
    let Ok(request) = serde_json::from_reader(input) else {
        return Some(ExitCode::FAILURE);
    };
    Some(match respond::<G>(request) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    })
}

fn respond<G: Game>(request: Request) -> io::Result<()> {
    let mut buffer = [0; RESPONSE_BYTES];
    let mut output = io::Cursor::new(buffer.as_mut_slice());
    serde_json::to_writer(&mut output, &apply::<G>(request))?;
    let size = output.position() as usize;
    // A custom serializer may omit a field required by the next step. Refuse
    // the change now, while the previous board can still be retained.
    let _checked = serde_json::from_slice::<Result<Transition<G::State>, Fault>>(&buffer[..size])?;
    io::stdout().lock().write_all(&buffer[..size])
}

async fn exchange(child: &mut tokio::process::Child, input: &[u8]) -> io::Result<Vec<u8>> {
    let mut writer = child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
    writer.write_all(input).await?;
    drop(writer);
    let mut output = Vec::new();
    child
        .stdout
        .take()
        .ok_or(io::ErrorKind::BrokenPipe)?
        .take((RESPONSE_BYTES + 1) as u64)
        .read_to_end(&mut output)
        .await?;
    if output.len() > RESPONSE_BYTES || !child.wait().await?.success() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(output)
}

pub(super) async fn invoke(
    roster: &[Seat],
    event: Option<Event>,
) -> Result<Transition<Value>, Fault> {
    let (key, revision) = current();
    let request = Request {
        key: key.into(),
        revision,
        roster: roster.to_vec(),
        event,
    };
    let input = serde_json::to_vec(&request).map_err(|_| Fault::Unavailable)?;
    if input.len() > REQUEST_BYTES {
        return Err(Fault::Unavailable);
    }
    let mut child = Command::new(env::current_exe().map_err(|_| Fault::Unavailable)?)
        .arg(MODE)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| Fault::Unavailable)?;
    let bytes = match timeout(LIMIT, exchange(&mut child, &input)).await {
        Ok(Ok(bytes)) => bytes,
        _ => {
            // Reap even if the child exited while the deadline fired.
            if child.try_wait().ok().flatten().is_none() {
                child.kill().await.map_err(|_| Fault::Unavailable)?;
            }
            return Err(Fault::Unavailable);
        }
    };
    let change = serde_json::from_slice::<Result<Transition<Value>, Fault>>(&bytes)
        .map_err(|_| Fault::Unavailable)??;
    if !change.state.is_object()
        || change.state.to_string().len() > STATE_BYTES
        || change
            .winner
            .is_some_and(|w| !roster.iter().any(|s| s.team == w))
    {
        return Err(Fault::Unavailable);
    }
    Ok(change)
}

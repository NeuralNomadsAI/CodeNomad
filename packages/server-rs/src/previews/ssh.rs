//! One OpenSSH forward per saved destination. Reqwest retains the URL's Host and TLS name.
mod config;
mod pipe;
pub(super) use config::hosts;
#[cfg(test)]
pub(super) mod tests;

use std::{
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};

use reqwest::Url;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStderr, Command},
    sync::{mpsc, watch},
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;

const CONNECT_SECONDS: u64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Error {
    Invalid,
    Unavailable,
    HostKey,
    Auth,
    Network,
    Certificate,
    PinMismatch,
    Credentials,
    Identity,
}
impl Error {
    pub(super) fn code(self) -> &'static str {
        match self {
            Self::Invalid => "invalid",
            Self::Unavailable => "ssh_unavailable",
            Self::HostKey => "ssh_host_key",
            Self::Auth => "ssh_auth",
            Self::Network => "unreachable",
            Self::Certificate => "tls_error",
            Self::PinMismatch => "tls_pin_mismatch",
            Self::Credentials => "needs_credentials",
            Self::Identity => "unknown_server",
        }
    }
}

fn destination(host: &str) -> bool {
    fn token(value: &str, extra: &[u8]) -> bool {
        !value.starts_with('-')
            && !value.is_empty()
            && value.bytes().all(|b| b.is_ascii_alphanumeric() || extra.contains(&b))
    }
    if host.len() > 255 {
        return false;
    }
    let (uri, host) = match host.strip_prefix("ssh://") {
        Some(host) => (true, host),
        None => (false, host),
    };
    let host = if let Some((user, host)) = host.split_once('@') {
        if !token(user, b"_.-+") {
            return false;
        }
        host
    } else {
        host
    };
    let (address, port) = if let Some(rest) = host.strip_prefix('[') {
        let Some((address, suffix)) = rest.split_once(']') else { return false };
        if address.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        let port = if suffix.is_empty() {
            None
        } else if uri {
            suffix.strip_prefix(':')
        } else {
            return false;
        };
        if !suffix.is_empty() && port.is_none() {
            return false;
        }
        ("ipv6", port)
    } else if !uri && host.parse::<std::net::Ipv6Addr>().is_ok() {
        return true;
    } else if uri {
        host.split_once(':').map_or((host, None), |(host, port)| (host, Some(port)))
    } else {
        (host, None)
    };
    token(address, b"_.-")
        && port.is_none_or(|port| {
            !port.is_empty()
                && port.bytes().all(|b| b.is_ascii_digit())
                && port.parse::<u16>().is_ok_and(|port| port != 0)
        })
}

fn args(host: &str, target: &Url) -> Result<Vec<String>, Error> {
    let remote = target.host_str().ok_or(Error::Invalid)?;
    let remote_port = target.port_or_known_default().filter(|p| *p != 0).ok_or(Error::Invalid)?;
    // The local-forward operand has its own grammar; a valid URL host is not necessarily safe here.
    let safe_target =
        remote.starts_with('[') || remote.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
    if !destination(host) || !safe_target || !matches!(target.scheme(), "http" | "https") {
        return Err(Error::Invalid);
    }
    let options = [
        "-o",
        "LogLevel=DEBUG2",
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "ExitOnForwardFailure=yes",
        "-o",
        "ControlMaster=no",
        "-o",
        "ControlPath=none",
        "-o",
        "ForkAfterAuthentication=no",
        "-o",
        "PermitLocalCommand=no",
        "-o",
        "ForwardAgent=no",
        "-o",
        "ForwardX11=no",
        "-o",
        "ClearAllForwardings=yes",
        "-o",
        "UpdateHostKeys=no",
        "-o",
        "ConnectTimeout=15",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=3",
        "-W",
    ];
    let forward = format!("{remote}:{remote_port}");
    Ok(options.into_iter().chain([forward.as_str(), "--", host]).map(str::to_owned).collect())
}

fn failure(log: &[u8]) -> Error {
    let lower = String::from_utf8_lossy(log).to_ascii_lowercase();
    if lower.contains("host key verification failed")
        || lower.contains("remote host identification has changed")
        || lower.lines().any(|line| line.starts_with("no ") && line.contains(" host key is known"))
    {
        Error::HostKey
    } else if lower.contains("permission denied") || lower.contains("too many authentication failures") {
        Error::Auth
    } else {
        Error::Network
    }
}

pub(super) struct Tunnel {
    pub(super) until: CancellationToken,
    ready: watch::Receiver<Option<Result<pipe::Endpoint, Error>>>,
    identity: Arc<std::sync::OnceLock<Vec<u8>>>,
    done: CancellationToken,
    once: mpsc::Sender<pipe::Listener>,
    pub(super) decoded: tokio::sync::OnceCell<reqwest::Client>,
    pub(super) raw: tokio::sync::OnceCell<reqwest::Client>,
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.until.cancel();
    }
}

impl Tunnel {
    pub(super) fn start(host: String, target: Url) -> Self {
        #[cfg(windows)]
        let binary = "ssh.exe";
        #[cfg(not(windows))]
        let binary = "ssh";
        Self::spawn(host, target, move |argv| {
            let path = std::env::var_os("PATH").unwrap_or_default();
            #[cfg(windows)]
            let system = std::env::var_os("SystemRoot")
                .map(std::path::PathBuf::from)
                .filter(|root| root.is_absolute())
                .map(|root| root.join("System32/OpenSSH"));
            #[cfg(not(windows))]
            let system = None::<std::path::PathBuf>;
            let binary = system
                .into_iter()
                .chain(std::env::split_paths(&path))
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(binary))
                .find(|path| path.is_file());
            let Some(binary) = binary else { return Err(Error::Unavailable) };
            let mut command = crate::bench::command(binary);
            command.args(argv);
            Ok(command)
        })
    }

    fn spawn(
        host: String,
        target: Url,
        command: impl Fn(&[String]) -> Result<Command, Error> + Send + Sync + 'static,
    ) -> Self {
        let until = CancellationToken::new();
        let (output, ready) = watch::channel(None);
        let stop = until.clone();
        let done = CancellationToken::new();
        let finished = done.clone();
        let identity = Arc::new(std::sync::OnceLock::new());
        let observed = identity.clone();
        let (once, single_channels) = mpsc::channel(16);
        tokio::spawn(async move {
            let result = run(Arc::new(command), &host, &target, &output, &observed, single_channels, &stop).await;
            if let Err(error) = result {
                output.send_replace(Some(Err(error)));
            }
            stop.cancel();
            finished.cancel();
        });
        Self { until, ready, identity, done, once, decoded: Default::default(), raw: Default::default() }
    }

    pub(super) fn failed(&self) -> bool {
        self.until.is_cancelled() || self.ready.borrow().as_ref().is_some_and(Result::is_err)
    }

    pub(super) async fn closed(&self) {
        self.done.cancelled().await;
    }
    pub(super) fn finished(&self) -> bool {
        self.done.is_cancelled()
    }

    pub(super) fn host_key(&self) -> Option<&[u8]> {
        self.identity.get().map(Vec::as_slice)
    }

    async fn endpoint(&self) -> Result<pipe::Endpoint, Error> {
        let mut ready = self.ready.clone();
        let state = ready.wait_for(Option::is_some).await.map_err(|_| Error::Network)?;
        let endpoint = state.clone().ok_or(Error::Network)??;
        if self.until.is_cancelled() {
            return Err(Error::Network);
        }
        Ok(endpoint)
    }

    pub(super) async fn attach(&self, builder: reqwest::ClientBuilder) -> Result<reqwest::Client, Error> {
        self.endpoint().await?.client(builder).build().map_err(|_| Error::Network)
    }

    /// The caller attests and sends secrets over one physical SSH channel. If the peer closes
    /// that channel, this client cannot reconnect invisibly to a different installation.
    pub(super) async fn attach_once(&self, builder: reqwest::ClientBuilder) -> Result<reqwest::Client, Error> {
        self.endpoint().await?;
        let listener = pipe::Listener::open()?;
        let client = listener.endpoint().client(builder).build().map_err(|_| Error::Network)?;
        self.once.try_send(listener).map_err(|_| Error::Network)?;
        Ok(client)
    }
}

type Spawn = Arc<dyn Fn(&[String]) -> Result<Command, Error> + Send + Sync>;

async fn run(
    command: Spawn,
    host: &str,
    target: &Url,
    output: &watch::Sender<Option<Result<pipe::Endpoint, Error>>>,
    observed: &std::sync::OnceLock<Vec<u8>>,
    single_channels: mpsc::Receiver<pipe::Listener>,
    until: &CancellationToken,
) -> Result<(), Error> {
    let argv = Arc::new(args(host, target)?);
    let broker = pipe::Listener::open()?;
    let mut initial = SshProcess::open(&command, &argv)?;
    let ready = tokio::select! {
        biased;
        _ = until.cancelled() => Err(Error::Network),
        result = initial.ready() => result,
    };
    let identity = match ready {
        Ok(identity) => identity,
        Err(error) => {
            initial.close().await;
            return Err(error);
        }
    };
    let _ = observed.set(identity.clone());
    output.send_replace(Some(Ok(broker.endpoint())));
    serve(broker, Transport { command, argv, initial: Mutex::new(Some(initial)), identity }, single_channels, until)
        .await
}

struct SshProcess {
    child: Child,
    group: Option<crate::shared::process_group::Group>,
    stderr: ChildStderr,
    #[cfg(test)]
    fixture: bool,
}

impl Drop for SshProcess {
    fn drop(&mut self) {
        if let Some(group) = self.group.take() {
            group.kill();
        }
    }
}

impl SshProcess {
    fn open(command: &Spawn, argv: &[String]) -> Result<Self, Error> {
        let mut command = command(argv)?;
        #[cfg(test)]
        let fixture = command.as_std().get_envs().any(|(key, _)| key == "CN_SSH_FIXTURE_MODE");
        command
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        crate::shared::process_group::prepare(&mut command);
        let mut child = crate::bench::spawn(&mut command).map_err(|_| Error::Unavailable)?;
        let group = crate::shared::process_group::Group::adopt(&mut child).ok_or(Error::Unavailable)?;
        let stderr = child.stderr.take().ok_or(Error::Unavailable)?;
        Ok(Self {
            child,
            group: Some(group),
            stderr,
            #[cfg(test)]
            fixture,
        })
    }

    async fn ready(&mut self) -> Result<Vec<u8>, Error> {
        let wait = async {
            let mut log = Vec::new();
            let mut identity = None;
            let mut chunk = [0; 2048];
            loop {
                let n = self.stderr.read(&mut chunk).await.map_err(|_| Error::Network)?;
                if n == 0 {
                    return Err(failure(&log));
                }
                log.extend_from_slice(&chunk[..n]);
                for line in log.split_inclusive(|b| *b == b'\n').filter(|line| line.ends_with(b"\n")) {
                    if let Some(key) = line
                        .strip_prefix(b"debug1: Server host key: ")
                        .or_else(|| line.strip_prefix(b"debug1: Server host certificate: "))
                    {
                        identity = Some(key.to_vec());
                    }
                }
                if log.split(|b| *b == b'\n').any(|line| line.starts_with(b"debug2: channel 0: open confirm rwindow "))
                {
                    #[cfg(test)]
                    if self.fixture {
                        let output = self.child.stdout.as_mut().ok_or(Error::Network)?;
                        let mut line = Vec::new();
                        loop {
                            let byte = output.read_u8().await.map_err(|_| Error::Network)?;
                            line.push(byte);
                            if byte == b'\n' {
                                if line.starts_with(b"CN_SSH_FIXTURE_STDOUT") {
                                    break;
                                }
                                line.clear();
                            }
                            if line.len() > 4096 {
                                return Err(Error::Network);
                            }
                        }
                    }
                    return identity.ok_or(Error::HostKey);
                }
                if log.len() > 16_384 {
                    log.drain(..log.len() - 16_384);
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(CONNECT_SECONDS), wait).await.unwrap_or(Err(Error::Network))
    }

    async fn copy(&mut self, socket: &mut pipe::Connection) -> std::io::Result<()> {
        use std::io::ErrorKind::BrokenPipe;
        let mut input = self.child.stdin.take().ok_or(BrokenPipe)?;
        let mut output = self.child.stdout.take().ok_or(BrokenPipe)?;
        let (mut from_client, mut to_client) = tokio::io::split(socket);
        let mut sink = tokio::io::sink();
        let upload = async {
            tokio::io::copy(&mut from_client, &mut input).await?;
            input.shutdown().await
        };
        let download = async {
            tokio::io::copy(&mut output, &mut to_client).await?;
            to_client.shutdown().await
        };
        let drain = async {
            let _ = tokio::io::copy(&mut self.stderr, &mut sink).await;
            std::future::pending::<()>().await;
        };
        tokio::select! {
            result = upload => result,
            result = download => result,
            _ = drain => Ok(()),
        }
    }

    async fn close(mut self) {
        if let Some(group) = self.group.take() {
            group.kill();
        }
        let _ = self.child.wait().await;
    }
}

// The backend-owned IPC endpoint retains the permission boundary on platforms where OpenSSH's
// connection multiplexing is unavailable. Each stdio channel forwards the same pinned target.
struct Transport {
    command: Spawn,
    argv: Arc<Vec<String>>,
    initial: Mutex<Option<SshProcess>>,
    identity: Vec<u8>,
}

impl Transport {
    async fn relay(&self, mut socket: pipe::Connection, stop: &CancellationToken) -> Result<(), Error> {
        if stop.is_cancelled() {
            return Ok(());
        }
        let warm = self.initial.lock().unwrap().take();
        let (mut process, authenticate) = match warm {
            Some(process) => (process, false),
            None => (SshProcess::open(&self.command, &self.argv)?, true),
        };
        let relay = async {
            if authenticate && process.ready().await? != self.identity {
                return Err(Error::HostKey);
            }
            let _ = process.copy(&mut socket).await;
            Ok(())
        };
        let result = tokio::select! {
            biased;
            _ = stop.cancelled() => Ok(()),
            result = relay => result,
        };
        process.close().await;
        result
    }
}

async fn serve(
    mut broker: pipe::Listener,
    transport: Transport,
    mut single_channels: mpsc::Receiver<pipe::Listener>,
    until: &CancellationToken,
) -> Result<(), Error> {
    let transport = Arc::new(transport);
    let mut tasks = JoinSet::new();
    let result = loop {
        tokio::select! {
            biased;
            _ = until.cancelled() => break Ok(()),
            result = tasks.join_next(), if !tasks.is_empty() => {
                if let Some(Ok(Err(error))) = result {
                    break Err(error);
                }
            }
            request = single_channels.recv() => {
                let Some(mut listener) = request else { break Ok(()); };
                if tasks.len() >= 32 { continue; }
                let (transport, stop) = (transport.clone(), until.clone());
                tasks.spawn(async move {
                    let accept = async {
                        loop {
                            if let Some(socket) = listener.accept().await? { return Ok::<_, std::io::Error>(socket); }
                        }
                    };
                    let socket = tokio::select! {
                        _ = stop.cancelled() => return Ok(()),
                        result = tokio::time::timeout(Duration::from_secs(CONNECT_SECONDS), accept) => {
                            let Ok(Ok(socket)) = result else { return Ok(()); };
                            socket
                        }
                    };
                    drop(listener);
                    transport.relay(socket, &stop).await
                });
            }
            result = broker.accept() => {
                let socket = match result {
                    Ok(Some(socket)) => socket,
                    Ok(None) => continue,
                    Err(_) => break Err(Error::Network),
                };
                if tasks.len() >= 32 { continue; }
                let (transport, stop) = (transport.clone(), until.clone());
                tasks.spawn(async move { transport.relay(socket, &stop).await });
            }
        }
    };
    until.cancel();
    tasks.join_all().await;
    let warm = transport.initial.lock().unwrap().take();
    if let Some(warm) = warm {
        warm.close().await;
    }
    result
}

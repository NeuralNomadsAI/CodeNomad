use super::Error;
use std::io;

#[derive(Clone)]
pub(super) struct Endpoint(String);

impl Endpoint {
    pub(super) fn client(&self, builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
        #[cfg(unix)]
        return builder.unix_socket(self.0.clone());
        #[cfg(windows)]
        return builder.windows_named_pipe(std::ffi::OsString::from(&self.0));
    }
}

#[cfg(unix)]
pub(super) type Connection = tokio::net::UnixStream;
#[cfg(windows)]
pub(super) type Connection = tokio::net::windows::named_pipe::NamedPipeServer;

pub(super) struct Listener {
    endpoint: Endpoint,
    #[cfg(unix)]
    socket: tokio::net::UnixListener,
    #[cfg(windows)]
    next: Connection,
}

impl Listener {
    pub(super) fn open() -> Result<Self, Error> {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|_| Error::Unavailable)?;
        let id = uuid::Uuid::from_bytes(random).simple();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            let root = std::env::temp_dir();
            let root = if root.as_os_str().len() <= 60 { root } else { std::path::PathBuf::from("/tmp") };
            let dir = root.join(format!("cn-ssh-{id}"));
            let path = dir.join("s");
            let endpoint = Endpoint(path.to_str().ok_or(Error::Unavailable)?.to_owned());
            std::fs::DirBuilder::new().mode(0o700).create(&dir).map_err(|_| Error::Unavailable)?;
            let socket = match tokio::net::UnixListener::bind(&path) {
                Ok(socket) => socket,
                Err(_) => {
                    let _ = std::fs::remove_dir(&dir);
                    return Err(Error::Unavailable);
                }
            };
            Ok(Self { endpoint, socket })
        }
        #[cfg(windows)]
        {
            let endpoint = Endpoint(format!(r"\\.\pipe\codenomad-ssh-{id}"));
            let next = create_pipe(&endpoint.0, true).map_err(|_| Error::Unavailable)?;
            Ok(Self { endpoint, next })
        }
    }

    pub(super) fn endpoint(&self) -> Endpoint {
        self.endpoint.clone()
    }

    pub(super) async fn accept(&mut self) -> io::Result<Option<Connection>> {
        #[cfg(unix)]
        {
            let (socket, _) = self.socket.accept().await?;
            let ours = socket
                .peer_cred()
                .ok()
                .and_then(|peer| peer.pid())
                .is_some_and(|pid| u32::try_from(pid).ok() == Some(std::process::id()));
            return Ok(ours.then_some(socket));
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
            self.next.connect().await?;
            let next = create_pipe(&self.endpoint.0, false)?;
            let connected = std::mem::replace(&mut self.next, next);
            let mut pid = 0;
            // The kernel reports the client of this connected, owned pipe instance.
            let ours = unsafe { GetNamedPipeClientProcessId(connected.as_raw_handle(), &mut pid) } != 0
                && pid == std::process::id();
            Ok(ours.then_some(connected))
        }
    }
}

#[cfg(unix)]
impl Drop for Listener {
    fn drop(&mut self) {
        let path = std::path::Path::new(&self.endpoint.0);
        let _ = std::fs::remove_file(path);
        if let Some(dir) = path.parent() {
            let _ = std::fs::remove_dir(dir);
        }
    }
}

#[cfg(windows)]
fn create_pipe(path: &str, first: bool) -> io::Result<Connection> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW, SECURITY_ATTRIBUTES},
    };
    let rule: Vec<u16> = "D:P(A;;GA;;;OW)(A;;GA;;;SY)".encode_utf16().chain([0]).collect();
    // The owner-only descriptor is live for CreateNamedPipe's synchronous call.
    unsafe {
        let mut descriptor = std::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(rule.as_ptr(), 1, &mut descriptor, std::ptr::null_mut())
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let result = tokio::net::windows::named_pipe::ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(path, (&raw mut attributes).cast());
        LocalFree(descriptor);
        result
    }
}

//! [`PhoneAccess`]: the switch, the token and the LAN listener (docs/BEHAVIOR.md, B.7).
//!
//! The methods that change something take the board's [`AppState`] (to store and to build
//! the LAN router) and run on a blocking thread inside the runtime, as store calls do.
//! Changes are serialized by one lock; [`PhoneAccess::accepts`], called on every LAN
//! request, only takes the short state lock.

use std::net::SocketAddr;
use std::sync::{Mutex, MutexGuard};

use axum::http::StatusCode;
use serde::Serialize;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::addr::{LanIp, lan_port};
use super::token;
use crate::api::{ApiError, ApiResult, AppState, lan_router};
use crate::store::phone as stored;

/// What `GET /api/phone-access` shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Status {
    pub enabled: bool,
    /// The pairing URL the QR code holds, while the LAN listener runs.
    pub url: Option<String>,
    /// `ip:port` of the LAN listener while it runs.
    pub listening_on: Option<String>,
    /// Why phone access cannot run, or the last start failure.
    pub error: Option<String>,
}

#[derive(Default)]
struct Inner {
    enabled: bool,
    token: Option<String>,
    listening_on: Option<SocketAddr>,
    error: Option<String>,
    server: Option<JoinHandle<()>>,
}

pub struct PhoneAccess {
    /// The board's own listen address (`host:port`).
    listen: String,
    lan_ip: LanIp,
    inner: Mutex<Inner>,
    /// Held while a change runs, so two changes never interleave.
    change: Mutex<()>,
    /// Bumped when the token stops being valid; LAN WebSocket clients end on it.
    epoch: watch::Sender<u64>,
    /// Tests only ([`PhoneAccess::with_reserved`]): a socket already bound to the LAN
    /// address and port, not listening yet. The first start listens on it, so its port is
    /// held from the moment the test set it up; later starts bind the port again.
    reserved: Mutex<Option<tokio::net::TcpSocket>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl PhoneAccess {
    /// Off, for a board listening on `listen`.
    pub fn new(listen: &str, lan_ip: LanIp) -> Self {
        PhoneAccess {
            listen: listen.to_string(),
            lan_ip,
            inner: Mutex::default(),
            change: Mutex::default(),
            epoch: watch::Sender::new(0),
            reserved: Mutex::default(),
        }
    }

    /// Off, as [`PhoneAccess::new`], with the LAN port already held by `socket` (bound, not
    /// listening). The first start listens on it instead of binding the port then, so no
    /// other socket can take the port in between. A socket bound elsewhere than the address
    /// the LAN listener would bind (the LAN IP read at start and the board's port) is
    /// refused at that start, with the error shown.
    #[cfg(test)]
    pub(crate) fn with_reserved(
        listen: &str,
        lan_ip: LanIp,
        socket: tokio::net::TcpSocket,
    ) -> Self {
        let phone = Self::new(listen, lan_ip);
        *lock(&phone.reserved) = Some(socket);
        phone
    }

    pub fn status(&self) -> Status {
        let inner = lock(&self.inner);
        let url = match (&inner.listening_on, &inner.token) {
            (Some(addr), Some(t)) => Some(format!("http://{addr}/pair?token={t}")),
            _ => None,
        };
        Status {
            enabled: inner.enabled,
            url,
            listening_on: inner.listening_on.map(|a| a.to_string()),
            error: inner.error.clone().or_else(|| lan_port(&self.listen).err()),
        }
    }

    /// Whether one of the `presented` tokens is the current one. Always false while off.
    pub fn accepts<'a>(&self, presented: impl IntoIterator<Item = &'a str>) -> bool {
        let inner = lock(&self.inner);
        let Some(current) = inner.token.as_deref() else {
            return false;
        };
        // Every candidate is compared, so the time does not say which one matched.
        presented
            .into_iter()
            .fold(false, |ok, p| token::same(p, current) | ok)
    }

    /// A receiver that changes when the current token stops being valid.
    pub fn closed(&self) -> watch::Receiver<u64> {
        self.epoch.subscribe()
    }

    /// At `kanbot serve` start: when phone access was left on, start the LAN listener with
    /// the stored token. A failure is logged and shown in Settings; the board still starts.
    pub fn restore(&self, state: &AppState) -> ApiResult<Status> {
        let _change = lock(&self.change);
        let saved = state.store.read(stored::saved)?;
        if !saved.enabled {
            return Ok(self.status());
        }
        let token = match saved.token {
            Some(t) => t,
            None => {
                let t = token::generate().map_err(internal)?;
                state.store.write(|tx| stored::set_token(tx, &t))?;
                t
            }
        };
        {
            let mut inner = lock(&self.inner);
            inner.enabled = true;
            inner.token = Some(token);
        }
        self.listen_now(state);
        Ok(self.status())
    }

    /// `PATCH /api/phone-access {"enabled": true}`: a new token and the LAN listener. A
    /// board that is not on loopback with a fixed port is refused (409) and nothing is
    /// stored; a missing address or a bind failure leaves it on with the error shown.
    pub fn turn_on(&self, state: &AppState) -> ApiResult<Status> {
        let _change = lock(&self.change);
        lan_port(&self.listen).map_err(|e| ApiError::status(StatusCode::CONFLICT, e))?;
        let (enabled, listening) = {
            let inner = lock(&self.inner);
            (inner.enabled, inner.listening_on.is_some())
        };
        if enabled && listening {
            return Ok(self.status());
        }
        if !enabled {
            let t = token::generate().map_err(internal)?;
            state.store.write(|tx| stored::turn_on(tx, &t))?;
            let mut inner = lock(&self.inner);
            inner.enabled = true;
            inner.token = Some(t);
        }
        self.listen_now(state);
        Ok(self.status())
    }

    /// `PATCH /api/phone-access {"enabled": false}`: close the LAN listener, drop its
    /// WebSocket clients and delete the token, so every phone has to scan again.
    pub fn turn_off(&self, state: &AppState) -> ApiResult<Status> {
        let _change = lock(&self.change);
        state.store.write(|tx| stored::turn_off(tx))?;
        let old = std::mem::take(&mut *lock(&self.inner));
        self.epoch.send_modify(|n| *n += 1);
        stop(old.server);
        let was_on = old.enabled;
        if was_on {
            tracing::info!("phone access: off");
        }
        Ok(self.status())
    }

    /// `POST /api/phone-access/rotate` (Disconnect phones): a new token; paired phones and
    /// their WebSocket connections are cut off, the listener stays.
    pub fn rotate(&self, state: &AppState) -> ApiResult<Status> {
        let _change = lock(&self.change);
        if !lock(&self.inner).enabled {
            return Err(ApiError::status(
                StatusCode::CONFLICT,
                "phone access is off".to_string(),
            ));
        }
        let t = token::generate().map_err(internal)?;
        state.store.write(|tx| stored::set_token(tx, &t))?;
        lock(&self.inner).token = Some(t);
        self.epoch.send_modify(|n| *n += 1);
        tracing::info!("phone access: phones disconnected (new pairing code)");
        Ok(self.status())
    }

    /// (Re)start the LAN listener on this machine's address, read now. Never retried.
    fn listen_now(&self, state: &AppState) {
        let old = lock(&self.inner).server.take();
        stop(old);
        let started = lan_port(&self.listen).and_then(|port| {
            let ip = (self.lan_ip)()?;
            let addr = SocketAddr::from((ip, port));
            let listener = match lock(&self.reserved).take() {
                Some(socket) => listen(reserved_at(socket, addr)?, addr)?,
                None => bind(addr)?,
            };
            let app = lan_router(state.clone(), addr);
            let server = tokio::spawn(async move {
                if let Err(e) = axum::serve(listener, app).await {
                    tracing::warn!("phone access: the listener on {addr} stopped: {e}");
                }
            });
            Ok((addr, server))
        });
        let mut inner = lock(&self.inner);
        match started {
            Ok((addr, server)) => {
                tracing::info!("phone access: listening on http://{addr}");
                inner.listening_on = Some(addr);
                inner.server = Some(server);
                inner.error = None;
            }
            Err(e) => {
                tracing::warn!("phone access: {e}");
                inner.listening_on = None;
                inner.error = Some(e);
            }
        }
    }
}

/// End a LAN accept loop and wait until its socket is closed. Connections it already
/// accepted are refused from now on by the token check.
fn stop(server: Option<JoinHandle<()>>) {
    if let Some(server) = server {
        server.abort();
        let _ = tokio::runtime::Handle::current().block_on(server);
    }
}

fn internal(msg: String) -> ApiError {
    ApiError::status(StatusCode::INTERNAL_SERVER_ERROR, msg)
}

/// A listening socket on `addr`, with `SO_REUSEADDR` so that turning phone access off and on
/// again does not wait for old connections.
fn bind(addr: SocketAddr) -> Result<tokio::net::TcpListener, String> {
    let fail = |e: std::io::Error| format!("cannot listen on {addr}: {e}");
    let socket = tokio::net::TcpSocket::new_v4().map_err(fail)?;
    socket.set_reuseaddr(true).map_err(fail)?;
    socket.bind(addr).map_err(fail)?;
    listen(socket, addr)
}

/// The reserved `socket`, when it is bound to `addr`: the address the status, the pairing
/// URL and the LAN router's host check all use.
fn reserved_at(
    socket: tokio::net::TcpSocket,
    addr: SocketAddr,
) -> Result<tokio::net::TcpSocket, String> {
    let fail = |e: String| format!("cannot listen on {addr}: {e}");
    match socket.local_addr() {
        Ok(bound) if bound == addr => Ok(socket),
        Ok(bound) => Err(fail(format!("the reserved socket is bound to {bound}"))),
        Err(e) => Err(fail(e.to_string())),
    }
}

/// Start accepting on a socket that is bound to `addr`. `SO_REUSEADDR` is set here too, so a
/// socket that was bound without it (a reserved one, kept exclusive while it waits) listens
/// as [`bind`]'s do, and the connections it accepts inherit it.
fn listen(
    socket: tokio::net::TcpSocket,
    addr: SocketAddr,
) -> Result<tokio::net::TcpListener, String> {
    let fail = |e: std::io::Error| format!("cannot listen on {addr}: {e}");
    socket.set_reuseaddr(true).map_err(fail)?;
    socket.listen(1024).map_err(fail)
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;
    use std::os::fd::AsRawFd;

    use super::*;

    fn reuseaddr(socket: &impl AsRawFd) -> bool {
        let mut on: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        // SAFETY: a live socket fd, and `on`/`len` are a c_int and its size.
        let rc = unsafe {
            libc::getsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_REUSEADDR,
                (&mut on as *mut libc::c_int).cast(),
                &mut len,
            )
        };
        assert_eq!(rc, 0, "getsockopt: {}", std::io::Error::last_os_error());
        on != 0
    }

    #[tokio::test]
    async fn a_reserved_socket_listens_with_reuseaddr_as_a_bound_one_does() {
        // Reserved without SO_REUSEADDR, so that no other socket can share the port while
        // it waits (Linux lets two SO_REUSEADDR sockets bind one address until one listens).
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket
            .bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .unwrap();
        assert!(!socket.reuseaddr().unwrap());
        let addr = socket.local_addr().unwrap();
        let reserved = listen(socket, addr).unwrap();
        // Listening, it carries the flag as bind() sets it, and so do the connections it
        // accepts: their TIME_WAIT does not block the next start after an off (Linux).
        assert!(reuseaddr(&reserved));
        let bound = bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
        assert!(reuseaddr(&bound));
    }
}

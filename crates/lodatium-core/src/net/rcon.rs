use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use lodatium_config::RconConfig;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tracing::{debug, error, info, warn};

use crate::command::{CommandSender, handle_command};
use crate::server::Server;

const MAX_FRAME_LEN: usize = 4096;
const MIN_FRAME_LEN: usize = 10;
const MAX_RESPONSE_PAYLOAD: usize = 4096;
const MAX_CONCURRENT_CLIENTS: usize = 32;

const SERVERDATA_AUTH: i32 = 3;
const SERVERDATA_AUTH_RESPONSE: i32 = 2;
const SERVERDATA_EXECCOMMAND: i32 = 2;
const SERVERDATA_RESPONSE_VALUE: i32 = 0;

struct RconPacket {
    request_id: i32,
    packet_type: i32,
    payload: String,
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    let max_len = a.len().max(b.len());
    for i in 0..max_len {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= usize::from(x ^ y);
    }
    diff == 0
}

fn chunk_utf8(s: &str, max_bytes: usize) -> Vec<&str> {
    if s.is_empty() || max_bytes == 0 {
        return vec![""];
    }
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < s.len() {
        let mut end = (start + max_bytes).min(s.len());
        while end > start && !s.is_char_boundary(end) {
            end -= 1;
        }
        if end == start {
            // Advance by one full character if max_bytes is smaller than a single scalar value.
            if let Some(ch) = s[start..].chars().next() {
                end = start + ch.len_utf8();
            } else {
                break;
            }
        }
        chunks.push(&s[start..end]);
        start = end;
    }
    chunks
}

async fn read_packet(stream: &mut TcpStream) -> io::Result<Option<RconPacket>> {
    let len = match stream.read_i32_le().await {
        Ok(len) => len,
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err),
    };
    if len < 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "negative RCON frame length",
        ));
    }
    let len = len as usize;
    if !(MIN_FRAME_LEN..=MAX_FRAME_LEN).contains(&len) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("RCON frame length {len} out of bounds"),
        ));
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf).await?;
    let request_id = i32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    let packet_type = i32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
    let payload_end = len - 2;
    if buf[payload_end] != 0 || buf[payload_end + 1] != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing RCON null terminators",
        ));
    }
    let payload = String::from_utf8(buf[8..payload_end].to_vec()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "RCON payload is not valid UTF-8",
        )
    })?;
    Ok(Some(RconPacket {
        request_id,
        packet_type,
        payload,
    }))
}

async fn write_packet(
    stream: &mut TcpStream,
    request_id: i32,
    packet_type: i32,
    payload: &[u8],
) -> io::Result<()> {
    let frame_len = MIN_FRAME_LEN.saturating_add(payload.len());
    let len_i32 = i32::try_from(frame_len)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "RCON response too large"))?;
    let mut buf = Vec::with_capacity(4 + frame_len);
    buf.extend_from_slice(&len_i32.to_le_bytes());
    buf.extend_from_slice(&request_id.to_le_bytes());
    buf.extend_from_slice(&packet_type.to_le_bytes());
    buf.extend_from_slice(payload);
    buf.extend_from_slice(&[0, 0]);
    stream.write_all(&buf).await?;
    stream.flush().await
}

struct ActiveClientGuard(Arc<AtomicUsize>);

impl Drop for ActiveClientGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

async fn authenticate_packet(stream: &mut TcpStream, packet: &RconPacket, password: &str) -> bool {
    if packet.packet_type == SERVERDATA_AUTH
        && !password.is_empty()
        && constant_time_eq(packet.payload.as_bytes(), password.as_bytes())
    {
        return write_packet(stream, packet.request_id, SERVERDATA_AUTH_RESPONSE, b"")
            .await
            .is_ok();
    }
    let _ = write_packet(stream, -1, SERVERDATA_AUTH_RESPONSE, b"").await;
    false
}

async fn execute_command_packet(
    stream: &mut TcpStream,
    server: &Arc<Server>,
    request_id: i32,
    payload: &str,
) -> bool {
    let command_line = payload.trim();
    let (sender, buffer) = CommandSender::rcon();
    let source = sender.into_source(server);
    if !command_line.is_empty() {
        handle_command(server, &source, command_line);
    }
    let output = {
        let mut guard = buffer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut *guard)
    };
    for chunk in chunk_utf8(output.trim_end_matches('\n'), MAX_RESPONSE_PAYLOAD) {
        if write_packet(
            stream,
            request_id,
            SERVERDATA_RESPONSE_VALUE,
            chunk.as_bytes(),
        )
        .await
        .is_err()
        {
            return false;
        }
    }
    true
}

async fn handle_client(mut stream: TcpStream, server: Arc<Server>, password: Arc<str>) {
    let mut authed = false;
    loop {
        let read_result = tokio::select! {
            res = read_packet(&mut stream) => res,
            () = server.stop_token.cancelled() => return,
        };
        let packet = match read_result {
            Ok(Some(packet)) => packet,
            Ok(None) => return,
            Err(err) => {
                debug!("RCON client error: {err}");
                return;
            }
        };

        if !authed {
            if !authenticate_packet(&mut stream, &packet, &password).await {
                return;
            }
            authed = true;
            continue;
        }

        let keep_open = match packet.packet_type {
            SERVERDATA_AUTH => authenticate_packet(&mut stream, &packet, &password).await,
            SERVERDATA_EXECCOMMAND => {
                execute_command_packet(&mut stream, &server, packet.request_id, &packet.payload)
                    .await
            }
            _ => write_packet(
                &mut stream,
                packet.request_id,
                SERVERDATA_RESPONSE_VALUE,
                b"",
            )
            .await
            .is_ok(),
        };
        if !keep_open {
            return;
        }
    }
}

pub(crate) async fn serve_listener(listener: TcpListener, server: Arc<Server>, password: String) {
    let password: Arc<str> = Arc::from(password);
    let active_clients = Arc::new(AtomicUsize::new(0));
    loop {
        let accepted = tokio::select! {
            result = listener.accept() => Some(result),
            () = server.stop_token.cancelled() => None,
        };
        let Some(Ok((stream, addr))) = accepted else {
            break;
        };
        if active_clients.load(Ordering::Acquire) >= MAX_CONCURRENT_CLIENTS {
            debug!("Rejecting RCON connection from {addr}: client limit reached");
            continue;
        }
        active_clients.fetch_add(1, Ordering::AcqRel);
        let guard = ActiveClientGuard(active_clients.clone());
        let client_server = server.clone();
        let client_password = password.clone();
        tokio::spawn(async move {
            let _guard = guard;
            handle_client(stream, client_server, client_password).await;
        });
    }
}

pub async fn start_rcon_handler(server: Arc<Server>, config: RconConfig) {
    if config.password.is_empty() {
        warn!("RCON is enabled but password is empty; refusing to start RCON listener");
        return;
    }
    let listener = match TcpListener::bind(config.address).await {
        Ok(listener) => listener,
        Err(err) => {
            error!(
                "Unable to bind RCON TCP socket on {}: {err}",
                config.address
            );
            return;
        }
    };
    if let Ok(local_addr) = listener.local_addr() {
        info!("RCON running on {local_addr}");
    }
    serve_listener(listener, server, config.password).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::ai::test_support;

    async fn read_test_packet(stream: &mut TcpStream) -> io::Result<Option<RconPacket>> {
        read_packet(stream).await
    }

    #[test]
    fn constant_time_compare_checks_content_and_length() {
        assert!(constant_time_eq(b"secret", b"secret"));
        assert!(!constant_time_eq(b"secret", b"secreT"));
        assert!(!constant_time_eq(b"secret", b"secret2"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn chunk_utf8_preserves_char_boundaries() {
        let input = "aéî";
        let chunks = chunk_utf8(input, 2);
        assert_eq!(chunks, vec!["a", "é", "î"]);
        assert_eq!(chunk_utf8("", 4096), vec![""]);
    }

    #[tokio::test]
    async fn rcon_rejects_wrong_password_and_unauthenticated_exec()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let handle = tokio::spawn(serve_listener(
            listener,
            server.clone(),
            "test-pass".to_string(),
        ));

        let mut wrong = TcpStream::connect(addr).await?;
        write_packet(&mut wrong, 7, SERVERDATA_AUTH, b"wrong").await?;
        let resp = read_test_packet(&mut wrong).await?.expect("auth response");
        assert_eq!(resp.request_id, -1);
        assert_eq!(resp.packet_type, SERVERDATA_AUTH_RESPONSE);
        assert!(read_test_packet(&mut wrong).await?.is_none());

        let mut unauth = TcpStream::connect(addr).await?;
        write_packet(&mut unauth, 9, SERVERDATA_EXECCOMMAND, b"list").await?;
        let resp = read_test_packet(&mut unauth).await?.expect("auth failure");
        assert_eq!(resp.request_id, -1);
        assert!(read_test_packet(&mut unauth).await?.is_none());

        server.stop_token.cancel();
        let _ = handle.await;
        Ok(())
    }

    #[tokio::test]
    async fn rcon_authenticates_and_executes_commands() -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let handle = tokio::spawn(serve_listener(
            listener,
            server.clone(),
            "test-pass".to_string(),
        ));

        let mut stream = TcpStream::connect(addr).await?;
        write_packet(&mut stream, 42, SERVERDATA_AUTH, b"test-pass").await?;
        let auth = read_test_packet(&mut stream).await?.expect("auth response");
        assert_eq!(auth.request_id, 42);
        assert_eq!(auth.packet_type, SERVERDATA_AUTH_RESPONSE);

        write_packet(&mut stream, 100, SERVERDATA_EXECCOMMAND, b"seed").await?;
        let seed_resp = read_test_packet(&mut stream).await?.expect("seed response");
        assert_eq!(seed_resp.request_id, 100);
        assert_eq!(seed_resp.packet_type, SERVERDATA_RESPONSE_VALUE);
        assert!(
            seed_resp.payload.contains("Seed"),
            "unexpected seed output: {}",
            seed_resp.payload
        );

        write_packet(&mut stream, 101, SERVERDATA_EXECCOMMAND, b"list").await?;
        let list_resp = read_test_packet(&mut stream).await?.expect("list response");
        assert_eq!(list_resp.request_id, 101);
        assert_eq!(list_resp.packet_type, SERVERDATA_RESPONSE_VALUE);
        assert!(!list_resp.payload.is_empty());

        server.stop_token.cancel();
        let _ = handle.await;
        Ok(())
    }
}

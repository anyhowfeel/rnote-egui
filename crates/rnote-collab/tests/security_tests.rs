use rnote_collab::secure::{HostKeys, Identity, Transport, accept_handshake, connect_handshake};
use rnote_collab::{
    CollabDocState, CollabError, HostConfig, JoinConfig, LanAnnouncement, P2pSession, PeerId,
    ShareCode, WireMessage, read_frame, write_frame,
};
use std::io::{Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

const TOKEN: &str = "Xk9mQ2vL7rT4wZp8Hn5c";

fn host() -> (P2pSession, rnote_collab::ShareCode) {
    P2pSession::host(
        HostConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            advertise_host: Some("127.0.0.1".to_string()),
            room_token: Some(TOKEN.to_string()),
            ..Default::default()
        },
        CollabDocState::new(PeerId(1)),
    )
    .unwrap()
}

fn handshake_pair(
    host_token: &str,
    guest_token: &str,
    pinned: Option<[u8; 32]>,
) -> (Result<Transport, CollabError>, bool) {
    let keys = HostKeys::generate().unwrap();
    let pinned = pinned.unwrap_or(keys.public);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let host_token = host_token.to_string();
    let server = thread::spawn(move || {
        let (s, _) = listener.accept().unwrap();
        accept_handshake(&s, &keys, Instant::now() + Duration::from_secs(5))
            .is_ok_and(|a| a.token.as_slice() == host_token.as_bytes())
    });
    let c = TcpStream::connect(addr).unwrap();
    let res = connect_handshake(
        &c,
        &Identity::generate().unwrap(),
        guest_token,
        &pinned,
        Instant::now() + Duration::from_secs(5),
    );
    (res, server.join().unwrap())
}

fn established_pair() -> (Transport, Transport) {
    let keys = HostKeys::generate().unwrap();
    let pinned = keys.public;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (s, _) = listener.accept().unwrap();
        accept_handshake(&s, &keys, Instant::now() + Duration::from_secs(5))
            .ok()
            .unwrap()
            .transport
    });
    let c = TcpStream::connect(addr).unwrap();
    let client = connect_handshake(
        &c,
        &Identity::generate().unwrap(),
        TOKEN,
        &pinned,
        Instant::now() + Duration::from_secs(5),
    )
    .unwrap();
    (client, server.join().unwrap())
}

fn ping(ts: u64) -> WireMessage {
    WireMessage::Ping { timestamp_ms: ts }
}

#[test]
fn handshake_succeeds_with_matching_token_and_key() {
    let (res, server_ok) = handshake_pair(TOKEN, TOKEN, None);
    assert!(res.is_ok() && server_ok);
}

#[test]
fn wrong_token_is_rejected_by_the_host() {
    let (_res, server_ok) = handshake_pair(TOKEN, "WRONGWRONGWRONGWRONG", None);
    assert!(!server_ok);

    let (host, mut code) = host();
    code.token = "WRONGWRONGWRONGWRONG".to_string();
    assert!(matches!(
        P2pSession::join(&code, JoinConfig::default()),
        Err(CollabError::HandshakeFailed(_))
    ));
    assert!(host.connected_peers().is_empty());
}

#[test]
fn mitm_with_wrong_host_key_is_rejected_by_the_guest() {
    let other = HostKeys::generate().unwrap();
    let (res, _) = handshake_pair(TOKEN, TOKEN, Some(other.public));
    match res {
        Err(CollabError::HandshakeFailed(m)) => assert!(m.contains("man-in-the-middle"), "{m}"),
        other => panic!("expected MITM rejection, got {:?}", other.is_ok()),
    }

    let (_host, mut code) = host();
    code.host_key = rnote_collab::ShareCode::new("h", 1, "t", other.public, None).host_key;
    assert!(matches!(
        P2pSession::join(&code, JoinConfig::default()),
        Err(CollabError::HandshakeFailed(m)) if m.contains("man-in-the-middle")
    ));
}

fn encrypt(client: &Transport, msgs: &[WireMessage]) -> Vec<u8> {
    let mut wire = Vec::new();
    for m in msgs {
        let mut w = client.writer(&mut wire);
        write_frame(&mut w, m).unwrap();
    }
    wire
}

#[test]
fn untouched_frames_decrypt_and_nothing_is_plaintext() {
    let (client, server) = established_pair();
    let wire = encrypt(&client, &[ping(41), ping(42)]);
    assert!(!wire.windows(4).any(|w| w == b"Ping"));
    let mut r = server.reader(Cursor::new(wire));
    assert!(matches!(
        read_frame(&mut r).unwrap(),
        WireMessage::Ping { timestamp_ms: 41 }
    ));
    assert!(matches!(
        read_frame(&mut r).unwrap(),
        WireMessage::Ping { timestamp_ms: 42 }
    ));
}

#[test]
fn tampered_frame_is_rejected() {
    let (client, server) = established_pair();
    let mut wire = encrypt(&client, &[ping(1)]);
    let last = wire.len() - 1;
    wire[last] ^= 0x01;
    assert!(read_frame(&mut server.reader(Cursor::new(wire))).is_err());
}

#[test]
fn replayed_and_reordered_frames_are_rejected() {
    let (client, server) = established_pair();
    let wire = encrypt(&client, &[ping(1)]);
    let replay = [wire.clone(), wire].concat();
    let mut r = server.reader(Cursor::new(replay));
    assert!(read_frame(&mut r).is_ok());
    assert!(read_frame(&mut r).is_err(), "replayed record accepted");

    let (client, server) = established_pair();
    let first = encrypt(&client, &[ping(1)]);
    let second = encrypt(&client, &[ping(2)]);
    let swapped = [second, first].concat();
    assert!(read_frame(&mut server.reader(Cursor::new(swapped))).is_err());
}

fn expect_closed(s: TcpStream) {
    expect_closed_after(s, Duration::from_secs(2));
}

#[test]
fn oversized_pre_auth_record_is_dropped() {
    let (host, _code) = host();
    let mut s = TcpStream::connect(host.local_addr()).unwrap();
    s.write_all(&60_000u32.to_be_bytes()).unwrap();
    let start = Instant::now();
    s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut b = [0u8; 8];
    assert!(matches!(s.read(&mut b), Ok(0) | Err(_)));
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "host waited for the body"
    );
}

#[test]
fn old_protocol_peer_gets_a_clear_error() {
    let (host, _code) = host();
    let mut s = TcpStream::connect(host.local_addr()).unwrap();
    let mut legacy_hello = vec![0u8; 100];
    legacy_hello[0] = 0x78;
    s.write_all(&(legacy_hello.len() as u32).to_be_bytes())
        .unwrap();
    s.write_all(&legacy_hello).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    match read_frame(&mut s) {
        Ok(WireMessage::Error { message }) => assert!(message.contains("version"), "{message}"),
        other => panic!("expected version error, got {other:?}"),
    }
}

#[test]
fn idle_unauthenticated_connections_are_capped() {
    let (host, _code) = host();
    let held: Vec<TcpStream> = (0..rnote_collab::transport::MAX_PREAUTH_CONNECTIONS)
        .map(|_| TcpStream::connect(host.local_addr()).unwrap())
        .collect();
    thread::sleep(Duration::from_millis(200));
    expect_closed(TcpStream::connect(host.local_addr()).unwrap());
    drop(held);
}

#[test]
fn handshake_deadline_frees_stalled_connections() {
    let (host, _code) = host();
    let stalled = TcpStream::connect(host.local_addr()).unwrap();
    let start = Instant::now();
    expect_closed_after(stalled, Duration::from_secs(8));
    assert!(start.elapsed() < Duration::from_secs(7));
}

fn expect_closed_after(mut s: TcpStream, max: Duration) {
    s.set_read_timeout(Some(max)).unwrap();
    let mut b = [0u8; 8];
    assert!(matches!(s.read(&mut b), Ok(0) | Err(_)));
}

#[test]
fn generated_tokens_are_long_unique_and_short_custom_ones_refused() {
    let new_token = || {
        P2pSession::host(
            HostConfig {
                bind_addr: "127.0.0.1:0".to_string(),
                ..Default::default()
            },
            CollabDocState::new(PeerId(1)),
        )
        .unwrap()
        .1
        .token
    };
    let (a, b) = (new_token(), new_token());
    assert_eq!(a.len(), 26);
    assert_ne!(a, b);
    let example = ShareCode::new("192.168.1.42", 48210, a, [1; 32], None);
    let encoded = example.encode();
    println!("Generated invite length: {}", encoded.len());
    assert_eq!(ShareCode::decode(&encoded).unwrap().token, example.token);

    let short = P2pSession::host(
        HostConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            room_token: Some("short".to_string()),
            ..Default::default()
        },
        CollabDocState::new(PeerId(1)),
    );
    assert!(short.is_err());

    for weak in [
        "aaaaaaaaaaaaaaaaaaaa",
        "abababababababababab",
        "SECRETSECRETSECRET12",
    ] {
        assert!(
            !rnote_collab::transport::is_strong_room_token(weak),
            "{weak}"
        );
    }
    assert!(rnote_collab::transport::is_strong_room_token(TOKEN));
}

#[test]
fn lan_announcement_carries_no_secret() {
    let ann = LanAnnouncement {
        session_id: "ABCD2345".into(),
        session_name: "s".into(),
        host_name: "h".into(),
        peer_count: 1,
        port: 1234,
        host: "10.0.0.1".into(),
    };
    let json = serde_json::to_string(&ann).unwrap();
    assert!(!json.contains("token") && !json.contains("RNOTE") && !json.contains("host_key"));
}

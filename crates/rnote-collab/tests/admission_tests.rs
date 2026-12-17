use rnote_collab::secure::{
    Identity, REKEY_RECORDS, Transport, accept_handshake, connect_handshake,
};
use rnote_collab::{
    CollabDocState, CollabError, HostConfig, InvitePolicy, JoinConfig, JoinDecision, JoinRequest,
    P2pSession, PeerId, SessionEvent, ShareCode, WireMessage, read_frame, write_frame,
};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const TOKEN: &str = "ABCDEFGHJKLMNPQRSTUV";

fn host(invite: InvitePolicy, require_approval: bool) -> (P2pSession, ShareCode) {
    P2pSession::host(
        HostConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            advertise_host: Some("127.0.0.1".to_string()),
            room_token: Some(TOKEN.to_string()),
            invite,
            require_approval,
            ..Default::default()
        },
        CollabDocState::new(PeerId(1)),
    )
    .unwrap()
}

const REUSABLE: InvitePolicy = InvitePolicy {
    ttl: None,
    single_use: false,
};
const SINGLE_USE: InvitePolicy = InvitePolicy {
    ttl: None,
    single_use: true,
};

fn guest(id: u64) -> JoinConfig {
    JoinConfig {
        peer_id: Some(PeerId(id)),
        ..Default::default()
    }
}

fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if pred() {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    pred()
}

fn next_request(host: &P2pSession) -> JoinRequest {
    let mut found = None;
    assert!(wait_until(Duration::from_secs(5), || {
        found = host.try_recv_events().into_iter().find_map(|e| match e {
            SessionEvent::JoinRequested(r) => Some(r),
            _ => None,
        });
        found.is_some()
    }));
    found.unwrap()
}

/// Joins from a helper thread while the host answers the request with `decision`.
fn join_decided(
    host: &P2pSession,
    code: &ShareCode,
    cfg: JoinConfig,
    decision: JoinDecision,
) -> (Result<P2pSession, CollabError>, JoinRequest) {
    let code = code.clone();
    let joiner = thread::spawn(move || P2pSession::join(&code, cfg));
    let request = next_request(host);
    host.resolve_join(request.id, decision).unwrap();
    (joiner.join().unwrap(), request)
}

fn raw_guest(code: &ShareCode, identity: &Identity) -> (TcpStream, Transport) {
    let stream = TcpStream::connect(code.socket_addr_string()).unwrap();
    let transport = connect_handshake(
        &stream,
        identity,
        &code.token,
        &code.host_key_bytes().unwrap(),
        Instant::now() + Duration::from_secs(5),
    )
    .unwrap();
    (stream, transport)
}

#[test]
fn expired_invite_is_rejected() {
    let (host, code) = host(
        InvitePolicy {
            ttl: Some(Duration::from_millis(300)),
            single_use: false,
        },
        false,
    );
    assert!(P2pSession::join(&code, guest(7)).is_ok());
    thread::sleep(Duration::from_millis(400));
    assert!(host.invite_status().is_none());
    assert!(matches!(
        P2pSession::join(&code, guest(8)),
        Err(CollabError::HandshakeFailed(m)) if m.contains("expired")
    ));
}

#[test]
fn single_use_invite_burns_but_sessions_survive() {
    let (host, code) = host(SINGLE_USE, false);
    let first = P2pSession::join(&code, guest(7)).unwrap();
    assert!(host.invite_status().is_none());
    assert!(matches!(
        P2pSession::join(&code, guest(8)),
        Err(CollabError::HandshakeFailed(_))
    ));
    assert!(first.is_running());
    assert_eq!(host.connected_peers().len(), 1);

    thread::sleep(Duration::from_millis(400));
    let fresh = host.new_invite(SINGLE_USE).unwrap();
    assert_ne!(fresh.token, code.token);
    assert!(P2pSession::join(&fresh, guest(9)).is_ok());
}

#[test]
fn revoke_all_kills_the_invite_and_denies_waiting_guests() {
    let (host, code) = host(REUSABLE, true);
    let waiting = {
        let code = code.clone();
        thread::spawn(move || P2pSession::join(&code, guest(7)))
    };
    next_request(&host);
    host.revoke_invites().unwrap();
    assert!(waiting.join().unwrap().is_err());
    assert!(P2pSession::join(&code, guest(8)).is_err());
}

#[test]
fn pending_guest_gets_no_data_until_approved() {
    let (host, code) = host(REUSABLE, true);
    let (stream, transport) = raw_guest(&code, &Identity::generate().unwrap());
    let mut reader = transport.reader(stream.try_clone().unwrap());
    let mut writer = transport.writer(stream.try_clone().unwrap());
    write_frame(
        &mut writer,
        &WireMessage::Hello {
            protocol_version: rnote_collab::PROTOCOL_VERSION,
            peer: rnote_collab::PeerInfo {
                peer_id: PeerId(7),
                name: "Mallory".into(),
                color: [0; 4],
                read_only: false,
            },
        },
    )
    .unwrap();

    let request = next_request(&host);
    assert_eq!(request.sas, transport.sas());
    assert_eq!(request.name, "Mallory");

    let op = host.with_doc_state(|s| s.local_insert(b"secret".to_vec(), 0));
    host.send_local_ops(vec![op]).unwrap();
    for _ in 0..8 {
        assert!(
            matches!(read_frame(&mut reader), Err(CollabError::Timeout)),
            "pending guest received data"
        );
    }
    assert!(host.connected_peers().is_empty());

    host.resolve_join(request.id, JoinDecision::AllowReadOnly)
        .unwrap();
    let WireMessage::Welcome { read_only, .. } = read_frame_blocking(&mut reader) else {
        panic!("expected Welcome after approval");
    };
    assert!(read_only);
}

fn read_frame_blocking(reader: &mut impl std::io::Read) -> WireMessage {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match read_frame(reader) {
            Err(CollabError::Timeout) if Instant::now() < deadline => {}
            other => return other.unwrap(),
        }
    }
}

#[test]
fn denied_guest_is_disconnected_and_cannot_retry_with_the_same_key() {
    let (host, code) = host(REUSABLE, true);
    let identity = Identity::generate().unwrap();
    let cfg = JoinConfig {
        identity: Some(identity.clone()),
        ..guest(7)
    };
    let (res, _) = join_decided(&host, &code, cfg.clone(), JoinDecision::Deny);
    assert!(matches!(res, Err(CollabError::HandshakeFailed(m)) if m.contains("declined")));
    assert!(host.connected_peers().is_empty());

    let again = P2pSession::join(&code, cfg);
    assert!(matches!(again, Err(CollabError::HandshakeFailed(m)) if m.contains("banned")));
}

#[test]
fn unanswered_request_times_out_without_banning() {
    let (host, code) = P2pSession::host(
        HostConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            advertise_host: Some("127.0.0.1".to_string()),
            require_approval: true,
            approval_timeout: Duration::from_millis(400),
            ..Default::default()
        },
        CollabDocState::new(PeerId(1)),
    )
    .unwrap();
    let identity = Identity::generate().unwrap();
    let cfg = JoinConfig {
        identity: Some(identity),
        ..guest(7)
    };
    assert!(P2pSession::join(&code, cfg.clone()).is_err());
    assert!(host.connected_peers().is_empty());
    host.try_recv_events();
    let (res, _) = join_decided(&host, &code, cfg, JoinDecision::Allow);
    res.unwrap();
}

#[test]
fn sas_matches_on_both_ends() {
    let (host, code) = host(REUSABLE, true);
    let (tx, rx) = mpsc::channel();
    let cfg = JoinConfig {
        sas_tx: Some(tx),
        ..guest(7)
    };
    let (res, request) = join_decided(&host, &code, cfg, JoinDecision::Allow);
    res.unwrap();
    let guest_sas = rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(guest_sas, request.sas);
    assert_eq!(guest_sas.len(), 7);
}

fn handshake(
    host_keys: &Identity,
    guest_keys: &Identity,
    expected_host: [u8; 32],
) -> (Transport, Transport) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let host_keys = host_keys.clone();
    let server = thread::spawn(move || {
        let (s, _) = listener.accept().unwrap();
        accept_handshake(&s, &host_keys, Instant::now() + Duration::from_secs(5))
            .ok()
            .unwrap()
            .transport
    });
    let c = TcpStream::connect(addr).unwrap();
    let client = connect_handshake(
        &c,
        guest_keys,
        TOKEN,
        &expected_host,
        Instant::now() + Duration::from_secs(5),
    )
    .unwrap();
    (client, server.join().unwrap())
}

#[test]
fn sas_differs_when_a_man_in_the_middle_splits_the_channel() {
    let (host_keys, guest_keys, mitm_keys) = (
        Identity::generate().unwrap(),
        Identity::generate().unwrap(),
        Identity::generate().unwrap(),
    );
    let (g, h) = handshake(&host_keys, &guest_keys, host_keys.public);
    assert_eq!(g.sas(), h.sas());
    assert_eq!(h.remote_static(), guest_keys.public);

    // The attacker terminates the guest's session with its own keys and opens a second one to
    // the host: each human sees the SAS of a different session.
    let (guest_side, _mitm_a) = handshake(&mitm_keys, &guest_keys, mitm_keys.public);
    let (_mitm_b, host_side) = handshake(&host_keys, &mitm_keys, host_keys.public);
    assert_ne!(guest_side.sas(), host_side.sas());
}

#[test]
fn rekey_keeps_the_stream_working_in_both_directions() {
    let keys = Identity::generate().unwrap();
    let (client, server) = handshake(&keys, &Identity::generate().unwrap(), keys.public);
    let count = REKEY_RECORDS * 2 + 10;
    for (tx, rx) in [(&client, &server), (&server, &client)] {
        let mut wire = Vec::new();
        {
            let mut w = tx.writer(&mut wire);
            for i in 0..count {
                write_frame(&mut w, &WireMessage::Ping { timestamp_ms: i }).unwrap();
            }
        }
        let mut r = rx.reader(std::io::Cursor::new(wire));
        for i in 0..count {
            assert!(matches!(
                read_frame(&mut r).unwrap(),
                WireMessage::Ping { timestamp_ms } if timestamp_ms == i
            ));
        }
    }
}

#[test]
fn ban_is_by_key_and_leaves_others_on_the_same_address() {
    let (host, code) = host(REUSABLE, false);
    let a = P2pSession::join(&code, guest(7)).unwrap();
    let b = P2pSession::join(&code, guest(8)).unwrap();
    let a_key = a.identity().unwrap().clone();
    host.kick_peer(PeerId(7), "bye").unwrap();
    assert!(wait_until(Duration::from_secs(3), || !a.is_running()));

    let retry = JoinConfig {
        identity: Some(a_key),
        ..guest(70)
    };
    assert!(P2pSession::join(&code, retry).is_err());
    // The refused key is not a rate-limiter failure, so a neighbour behind the same NAT is fine.
    assert!(P2pSession::join(&code, guest(9)).is_ok());
    assert!(b.is_running());
}

#[test]
fn approved_guest_resumes_without_a_new_approval() {
    let (host, code) = host(SINGLE_USE, true);
    let (first, _) = join_decided(&host, &code, guest(7), JoinDecision::AllowReadOnly);
    let first = first.unwrap();
    let identity = first.identity().unwrap().clone();
    first.stop();
    drop(first);

    let resumed = P2pSession::join(
        &code,
        JoinConfig {
            identity: Some(identity),
            ..guest(7)
        },
    )
    .unwrap();
    assert!(
        resumed.local_peer().read_only,
        "approval level is bound to the key"
    );
    assert!(
        !host
            .try_recv_events()
            .iter()
            .any(|e| matches!(e, SessionEvent::JoinRequested(_)))
    );
    assert!(wait_until(Duration::from_secs(3), || host
        .connected_peers()
        .len()
        == 1));
}

#[test]
fn resume_replaces_a_connection_the_host_has_not_noticed_dropping() {
    let (host, code) = host(SINGLE_USE, false);
    let first = P2pSession::join(&code, guest(7)).unwrap();
    let identity = first.identity().unwrap().clone();
    let second = P2pSession::join(
        &code,
        JoinConfig {
            identity: Some(identity),
            ..guest(7)
        },
    )
    .unwrap();
    assert!(wait_until(Duration::from_secs(3), || !first.is_running()));
    assert!(second.is_running());
    assert_eq!(host.connected_peers().len(), 1);
}

#[test]
fn restored_identity_and_offline_revocation() {
    use rnote_collab::secure::device_code;
    let original = Identity::generate().unwrap();
    let restored = Identity::restore(original.secret_for_storage().to_vec().into()).unwrap();
    assert_eq!(original.public, restored.public);
    assert_eq!(
        original.peer_id_for(&[1; 32]),
        restored.peer_id_for(&[1; 32])
    );
    assert_ne!(
        original.peer_id_for(&[1; 32]),
        restored.peer_id_for(&[2; 32])
    );
    assert!(Identity::restore(vec![0; 32].into()).is_err());
    assert!(Identity::restore(vec![1; 31].into()).is_err());
    let (host, code) = host(SINGLE_USE, true);
    let mut cfg = guest(321);
    cfg.identity = Some(original.clone());
    let (joined, request) = join_decided(&host, &code, cfg, JoinDecision::AllowReadOnly);
    let guest_session = joined.unwrap();
    assert_eq!(request.device, device_code(&original.public));
    guest_session.stop();
    assert!(wait_until(Duration::from_secs(3), || host
        .connected_peers()
        .is_empty()));
    host.revoke_invites().unwrap();
    assert_eq!(
        host.approved_devices().unwrap(),
        vec![(PeerId(321), request.device)]
    );
    host.kick_peer(PeerId(321), "removed offline").unwrap();
    assert!(host.approved_devices().unwrap().is_empty());
    let mut cfg = guest(321);
    cfg.identity = Some(restored);
    assert!(P2pSession::join(&code, cfg).is_err());
}

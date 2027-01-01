//! Scripted HTTP peers. They do not exercise server persistence.
use keldryon_sdk::*;
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};

fn mock(server: impl FnOnce(&TcpListener) + Send, run: impl FnOnce(u16)) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    thread::scope(|scope| {
        let task = scope.spawn(|| server(&listener));
        run(port);
        task.join().unwrap();
    });
    assert!(
        matches!(listener.accept(), Err(e) if e.kind() == io::ErrorKind::WouldBlock),
        "unexpected second attempt"
    );
}

fn accept(listener: &TcpListener) -> TcpStream {
    let timeout = Duration::from_secs(3);
    let end = Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(timeout)).unwrap();
                stream.set_write_timeout(Some(timeout)).unwrap();
                return stream;
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < end => {
                thread::sleep(Duration::from_millis(1));
            }
            _ => panic!("missing connection"),
        }
    }
}

fn request(listener: &TcpListener, path: &str, key: Option<&str>, expected: Value) -> TcpStream {
    let mut reader = BufReader::new(accept(listener));
    let mut lines = (&mut reader).lines().map(Result::unwrap);
    assert!(lines.next().unwrap() == format!("POST /v1/{path} HTTP/1.1"));
    let mut auth = vec![];
    let mut len = 0;
    let mut json = false;
    for line in lines.take_while(|s| !s.is_empty()) {
        let (header, value) = line.split_once(": ").unwrap();
        match header.to_ascii_lowercase().as_str() {
            "authorization" => auth.push(value.to_owned()),
            "content-length" => len = value.parse().unwrap(),
            "content-type" => json = value == "application/json",
            "cookie" => panic!("unexpected cookie"),
            _ => {}
        }
    }
    assert!(auth.into_iter().eq(key.map(|k| format!("Bearer {k}"))));
    if path != "guest" {
        assert!(json && (2..=16384).contains(&len));
        let mut data = vec![0; len];
        reader.read_exact(&mut data).unwrap();
        assert!(serde_json::from_slice::<Value>(&data).unwrap() == expected);
    } else {
        assert_eq!(len, 0);
    }
    reader.into_inner()
}

fn reply(mut stream: TcpStream, status: u16, body: &str) {
    write!(
        stream,
        "HTTP/1.1 {status} Mock\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

fn token() -> String {
    "a".repeat(64)
}

#[test]
fn invalid_credentials_and_unsafe_requests_fail_before_connecting() {
    mock(
        |_| {},
        |port| {
            assert_eq!(PublicClient::new(0).unwrap_err().code, "invalid_port");
            assert_eq!(
                PlayerClient::new(port, &"A".repeat(64)).unwrap_err().code,
                "invalid_credentials"
            );
            assert_eq!(
                ServerClient::new(port, &token()).unwrap_err().code,
                "invalid_credentials"
            );
            assert_eq!(
                AdminClient::new(port, &format!("{}\n", token()))
                    .unwrap_err()
                    .code,
                "invalid_credentials"
            );
            let player = PlayerClient::new(port, &token()).unwrap();
            let deep = (0..130).fold(Value::Null, |item, _| Value::Array(vec![item]));
            for data in [
                deep,
                json!({"nested":[9_007_199_254_740_992_i64]}),
                json!("a".repeat(16384)),
            ] {
                let err = player
                    .profile_put(&ProfilePutInput {
                        owner_id: 1,
                        version: 0,
                        data,
                    })
                    .unwrap_err();
                assert_eq!((err.status, err.code), (0, "invalid_input"));
            }
            assert!(!format!("{player:?}").contains(&token()));
        },
    );
}

#[test]
fn explicit_retry_reuses_the_request_after_body_loss() {
    mock(
        |listener| {
            let next = || {
                request(
                    listener,
                    "rpc/object.batch",
                    Some(&token()),
                    json!({"request_id":"1234567890abcdef1234567890abcdef","puts":[{"owner_id":1,"version":0,"name":"slot","data":null,"public_read":false}]}),
                )
            };
            write!(
                next(),
                "HTTP/1.1 200 OK\r\nContent-Length: 64\r\nConnection: close\r\n\r\n{{"
            )
            .unwrap();
            reply(
                next(),
                200,
                r#"{"request_id":"1234567890abcdef1234567890abcdef","versions":[9]}"#,
            );
        },
        |port| {
            let player = PlayerClient::new(port, &token()).unwrap();
            let input = ObjectBatchInput {
                request_id: "1234567890abcdef1234567890abcdef".into(),
                puts: vec![ObjectBatchInputPuts {
                    owner_id: 1,
                    version: 0,
                    name: "slot".into(),
                    data: Value::Null,
                    public_read: Some(false),
                }],
                deletes: None,
            };
            let error = player.object_batch(&input).unwrap_err();
            assert_eq!((error.status, error.code), (200, "transport"));
            assert!(error.outcome_unknown());
            let receipt = player.object_batch(&input).unwrap();
            assert_eq!(receipt.request_id, input.request_id);
            assert_eq!(receipt.versions, vec![9]);
        },
    );
}

#[test]
fn redirect_is_not_followed_on_same_origin() {
    mock(
        |listener| {
            let mut stream = request(listener, "rpc/auth.me", Some(&token()), json!({}));
            write!(
                stream,
                "HTTP/1.1 307 Redirect\r\nLocation: /unexpected\r\nContent-Length: 0\r\n\r\n"
            )
            .unwrap();
        },
        |port| {
            let error = PlayerClient::new(port, &token())
                .unwrap()
                .auth_me(&AuthMeInput {})
                .unwrap_err();
            assert_eq!((error.status, error.code), (0, "transport"));
        },
    );
}

fn account() -> AuthRegisterOutput {
    AuthRegisterOutput {
        id: 7,
        name: "sample".into(),
        secret: "b".repeat(64),
        token: token(),
    }
}

fn begin(listener: &TcpListener) {
    let stream = request(
        listener,
        "rpc/auth.rotate_begin",
        Some(&token()),
        json!({"secret":account().secret}),
    );
    reply(
        stream,
        200,
        &json!({"name":"sample","id":7,"secret":"c".repeat(64),"expires_at":90}).to_string(),
    );
}

#[test]
fn no_confirmation_until_storage_succeeds() {
    mock(begin, |port| {
        let error = rotate_secret(port, &account(), |record| {
            assert!(matches!(record, Credentials::Pending(_)));
            Err(io::Error::other("private"))
        })
        .unwrap_err();
        assert_eq!(error.code, "storage");
    });
}

#[test]
fn resume_after_lost_confirmation_preserves_both_secrets_until_recovery() {
    for changed in [true, false] {
        mock(
            |listener| {
                begin(listener);
                let next = "c".repeat(64);
                let confirm = || {
                    request(
                        listener,
                        "rpc/auth.rotate_confirm",
                        Some(&token()),
                        json!({"secret":next}),
                    )
                };
                drop(confirm());
                reply(confirm(), 401, r#"{"error":"unauthorized"}"#);
                let login = |secret: &str| {
                    request(
                        listener,
                        "rpc/auth.login",
                        None,
                        json!({"name":"sample","secret":secret}),
                    )
                };
                let mut stream = login(&next);
                if !changed {
                    reply(stream, 401, r#"{"error":"unauthorized"}"#);
                    stream = login(&account().secret);
                }
                reply(
                    stream,
                    200,
                    &json!({"id":7,"name":"sample","token":"d".repeat(64)}).to_string(),
                );
            },
            |port| {
                let mut stored = Vec::new();
                let save = |record: &Credentials| {
                    stored = serde_json::to_vec(record)?;
                    Ok(())
                };
                let error = rotate_secret(port, &account(), save).unwrap_err();
                assert_eq!(error.code, "transport");
                let Credentials::Pending(pending) = serde_json::from_slice(&stored).unwrap() else {
                    panic!("proposal was discarded");
                };
                assert!(pending.current == account() && pending.next == "c".repeat(64));
                let result = resume_rotation(port, &pending, |record| {
                    stored = serde_json::to_vec(record)?;
                    Ok(())
                })
                .unwrap();
                assert_eq!(result.changed, changed);
                let Credentials::Current(saved) = serde_json::from_slice(&stored).unwrap() else {
                    panic!("session not saved");
                };
                assert!(result.account == saved);
                assert!(
                    saved.secret
                        == if changed {
                            pending.next
                        } else {
                            pending.current.secret
                        }
                );
                assert!(saved.token == "d".repeat(64));
            },
        );
    }
}

fn upgrade(listener: &TcpListener) -> tungstenite::WebSocket<TcpStream> {
    use tungstenite::handshake::server::{Request, Response};
    let ticket = "d".repeat(32);
    reply(request(listener, "guest", None, Value::Null), 201, &ticket);
    tungstenite::accept_hdr(accept(listener), |request: &Request, response: Response| {
        assert!(request.uri() == "/v1/ws");
        assert!(request.headers()["authorization"] == format!("Bearer {ticket}"));
        Ok(response)
    })
    .expect("upgrade failed")
}

#[test]
fn guest_checks_room_after_leave_and_rejects_oversized_writes() {
    use tungstenite::Message;
    mock(
        |listener| {
            let mut socket = upgrade(listener);
            let room = "f".repeat(32);
            socket
                .send(Message::text(r#"{"event":"hello","id":9}"#))
                .unwrap();
            assert!(socket.read().unwrap() == Message::text(r#"{"op":"create"}"#));
            let message = json!({"event":"message","room":room,"from":7,"text":"example"});
            for event in [
                json!({"event":"joined","room":room}),
                message.clone(),
                json!({"event":"left"}),
                message,
            ] {
                socket.send(Message::text(event.to_string())).unwrap();
            }
        },
        |port| {
            let mut guest = Guest::connect(port).unwrap();
            assert_eq!(guest.id(), 9);
            let too_long = "ü".repeat(2048);
            let invalid = guest
                .send(GuestCommand::Join { room: &too_long })
                .unwrap_err();
            assert_eq!(invalid.code, "invalid_input");
            guest.send(GuestCommand::Create).unwrap();
            assert!(matches!(guest.recv(), Ok(GuestEvent::Joined { .. })));
            assert!(matches!(
                guest.recv(),
                Ok(GuestEvent::Message { from: 7, .. })
            ));
            assert_eq!(guest.recv().unwrap(), GuestEvent::Left {});
            assert_eq!(guest.recv().unwrap_err().code, "invalid_response");
            assert_eq!(guest.recv().unwrap_err().code, "closed");
            guest.close().unwrap();
            guest.close().unwrap();
        },
    );
}

#[test]
fn guest_rejects_wrong_first_event_and_recognizes_expiry() {
    use tungstenite::{
        Message,
        protocol::{CloseFrame, frame::coding::CloseCode},
    };
    mock(
        |listener| {
            let mut socket = upgrade(listener);
            socket.send(Message::text(r#"{"event":"left"}"#)).unwrap();
        },
        |port| assert_eq!(Guest::connect(port).unwrap_err().code, "invalid_response"),
    );
    mock(
        |listener| {
            let mut socket = upgrade(listener);
            socket
                .send(Message::text(r#"{"event":"hello","id":5}"#))
                .unwrap();
            socket
                .close(Some(CloseFrame {
                    code: CloseCode::Library(4001),
                    reason: "private".into(),
                }))
                .unwrap();
        },
        |port| {
            let mut guest = Guest::connect(port).unwrap();
            assert_eq!(guest.recv().unwrap_err().code, "session_expired");
            assert_eq!(guest.send(GuestCommand::Leave).unwrap_err().code, "closed");
        },
    );
}

#[test]
fn response_limit_counts_all_bytes() {
    mock(
        |listener| {
            let mut body = r#"{"id":1,"name":"sample"}"#.to_owned();
            body.push_str(&" ".repeat(4 * 1024 * 1024 - body.len()));
            let me = || request(listener, "rpc/auth.me", Some(&token()), json!({}));
            reply(me(), 200, &body);
            body.push(' ');
            reply(me(), 200, &body);
        },
        |port| {
            let player = PlayerClient::new(port, &token()).unwrap();
            assert_eq!(player.auth_me(&AuthMeInput {}).unwrap().id, 1);
            let e = player.auth_me(&AuthMeInput {}).unwrap_err();
            assert_eq!((e.status, e.code), (200, "invalid_response"));
        },
    );
}

#[test]
fn refused_ticket_and_unknown_rejection_are_terminal() {
    mock(
        |listener| {
            reply(
                request(listener, "guest", None, Value::Null),
                429,
                "ticket_limit",
            );
        },
        |port| {
            let error = Guest::connect(port).unwrap_err();
            assert_eq!((error.status, error.code), (429, "ticket_limit"));
        },
    );
    mock(
        |listener| {
            let mut socket = upgrade(listener);
            socket
                .send(tungstenite::Message::text(r#"{"event":"hello","id":2}"#))
                .unwrap();
            socket
                .send(tungstenite::Message::text(
                    r#"{"event":"error","code":{"invalid_text":null}}"#,
                ))
                .unwrap();
        },
        |port| {
            let mut guest = Guest::connect(port).unwrap();
            assert_eq!(guest.recv().unwrap_err().code, "invalid_response");
            assert_eq!(guest.recv().unwrap_err().code, "closed");
        },
    );
}

#[test]
fn arena_distinguishes_interruption_from_local_cancellation() {
    let ticket = ArenaTicketOutput {
        ticket: "b".repeat(32),
        server: "local".into(),
    };
    for cancel in [false, true] {
        mock(
            |listener| {
                let mut socket = tungstenite::accept(accept(listener)).unwrap();
                let initial = json!({"event":"state","match_id":7,"ticks":0,
                    "positions":[0,0],"winner_id":null,"terminal":false});
                socket
                    .send(tungstenite::Message::text(initial.to_string()))
                    .unwrap();
                // Drop TCP between frames, before a terminal event or WebSocket close.
            },
            |port| {
                let ports = std::collections::HashMap::from([("local".into(), port)]);
                let mut race = Arena::connect(7, &ticket, &ports).unwrap();
                assert_eq!(race.recv().unwrap().ticks, 0);
                if cancel {
                    race.close();
                    race.close();
                }
                let expected = if cancel { "cancelled" } else { "transport" };
                assert_eq!(race.recv().unwrap_err().code, expected);
            },
        );
    }
}

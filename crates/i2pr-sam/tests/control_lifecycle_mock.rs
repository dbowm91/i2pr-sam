mod support;

use i2pr_sam::{DatagramTransport, SamError, SessionDestination, SessionStyle, resource_usage};
use std::time::Duration;
use support::{HELLO_REPLY, Match, OWNER_DESTINATION, Rule, SESSION_OK, naming_me_ok};

fn session_script(close: bool) -> support::Script {
    let mut script = vec![
        Rule::line(Match::starts_with("HELLO VERSION"), HELLO_REPLY),
        Rule::line(
            Match::starts_with("SESSION CREATE STYLE=DATAGRAM"),
            SESSION_OK,
        ),
        Rule::line(
            Match::exact("NAMING LOOKUP NAME=ME"),
            &naming_me_ok(OWNER_DESTINATION),
        ),
    ];
    if close {
        script.push(Rule::close());
    }
    script
}

#[tokio::test]
async fn control_datagram_close_drop_and_eof_release_socket_ownership() {
    let bridge = support::MockBridge::start_with(vec![
        vec![Rule::line(Match::starts_with("HELLO VERSION"), HELLO_REPLY)],
        session_script(false),
        session_script(false),
        session_script(true),
    ])
    .await;
    let client = i2pr_sam::SamClient::connect(bridge.client_config())
        .await
        .unwrap();
    let baseline = resource_usage().live_sockets;

    for (id, explicit) in [("explicit", true), ("drop", false)] {
        let session = client
            .create_datagram_session_with(
                &SessionDestination::Transient,
                id,
                SessionStyle::Datagram,
                DatagramTransport::ControlSocketV1,
                &[],
            )
            .await
            .unwrap();
        assert_eq!(resource_usage().live_sockets, baseline + 1);
        if explicit {
            tokio::time::timeout(Duration::from_secs(2), session.close())
                .await
                .unwrap();
            assert_eq!(resource_usage().live_sockets, baseline);
            session.close().await;
        }
        drop(session);
        bridge
            .wait_for("control datagram socket released", || {
                bridge.live_connections() == 1 && resource_usage().live_sockets == baseline
            })
            .await;
    }

    let eof = client
        .create_datagram_session_with(
            &SessionDestination::Transient,
            "eof",
            SessionStyle::Datagram,
            DatagramTransport::ControlSocketV1,
            &[],
        )
        .await
        .unwrap();
    bridge
        .wait_for("bridge closed the session", || {
            bridge.live_connections() == 1
        })
        .await;
    for _ in 0..2 {
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), eof.recv())
                .await
                .unwrap(),
            Err(SamError::Closed)
        ));
    }
    eof.close().await;
    assert_eq!(resource_usage().live_sockets, baseline);
    bridge.assert_scripts_clean();
}

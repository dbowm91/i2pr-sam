mod support;

use i2pr_sam::{SamClient, SamError};
use std::time::Duration;
use support::{HELLO_REPLY, Match, Rule, THIRD_DESTINATION};

#[tokio::test]
async fn canceled_utility_command_cannot_reuse_a_late_reply() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;
    use tokio::sync::oneshot;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = listener.local_addr().unwrap();
    let (written, command_written) = oneshot::channel();
    let (release, release_reply) = oneshot::channel();
    let (sent, reply_sent) = oneshot::channel();
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut wire = BufReader::new(socket);
        let mut line = String::new();
        wire.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("HELLO VERSION"));
        wire.get_mut()
            .write_all(HELLO_REPLY.as_bytes())
            .await
            .unwrap();
        line.clear();
        wire.read_line(&mut line).await.unwrap();
        assert_eq!(line, "NAMING LOOKUP NAME=first\n");
        written.send(()).unwrap();
        release_reply.await.unwrap();
        let late = format!("NAMING REPLY RESULT=OK NAME=first VALUE={THIRD_DESTINATION}\n");
        wire.get_mut().write_all(late.as_bytes()).await.unwrap();
        sent.send(()).unwrap();
        line.clear();
        assert!(
            tokio::time::timeout(Duration::from_millis(200), wire.read_line(&mut line))
                .await
                .is_err()
        );
    });
    let client = SamClient::connect(i2pr_sam::ClientConfig::new(endpoint))
        .await
        .unwrap();
    tokio::select! {
        result = client.lookup("first") => panic!("request did not remain pending: {result:?}"),
        result = command_written => result.unwrap(),
    }
    release.send(()).unwrap();
    reply_sent.await.unwrap();
    assert!(matches!(
        client.lookup("second").await,
        Err(SamError::Closed)
    ));
    server.await.unwrap();
}

#[tokio::test]
async fn timed_out_utility_command_refuses_reuse() {
    let bridge = support::MockBridge::start_with(vec![vec![
        Rule::line(Match::starts_with("HELLO VERSION"), HELLO_REPLY),
        Rule::line(Match::starts_with("NAMING LOOKUP NAME=first"), ""),
    ]])
    .await;
    let mut config = bridge.client_config();
    config.control_timeout = Duration::from_millis(200);
    let client = SamClient::connect(config).await.unwrap();
    assert!(matches!(
        client.lookup("first").await,
        Err(SamError::Timeout)
    ));
    assert!(matches!(
        client.lookup("second").await,
        Err(SamError::Closed)
    ));
    bridge.assert_lacks(b"NAME=second");
    bridge.assert_scripts_clean();
}

#[tokio::test]
async fn hello_refuses_unrequested_version() {
    let bridge = support::MockBridge::start_with(vec![vec![Rule::line(
        Match::starts_with("HELLO VERSION"),
        "HELLO REPLY RESULT=OK VERSION=3.4\n",
    )]])
    .await;
    assert!(matches!(
        SamClient::connect(bridge.client_config()).await,
        Err(SamError::Rejected(_))
    ));
    bridge.assert_scripts_clean();
}

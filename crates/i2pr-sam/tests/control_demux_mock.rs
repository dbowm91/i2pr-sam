use i2pr_sam::{ControlDatagramLink, SamError, SessionStyle};
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::oneshot,
    time::timeout,
};

async fn link_pair() -> (ControlDatagramLink, BufReader<TcpStream>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (peer, _) = listener.accept().await.unwrap();
    let link = ControlDatagramLink::new(
        "mock".into(),
        SessionStyle::Datagram,
        stream,
        Vec::new(),
        Duration::from_secs(1),
        16_384,
        1024,
        8,
        8192,
    );
    (link, BufReader::new(peer))
}

#[tokio::test]
async fn split_control_commands_are_serialized_until_reply() {
    let (link, mut wire) = link_pair().await;
    let server = async {
        let mut first = String::new();
        wire.read_line(&mut first).await.unwrap();
        assert_eq!(first, "NAMING LOOKUP NAME=first\n");
        let mut second = String::new();
        assert!(
            timeout(Duration::from_millis(100), wire.read_line(&mut second))
                .await
                .is_err(),
            "second command may not reach the wire before the first reply"
        );
        wire.get_mut()
            .write_all(b"NAMING REPLY RESULT=OK NAME=first\n")
            .await
            .unwrap();
        wire.read_line(&mut second).await.unwrap();
        assert_eq!(second, "NAMING LOOKUP NAME=second\n");
        wire.get_mut()
            .write_all(b"NAMING REPLY RESULT=OK NAME=second\n")
            .await
            .unwrap();
    };
    let (first, second, ()) = tokio::join!(
        link.command("NAMING LOOKUP NAME=first\n"),
        link.command("NAMING LOOKUP NAME=second\n"),
        server,
    );
    assert_eq!(first.unwrap().field("NAME"), Some("first"));
    assert_eq!(second.unwrap().field("NAME"), Some("second"));
    link.close().await;
}

#[tokio::test]
async fn canceled_split_command_closes_transaction_instead_of_reusing_slot() {
    let (link, mut wire) = link_pair().await;
    let (seen, written) = oneshot::channel();
    let server = tokio::spawn(async move {
        let mut command = String::new();
        wire.read_line(&mut command).await.unwrap();
        assert_eq!(command, "NAMING LOOKUP NAME=first\n");
        seen.send(()).unwrap();
        command.clear();
        assert_eq!(
            timeout(Duration::from_secs(2), wire.read_line(&mut command))
                .await
                .unwrap()
                .unwrap(),
            0
        );
    });
    tokio::select! {
        result = link.command("NAMING LOOKUP NAME=first\n") => panic!("unexpected reply: {result:?}"),
        result = written => result.unwrap(),
    }
    assert!(matches!(
        link.command("NAMING LOOKUP NAME=second\n").await,
        Err(SamError::Closed)
    ));
    assert!(matches!(link.recv_datagram().await, Err(SamError::Closed)));
    server.await.unwrap();
    link.close().await;
}

#[tokio::test]
async fn invalid_or_incomplete_delivery_cannot_resume_at_an_ambiguous_boundary() {
    for bytes in [
        &b"DATAGRAM RECEIVED SIZE=bogus\nRAW RECEIVED SIZE=4\nfake"[..],
        &b"RAW RECEIVED SIZE=4\na"[..],
    ] {
        let (link, mut wire) = link_pair().await;
        wire.get_mut().write_all(bytes).await.unwrap();
        assert!(matches!(
            timeout(Duration::from_secs(3), link.recv_datagram())
                .await
                .unwrap(),
            Err(SamError::Closed)
        ));
        assert_eq!(link.queued_datagrams().await, 0);
        link.close().await;
    }
}

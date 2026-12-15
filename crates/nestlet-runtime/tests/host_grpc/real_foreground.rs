use std::{env, fs, os::unix::fs::PermissionsExt, path::PathBuf, time::Duration};

use tokio::{
    sync::mpsc,
    time::{sleep, timeout},
};
use tokio_stream::wrappers::ReceiverStream;
use tonic::{
    Request, Streaming, client::Grpc, codec::ProstCodec, codegen::http::uri::PathAndQuery,
    transport::Channel,
};

use super::super::host::{
    AttachStart, AttachWorkspaceRequest, AttachWorkspaceResponse, ListWorkspacesRequest,
    ListWorkspacesResponse, TerminalSize, WorkspaceState, attach_workspace_request::Input,
    attach_workspace_response::Event, exit_status::Outcome,
};
use super::{FIRST, POLL, SECOND, WAIT, channel, inspect, launch, rpc};

const FLOOD: &str = "58abb619-2c9b-4c0c-bd30-9b39a8b53426";

async fn attach(
    channel: &Channel,
    id: &str,
    command: &str,
    terminal: Option<TerminalSize>,
) -> (
    mpsc::Sender<AttachWorkspaceRequest>,
    Streaming<AttachWorkspaceResponse>,
) {
    let (send, receive) = mpsc::channel(2);
    input(
        &send,
        Input::Start(AttachStart {
            workspace_id: id.into(),
            image_id: "fixture".into(),
            argv: vec!["/workload".into(), command.into()],
            stdin: command != "flood",
            terminal,
            ..Default::default()
        }),
    )
    .await;
    let mut client = Grpc::new(channel.clone());
    client.ready().await.unwrap();
    let mut response: Streaming<AttachWorkspaceResponse> = client
        .streaming(
            Request::new(ReceiverStream::new(receive)),
            PathAndQuery::from_static("/nestlet.host.v1.WorkspacesService/AttachWorkspace"),
            ProstCodec::default(),
        )
        .await
        .unwrap()
        .into_inner();
    match event(&mut response).await {
        Event::Started(workspace) => assert_eq!(workspace.workspace_id, id),
        event => panic!("expected Started, received {event:?}"),
    }
    (send, response)
}

async fn input(send: &mpsc::Sender<AttachWorkspaceRequest>, input: Input) {
    send.send(AttachWorkspaceRequest { input: Some(input) })
        .await
        .expect("send foreground input");
}

async fn event(stream: &mut Streaming<AttachWorkspaceResponse>) -> Event {
    timeout(WAIT, stream.message())
        .await
        .expect("foreground event deadline")
        .expect("foreground RPC failed")
        .expect("stream closed before event")
        .event
        .expect("empty event")
}

async fn stdout(stream: &mut Streaming<AttachWorkspaceResponse>, text: &[u8]) {
    let mut bytes = Vec::new();
    loop {
        match event(stream).await {
            Event::Stdout(chunk) => bytes.extend(chunk),
            value => panic!("expected PTY output, got {value:?}"),
        }
        assert!(bytes.len() <= 8192, "unexpected PTY output");
        if bytes.windows(text.len()).any(|window| window == text) {
            return;
        }
    }
}

async fn list(channel: &Channel) -> ListWorkspacesResponse {
    rpc(
        channel,
        "/nestlet.host.v1.WorkspacesService/ListWorkspaces",
        ListWorkspacesRequest::default(),
    )
    .await
}

async fn automatically_released(channel: &Channel, id: &str) {
    timeout(WAIT, async {
        loop {
            let status = inspect(channel, id).await;
            assert!(
                status.endpoint.is_none(),
                "foreground workspace forwarded TCP"
            );
            match status.state() {
                WorkspaceState::Released => return,
                WorkspaceState::CleanupFailed => {
                    panic!("unconfirmed foreground cleanup: {status:?}")
                }
                _ => sleep(POLL).await,
            }
        }
    })
    .await
    .expect("foreground workspace was not automatically released");
}

async fn terminal(client: &Channel, observer: &Channel) {
    let (send, mut response) = attach(
        client,
        FIRST,
        "pty-probe",
        Some(TerminalSize { rows: 24, cols: 80 }),
    )
    .await;
    stdout(&mut response, b"pty-ready").await;
    let status = inspect(observer, FIRST).await;
    assert_eq!(status.state(), WorkspaceState::Running);
    assert!(status.endpoint.is_none());
    let snapshot = list(observer).await;
    assert_eq!(snapshot, list(client).await);
    assert_eq!(snapshot.workspaces.len(), 1);
    assert_eq!(snapshot.workspaces[0].workspace_id, FIRST);
    assert_eq!(snapshot.workspaces[0].image_id, "fixture");
    input(&send, Input::Stdin(b"size\n".to_vec())).await;
    stdout(&mut response, b"pty-size 24 80").await;
    input(
        &send,
        Input::Resize(TerminalSize {
            rows: 38,
            cols: 112,
        }),
    )
    .await;
    input(&send, Input::Stdin(b"size\n".to_vec())).await;
    stdout(&mut response, b"pty-size 38 112").await;
    input(&send, Input::Stdin(vec![3])).await;
    stdout(&mut response, b"pty-interrupted").await;
    input(&send, Input::Stdin(b"exit\n".to_vec())).await;
    loop {
        match event(&mut response).await {
            Event::Stdout(_) => {}
            Event::Exit(status) => {
                assert_eq!(status.outcome, Some(Outcome::Code(23)));
                break;
            }
            value => panic!("unexpected terminal event {value:?}"),
        }
    }
    automatically_released(observer, FIRST).await;
}

async fn pipes(client: &Channel) {
    let (send, mut response) = attach(client, SECOND, "stdio-probe", None).await;
    input(&send, Input::Stdin(b"a".to_vec())).await;
    input(&send, Input::Eof(true)).await;
    let (mut out, mut err) = (Vec::new(), Vec::new());
    loop {
        match event(&mut response).await {
            Event::Stdout(bytes) => out.extend(bytes),
            Event::Stderr(bytes) => err.extend(bytes),
            Event::Exit(status) => {
                assert_eq!(status.outcome, Some(Outcome::Code(24)));
                break;
            }
            value => panic!("unexpected pipe event {value:?}"),
        }
        assert!(out.len() + err.len() <= 8192);
    }
    assert_eq!(out, b"stdout:a\n");
    assert_eq!(err, b"stderr\n");
    automatically_released(client, SECOND).await;
}

#[tokio::test]
#[ignore = "requires QEMU/KVM, pinned control fixture and rebuilt static agent and OCI helper"]
async fn real_qemu_foreground_attach() {
    let agent = PathBuf::from(
        env::var_os("NESTLET_FOREGROUND_AGENT").expect("rebuilt static guest agent required"),
    );
    let root = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let launcher = launch(root.path(), Some(&agent), None, false);
    fs::write(&launcher.gate, b"").unwrap();
    let socket = root.path().join("host.sock");
    let client = timeout(WAIT, channel(socket.clone())).await.unwrap();
    let observer = timeout(WAIT, channel(socket)).await.unwrap();
    assert!(list(&observer).await.workspaces.is_empty());
    terminal(&client, &observer).await;
    pipes(&client).await;
    let (input, response) = attach(&client, FLOOD, "flood", None).await;
    // Deliberately never drain output; this exceeds the host's initial lease.
    sleep(Duration::from_secs(4)).await;
    assert_eq!(
        inspect(&observer, FLOOD).await.state(),
        WorkspaceState::Running
    );
    drop(response);
    drop(input);
    automatically_released(&observer, FLOOD).await;
    assert!(list(&observer).await.workspaces.is_empty());
    assert!(fs::read_dir(&launcher.runtime).unwrap().next().is_none());
}

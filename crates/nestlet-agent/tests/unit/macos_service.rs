use super::*;
use nestlet_protocol::v3::Env;

#[tokio::test]
async fn negotiation_reports_macos_and_only_what_the_guest_supports() {
    let service = ControlService::default();
    let response = service
        .negotiate(Request::new(NegotiateRequest { version: VERSION }))
        .await
        .unwrap()
        .into_inner();
    let platform = response.platform.unwrap();
    assert_eq!(platform.os, Os::Macos as i32);
    assert_eq!(response.capabilities, [Capability::SetClock as i32]);
    let wrong = service
        .negotiate(Request::new(NegotiateRequest {
            version: VERSION - 1,
        }))
        .await
        .unwrap_err();
    assert_eq!(wrong.code(), tonic::Code::FailedPrecondition);
}

#[test]
fn only_plain_guest_commands_are_accepted() {
    let mut request = StartRequest {
        root: ProcessRoot::Guest as i32,
        ..Default::default()
    };
    assert!(validate_start(&request).is_ok());
    request.root = ProcessRoot::Workspace as i32;
    assert!(validate_start(&request).is_err());
    request.root = ProcessRoot::Guest as i32;
    request.user = Some("root".into());
    assert!(validate_start(&request).is_err());
    request.user = None;
    request.proxy_env.push(Env {
        key: "A".into(),
        value: "b".into(),
    });
    assert!(validate_start(&request).is_err());
}

#[tokio::test]
async fn invalid_times_are_rejected_before_touching_the_clock() {
    let service = ControlService::default();
    for (unix_seconds, nanos) in [(-1, 0), (10, 1_000_000_000)] {
        let error = service
            .set_clock(Request::new(SetClockRequest {
                unix_seconds,
                nanos,
            }))
            .await
            .unwrap_err();
        assert_eq!(error.code(), tonic::Code::InvalidArgument);
    }
}

#[tokio::test]
async fn workspace_features_are_unimplemented() {
    let service = ControlService::default();
    let error = service
        .configure_network(Request::new(ConfigureNetworkRequest::default()))
        .await
        .unwrap_err();
    assert_eq!(error.code(), tonic::Code::Unimplemented);
}

#[tokio::test]
async fn the_handshake_says_ready_and_accepts_only_the_transition_marker() {
    let (agent, mut host) = tokio::io::duplex(256);
    let task = tokio::spawn(handshake(agent));
    let mut ready = vec![0; READY.len()];
    host.read_exact(&mut ready).await.unwrap();
    assert_eq!(ready, READY);
    host.write_all(TRANSITION).await.unwrap();
    assert!(task.await.unwrap().is_ok());

    let (agent, mut host) = tokio::io::duplex(256);
    let task = tokio::spawn(handshake(agent));
    let mut ready = vec![0; READY.len()];
    host.read_exact(&mut ready).await.unwrap();
    host.write_all(&[b'x'; TRANSITION.len()]).await.unwrap();
    assert_eq!(
        task.await.unwrap().err().unwrap().kind(),
        io::ErrorKind::InvalidData
    );
}

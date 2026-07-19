use std::{
    collections::{BTreeMap, BTreeSet},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use async_trait::async_trait;
use reploy::{
    deploy::{DeployCoordinator, DeployExecution, DeployExecutor, DeployJob, PulledDeploy},
    model::{DeployRequest, DeployResponse, DeployStatus},
    socket::{
        SocketRequest, decode_socket_event, decode_socket_request, encode_socket_event,
        encode_socket_request, encode_socket_response, run_socket_server,
        submit_socket_stream_request,
    },
};

static NEXT_SOCKET: AtomicU64 = AtomicU64::new(0);

fn socket_path() -> PathBuf {
    std::env::temp_dir().join(format!(
        "reploy-test-{}-{}.sock",
        std::process::id(),
        NEXT_SOCKET.fetch_add(1, Ordering::Relaxed)
    ))
}

#[derive(Clone)]
struct SuccessExecutor;

#[async_trait]
impl DeployExecutor for SuccessExecutor {
    async fn pull_phase(&self, job: DeployJob) -> anyhow::Result<PulledDeploy> {
        Ok(PulledDeploy {
            requested_images: job.images,
            matched_images: vec!["ghcr.io/averyanalex/api:main".to_string()],
            pulled_images: vec!["ghcr.io/averyanalex/api:main".to_string()],
            restart_units: vec!["container-api.service".to_string()],
            restart_images: BTreeMap::from([(
                "container-api.service".to_string(),
                BTreeSet::from(["ghcr.io/averyanalex/api:main".to_string()]),
            )]),
        })
    }

    async fn restart_phase(&self, pulled: PulledDeploy) -> anyhow::Result<DeployExecution> {
        Ok(DeployExecution {
            requested_images: pulled.requested_images,
            matched_images: pulled.matched_images,
            pulled_images: pulled.pulled_images,
            restarted_units: pulled.restart_units,
            restart_images: pulled.restart_images,
        })
    }
}

#[test]
fn socket_request_round_trips_as_json_line() {
    let request = SocketRequest {
        deploy: DeployRequest {
            images: vec!["ghcr.io/averyanalex/*".to_string()],
        },
        wait: false,
        stream: false,
    };

    let encoded = encode_socket_request(&request).unwrap();

    assert!(encoded.ends_with('\n'));
    assert_eq!(decode_socket_request(&encoded).unwrap(), request);
}

#[test]
fn legacy_socket_request_defaults_stream_to_false() {
    let request = decode_socket_request(r#"{"deploy":{"images":["*"]},"wait":true}"#).unwrap();

    assert!(!request.stream);
}

#[test]
fn socket_response_encodes_deploy_response() {
    let response = DeployResponse {
        status: DeployStatus::Queued,
        requested_images: vec!["*".to_string()],
        matched_images: vec![],
        pulled_images: vec![],
        restarted_units: vec![],
        message: "request queued".to_string(),
    };

    let encoded = encode_socket_response(&response).unwrap();

    assert!(encoded.contains("request queued"));
    assert!(encoded.ends_with('\n'));
}

#[test]
fn socket_event_round_trips_as_tagged_json_line() {
    let event = reploy::model::DeployEvent::Discovering;
    let encoded = encode_socket_event(&event).unwrap();

    assert_eq!(decode_socket_event(&encoded).unwrap(), event);
    assert!(encoded.contains(r#""type":"discovering""#));
    assert!(encoded.ends_with('\n'));
}

#[test]
fn socket_event_decoder_accepts_legacy_terminal_response() {
    let response = DeployResponse {
        status: DeployStatus::Completed,
        requested_images: vec!["*".to_string()],
        matched_images: vec![],
        pulled_images: vec![],
        restarted_units: vec![],
        message: "deploy completed".to_string(),
    };

    assert_eq!(
        decode_socket_event(&encode_socket_response(&response).unwrap()).unwrap(),
        reploy::model::DeployEvent::Completed { response }
    );
}

#[tokio::test]
async fn socket_stream_emits_events_through_completion() {
    let path = socket_path();
    let server_path = path.clone();
    let server = tokio::spawn(run_socket_server(
        server_path,
        DeployCoordinator::new(SuccessExecutor),
    ));
    for _ in 0..50 {
        if std::fs::metadata(&path)
            .is_ok_and(|metadata| metadata.permissions().mode() & 0o777 == 0o600)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let mut events = submit_socket_stream_request(
        &path,
        SocketRequest {
            deploy: DeployRequest {
                images: vec!["ghcr.io/averyanalex/*".to_string()],
            },
            wait: true,
            stream: false,
        },
    )
    .await
    .unwrap();

    assert!(matches!(
        events.recv().await.unwrap().unwrap(),
        reploy::model::DeployEvent::Queued { .. }
    ));
    assert!(matches!(
        events.recv().await.unwrap().unwrap(),
        reploy::model::DeployEvent::Completed { response }
            if response.status == DeployStatus::Completed
    ));
    assert!(events.recv().await.is_none());

    server.abort();
    let _ = std::fs::remove_file(path);
}

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tokio::{
    fs,
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::mpsc,
};

use crate::{
    deploy::{DeployCoordinator, DeployExecutor},
    model::{DeployEvent, DeployRequest, DeployResponse, DeployStatus},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocketRequest {
    pub deploy: DeployRequest,
    pub wait: bool,
    #[serde(default)]
    pub stream: bool,
}

pub fn encode_socket_request(request: &SocketRequest) -> Result<String> {
    Ok(format!("{}\n", serde_json::to_string(request)?))
}

pub fn decode_socket_request(line: &str) -> Result<SocketRequest> {
    Ok(serde_json::from_str(line.trim_end())?)
}

pub fn encode_socket_response(response: &DeployResponse) -> Result<String> {
    Ok(format!("{}\n", serde_json::to_string(response)?))
}

pub fn encode_socket_event(event: &DeployEvent) -> Result<String> {
    Ok(format!("{}\n", serde_json::to_string(event)?))
}

pub fn decode_socket_event(line: &str) -> Result<DeployEvent> {
    let line = line.trim_end();
    if let Ok(event) = serde_json::from_str(line) {
        return Ok(event);
    }

    let response: DeployResponse = serde_json::from_str(line)?;
    match response.status {
        DeployStatus::Completed => Ok(DeployEvent::Completed { response }),
        DeployStatus::Failed => Ok(DeployEvent::Failed { response }),
        DeployStatus::Queued => anyhow::bail!(
            "legacy socket returned a queued response while completion streaming was requested"
        ),
    }
}

pub async fn run_socket_server<E>(path: PathBuf, coordinator: DeployCoordinator<E>) -> Result<()>
where
    E: DeployExecutor,
{
    if path.exists() {
        fs::remove_file(&path).await?;
    }

    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).await?;
    loop {
        let (stream, _) = listener.accept().await?;
        let coordinator = coordinator.clone();
        tokio::spawn(async move {
            if let Err(err) = handle_socket_connection(stream, coordinator).await {
                tracing::warn!(error = %err, "socket request failed");
            }
        });
    }
}

async fn handle_socket_connection<E>(
    stream: UnixStream,
    coordinator: DeployCoordinator<E>,
) -> Result<()>
where
    E: DeployExecutor,
{
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    if let Some(line) = lines.next_line().await? {
        let request = decode_socket_request(&line)?;
        if request.stream {
            let mut events = coordinator.subscribe(request.deploy).await?;
            while let Some(event) = events.recv().await {
                writer
                    .write_all(encode_socket_event(&event)?.as_bytes())
                    .await?;
            }
        } else {
            let response = coordinator.submit(request.deploy, request.wait).await?;
            writer
                .write_all(encode_socket_response(&response)?.as_bytes())
                .await?;
        }
    }
    Ok(())
}

pub async fn submit_socket_request(
    path: &Path,
    mut request: SocketRequest,
) -> Result<DeployResponse> {
    request.stream = false;
    let mut stream = UnixStream::connect(path).await?;
    stream
        .write_all(encode_socket_request(&request)?.as_bytes())
        .await?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    Ok(serde_json::from_str(line.trim_end())?)
}

pub async fn submit_socket_stream_request(
    path: &Path,
    mut request: SocketRequest,
) -> Result<mpsc::UnboundedReceiver<std::result::Result<DeployEvent, String>>> {
    request.wait = true;
    request.stream = true;

    let mut stream = UnixStream::connect(path).await?;
    stream
        .write_all(encode_socket_request(&request)?.as_bytes())
        .await?;

    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stream).lines();
        let mut received_terminal = false;
        loop {
            match lines.next_line().await {
                Ok(Some(line)) => match decode_socket_event(&line) {
                    Ok(event) => {
                        received_terminal = event.terminal_response().is_some();
                        if tx.send(Ok(event)).is_err() || received_terminal {
                            break;
                        }
                    }
                    Err(err) => {
                        let _ = tx.send(Err(err.to_string()));
                        break;
                    }
                },
                Ok(None) => {
                    if !received_terminal {
                        let _ = tx.send(Err(
                            "socket progress stream closed before a terminal event".to_string(),
                        ));
                    }
                    break;
                }
                Err(err) => {
                    let _ = tx.send(Err(err.to_string()));
                    break;
                }
            }
        }
    });

    Ok(rx)
}

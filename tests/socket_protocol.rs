use simplepodmandeploy::{
    model::{DeployRequest, DeployResponse, DeployStatus},
    socket::{SocketRequest, decode_socket_request, encode_socket_request, encode_socket_response},
};

#[test]
fn socket_request_round_trips_as_json_line() {
    let request = SocketRequest {
        deploy: DeployRequest {
            images: vec!["ghcr.io/averyanalex/*".to_string()],
        },
        wait: false,
    };

    let encoded = encode_socket_request(&request).unwrap();

    assert!(encoded.ends_with('\n'));
    assert_eq!(decode_socket_request(&encoded).unwrap(), request);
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

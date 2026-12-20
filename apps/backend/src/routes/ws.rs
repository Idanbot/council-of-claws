use super::*;
use axum::extract::ws::{Message, WebSocket};
use tokio::sync::broadcast::{error::RecvError, Receiver};

pub(super) async fn websocket_handler(
    _operator: Operator,
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
) -> impl axum::response::IntoResponse {
    let events = state.ws_hub.subscribe();
    ws.on_upgrade(move |socket| handle_socket(socket, events))
}

async fn next_event(events: &mut Receiver<serde_json::Value>) -> Option<serde_json::Value> {
    loop {
        match events.recv().await {
            Ok(event) => return Some(event),
            Err(RecvError::Lagged(n)) => {
                tracing::warn!(missed = n, "WebSocket subscriber fell behind");
                metrics::counter!("ws_events_missed_total").increment(n);
            }
            Err(RecvError::Closed) => return None,
        }
    }
}

async fn handle_socket(mut socket: WebSocket, mut events: Receiver<serde_json::Value>) {
    if socket
        .send(Message::Text(
            json!({"event_type":"connection"}).to_string().into(),
        ))
        .await
        .is_err()
    {
        return;
    }
    let subscribers = metrics::gauge!("ws_subscribers");
    subscribers.increment(1.0);
    loop {
        tokio::select! {
            event = next_event(&mut events) => {
                let Some(event) = event else { break };
                if socket.send(Message::Text(event.to_string().into())).await.is_err() {
                    break;
                }
            }
            incoming = socket.recv() => {
                if matches!(incoming, None | Some(Err(_) | Ok(Message::Close(_)))) {
                    break;
                }
            }
        }
    }
    subscribers.decrement(1.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lagged_clients_receive_new_messages() {
        let (tx, mut rx) = tokio::sync::broadcast::channel(1);
        tx.send(json!("old")).unwrap();
        tx.send(json!("new")).unwrap();
        assert_eq!(next_event(&mut rx).await, Some(json!("new")));
    }
}

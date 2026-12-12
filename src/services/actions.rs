//! Remote control over the local network, e.g. from a Stream Deck: one URL
//! per button, without a body or a revision to know (`/api/actions`).
//!
//! Only for this computer and the network chosen in the settings.

use axum::extract::{ConnectInfo, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, routing::post};
use serde_json::{Value, json};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::str::FromStr;
use std::sync::Arc;
use tokio::sync::RwLock;

use super::{OverlayFeed, Settings};

/// An IPv4 network, written `192.168.4.0/24`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Network {
    address: Ipv4Addr,
    prefix: u8,
}

impl Network {
    fn contains(self, ip: Ipv4Addr) -> bool {
        // A shift by 32 (prefix 0) leaves no bit to compare.
        let mask = u32::MAX
            .checked_shl(32 - u32::from(self.prefix))
            .unwrap_or(0);
        ip.to_bits() & mask == self.address.to_bits() & mask
    }
}

impl FromStr for Network {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let (address, prefix) = text.trim().split_once('/').ok_or(())?;
        let prefix = prefix.parse().map_err(|_| ())?;
        if prefix > 32 {
            return Err(());
        }
        Ok(Self {
            address: address.parse().map_err(|_| ())?,
            prefix,
        })
    }
}

/// Whether `client` may use the actions: this computer always, others from
/// `network`. An empty or unreadable network allows none.
fn allowed(client: IpAddr, network: &str) -> bool {
    let client = client.to_canonical();
    client.is_loopback()
        || match (client, network.parse::<Network>()) {
            (IpAddr::V4(ip), Ok(network)) => network.contains(ip),
            _ => false,
        }
}

pub fn router(overlay: OverlayFeed, settings: Arc<RwLock<Settings>>) -> Router {
    Router::new()
        .route("/actions/swap-sides", post(swap_sides))
        .route_layer(middleware::from_fn_with_state(settings, check_client))
        .with_state(overlay)
}

async fn check_client(
    State(settings): State<Arc<RwLock<Settings>>>,
    request: Request,
    next: Next,
) -> Response {
    let client = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0.ip());
    let network = settings.read().await.remote_network.clone();
    if client.is_some_and(|ip| allowed(ip, &network)) {
        return next.run(request).await;
    }
    let from = client.map_or_else(|| "?".to_owned(), |ip| ip.to_string());
    let error = format!("{from} is not in the remote control network ({network})");
    (StatusCode::FORBIDDEN, Json(json!({"error": error}))).into_response()
}

/// Seitenwechsel, like the button in the window.
async fn swap_sides(State(overlay): State<OverlayFeed>) -> Json<Value> {
    Json(json!({"sides_swapped": overlay.toggle_sides()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::MatchStore;
    use crate::test_support::{json_request, send};

    #[test]
    fn networks() {
        let contains = |network: &str, ip: &str| {
            let network: Network = network.parse().unwrap();
            network.contains(ip.parse().unwrap())
        };
        assert!(contains("192.168.4.0/24", "192.168.4.38"));
        assert!(contains("192.168.4.7/24", "192.168.4.38"), "host bits");
        assert!(!contains("192.168.4.0/24", "192.168.1.5"));
        assert!(contains("192.168.4.38/32", "192.168.4.38"));
        assert!(!contains("192.168.4.38/32", "192.168.4.39"));
        assert!(contains("0.0.0.0/0", "8.8.8.8"));
        for invalid in ["", "192.168.4.0", "192.168.4.0/33", "192.168.4/24", "x/24"] {
            assert_eq!(invalid.parse::<Network>(), Err(()), "{invalid}");
        }
    }

    #[test]
    fn this_computer_is_always_allowed() {
        for (ip, network, expected) in [
            ("127.0.0.1", "", true),
            ("::1", "", true),
            ("192.168.4.38", "", false),
            ("192.168.4.38", "broken", false),
            ("192.168.4.38", "192.168.4.0/24", true),
            ("::ffff:192.168.4.38", "192.168.4.0/24", true),
            ("fe80::1", "192.168.4.0/24", false),
        ] {
            assert_eq!(allowed(ip.parse().unwrap(), network), expected, "{ip}");
        }
    }

    #[tokio::test]
    async fn swaps_the_sides_for_the_chosen_network_only() {
        let overlay = OverlayFeed::new(MatchStore::in_memory(), "/nonexistent".into());
        let settings = Arc::new(RwLock::new(Settings::default()));
        let app = router(overlay.clone(), Arc::clone(&settings));
        let swap = async |ip: &str| {
            let mut request = json_request("POST", "/actions/swap-sides", None);
            let client = SocketAddr::new(ip.parse().unwrap(), 5000);
            request.extensions_mut().insert(ConnectInfo(client));
            send(&app, request).await
        };

        let (status, body) = swap("192.168.4.38").await;
        assert_eq!(
            (status, &body["sides_swapped"]),
            (StatusCode::OK, &json!(true))
        );
        assert!(overlay.sides_swapped());
        let (status, _) = swap("192.168.1.5").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(overlay.sides_swapped(), "unchanged");

        // A changed setting applies at once.
        settings.write().await.remote_network = "192.168.1.0/24".into();
        let (_, body) = swap("192.168.1.5").await;
        assert_eq!(body["sides_swapped"], false);
        assert_eq!(swap("192.168.4.38").await.0, StatusCode::FORBIDDEN);

        // Without a known client nothing is allowed.
        let request = json_request("POST", "/actions/swap-sides", None);
        assert_eq!(send(&app, request).await.0, StatusCode::FORBIDDEN);
    }
}

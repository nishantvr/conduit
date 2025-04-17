use ruma::api::client::discovery::discover_homeserver::{
    self,
    AuthenticationServerInfo,
    HomeserverInfo,
    SlidingSyncProxyInfo,
};

use crate::{services, Result, Ruma};

/// # `GET /.well-known/matrix/client`
///
/// Returns the client server discovery information.
pub async fn well_known_client(
    _body: Ruma<discover_homeserver::Request>,
) -> Result<discover_homeserver::Response> {
    let client_url = services().globals.well_known_client();
    let authentication = &services().globals.config.authentication;

    Ok(discover_homeserver::Response {
        homeserver: HomeserverInfo {
            base_url: client_url.clone(),
        },
        identity_server: None,
        sliding_sync_proxy: Some(SlidingSyncProxyInfo { url: client_url.clone() }),
        authentication: authentication.enable_oidc_login.then_some(
            AuthenticationServerInfo::new(
                client_url.clone(),
                authentication.enable_oidc_account_management.then_some(
                    format!("{client_url}/account")
                ),
            )
        )
    })
}

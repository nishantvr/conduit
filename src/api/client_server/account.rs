use std::{net::SocketAddr, str::FromStr};

use super::{DEVICE_ID_LENGTH, SESSION_ID_LENGTH, TOKEN_LENGTH};
use crate::{
    api::client_server, service::threepid, services, utils, Error, Result, Ruma, RumaResponse,
};
use async_smtp::{Envelope, SendableEmail, SmtpClient, SmtpTransport};
use ruma::{
    api::{
        client::{
            account::{
                add_3pid, change_password, deactivate, delete_3pid, get_3pids,
                get_username_availability,
                register::{self, LoginType},
                request_3pid_management_token_via_email, request_3pid_management_token_via_msisdn,
                request_password_change_token_via_email, request_password_change_token_via_msisdn,
                request_registration_token_via_email, request_registration_token_via_msisdn,
                whoami, ThirdPartyIdRemovalStatus,
            },
            error::ErrorKind,
            uiaa::{AuthData, AuthFlow, AuthType, UiaaInfo},
        },
        identity_service::association::email::validate_email_by_end_user,
    },
    events::{room::message::RoomMessageEventContent, GlobalAccountDataEventType},
    push,
    thirdparty::Medium,
    OwnedClientSecret, OwnedSessionId, UInt, UserId,
};
use tokio::{io::BufStream, net::TcpStream};
use tracing::{info, warn};

use register::RegistrationKind;
use url::Url;

const RANDOM_USER_ID_LENGTH: usize = 10;

/// # `GET /_matrix/client/r0/register/available`
///
/// Checks if a username is valid and available on this server.
///
/// Conditions for returning true:
/// - The user id is not historical
/// - The server name of the user id matches this server
/// - No user or appservice on this server already claimed this username
///
/// Note: This will not reserve the username, so the username might become invalid when trying to register
pub async fn get_register_available_route(
    body: Ruma<get_username_availability::v3::Request>,
) -> Result<get_username_availability::v3::Response> {
    // Validate user id
    let user_id = UserId::parse_with_server_name(
        body.username.to_lowercase(),
        services().globals.server_name(),
    )
    .ok()
    .filter(|user_id| {
        !user_id.is_historical() && user_id.server_name() == services().globals.server_name()
    })
    .ok_or(Error::BadRequest(
        ErrorKind::InvalidUsername,
        "Username is invalid.",
    ))?;

    // Check if username is creative enough
    if services().users.exists(&user_id)? {
        return Err(Error::BadRequest(
            ErrorKind::UserInUse,
            "Desired user ID is already taken.",
        ));
    }

    // TODO add check for appservice namespaces

    // If no if check is true we have an username that's available to be used.
    Ok(get_username_availability::v3::Response { available: true })
}

/// # `POST /_matrix/client/r0/register`
///
/// Register an account on this homeserver.
///
/// You can use [`GET /_matrix/client/r0/register/available`](fn.get_register_available_route.html)
/// to check if the user id is valid and available.
///
/// - Only works if registration is enabled
/// - If type is guest: ignores all parameters except initial_device_display_name
/// - If sender is not appservice: Requires UIAA (but we only use a dummy stage)
/// - If type is not guest and no username is given: Always fails after UIAA check
/// - Creates a new account and populates it with default account data
/// - If `inhibit_login` is false: Creates a device and returns device id and access_token
pub async fn register_route(body: Ruma<register::v3::Request>) -> Result<register::v3::Response> {
    if !services().globals.allow_registration().await && body.appservice_info.is_none() {
        return Err(Error::BadRequest(
            ErrorKind::forbidden(),
            "Registration has been disabled.",
        ));
    }

    let is_guest = body.kind == RegistrationKind::Guest;

    let user_id = match (&body.username, is_guest) {
        (Some(username), false) => {
            let proposed_user_id = UserId::parse_with_server_name(
                username.to_lowercase(),
                services().globals.server_name(),
            )
            .ok()
            .filter(|user_id| {
                !user_id.is_historical()
                    && user_id.server_name() == services().globals.server_name()
            })
            .ok_or(Error::BadRequest(
                ErrorKind::InvalidUsername,
                "Username is invalid.",
            ))?;
            if services().users.exists(&proposed_user_id)? {
                return Err(Error::BadRequest(
                    ErrorKind::UserInUse,
                    "Desired user ID is already taken.",
                ));
            }
            proposed_user_id
        }
        _ => loop {
            let proposed_user_id = UserId::parse_with_server_name(
                utils::random_string(RANDOM_USER_ID_LENGTH).to_lowercase(),
                services().globals.server_name(),
            )
            .unwrap();
            if !services().users.exists(&proposed_user_id)? {
                break proposed_user_id;
            }
        },
    };

    if body.body.login_type == Some(LoginType::ApplicationService) {
        if let Some(ref info) = body.appservice_info {
            if !info.is_user_match(&user_id) {
                return Err(Error::BadRequest(
                    ErrorKind::Exclusive,
                    "User is not in namespace.",
                ));
            }
        } else {
            return Err(Error::BadRequest(
                ErrorKind::MissingToken,
                "Missing appservice token.",
            ));
        }
    } else if services().appservice.is_exclusive_user_id(&user_id).await {
        return Err(Error::BadRequest(
            ErrorKind::Exclusive,
            "User id reserved by appservice.",
        ));
    }

    let mut flows = Vec::new();
    // Registration token required
    if services().globals.config.registration_token.is_some() {
        flows.push(AuthType::RegistrationToken)
    }
    // Email verification required
    if services().globals.config.email_verification.is_some() {
        flows.push(AuthType::EmailIdentity);
    }
    // No registration token or email necessary, but clients must still go through the flow
    if flows.is_empty() {
        flows.push(AuthType::Dummy);
    }

    // UIAA
    if body.appservice_info.is_none() && !is_guest {
        let mut uiaainfo = UiaaInfo {
            flows: flows.into_iter().map(|f| AuthFlow::new(vec![f])).collect(),
            completed: Vec::new(),
            params: Default::default(),
            session: None,
            auth_error: None,
        };
        if let Some(auth) = &body.auth {
            let (worked, uiaainfo) = services().uiaa.try_auth(
                &UserId::parse_with_server_name("", services().globals.server_name())
                    .expect("we know this is valid"),
                "".into(),
                auth,
                &uiaainfo,
            )?;
            if !worked {
                return Err(Error::Uiaa(uiaainfo));
            }
        // Success!
        } else if let Some(json) = body.json_body {
            uiaainfo.session = Some(utils::random_string(SESSION_ID_LENGTH));
            services().uiaa.create(
                &UserId::parse_with_server_name("", services().globals.server_name())
                    .expect("we know this is valid"),
                "".into(),
                &uiaainfo,
                &json,
            )?;
            return Err(Error::Uiaa(uiaainfo));
        } else {
            return Err(Error::BadRequest(ErrorKind::NotJson, "Not json."));
        }
    }

    let password = if is_guest {
        None
    } else {
        body.password.as_deref()
    };

    // Create user
    services().users.create(&user_id, password)?;

    // Default to pretty displayname
    let mut displayname = user_id.localpart().to_owned();

    // If enabled append lightning bolt to display name (default true)
    if services().globals.enable_lightning_bolt() {
        displayname.push_str(" ⚡️");
    }

    services()
        .users
        .set_displayname(&user_id, Some(displayname.clone()))?;

    // Initial account data
    services().account_data.update(
        None,
        &user_id,
        GlobalAccountDataEventType::PushRules.to_string().into(),
        &serde_json::to_value(ruma::events::push_rules::PushRulesEvent {
            content: ruma::events::push_rules::PushRulesEventContent {
                global: push::Ruleset::server_default(&user_id),
            },
        })
        .expect("to json always works"),
    )?;

    if let Some(AuthData::EmailIdentity(data)) = &body.auth {
        let threepid = services()
            .threepid
            .find_validated_token(
                &data.thirdparty_id_creds.client_secret,
                &data.thirdparty_id_creds.sid,
            )?
            .expect("we just validated this");

        services().threepid.add_threepid(&user_id, &threepid)?;
    }

    // Inhibit login does not work for guests
    if !is_guest && body.inhibit_login {
        return Ok(register::v3::Response {
            access_token: None,
            user_id,
            device_id: None,
            refresh_token: None,
            expires_in: None,
        });
    }

    // Generate new device id if the user didn't specify one
    let device_id = if is_guest {
        None
    } else {
        body.device_id.clone()
    }
    .unwrap_or_else(|| utils::random_string(DEVICE_ID_LENGTH).into());

    // Generate new token for the device
    let token = utils::random_string(TOKEN_LENGTH);

    // Create device for this account
    services().users.create_device(
        &user_id,
        &device_id,
        &token,
        body.initial_device_display_name.clone(),
    )?;

    info!("New user {} registered on this server.", user_id);
    if body.appservice_info.is_none() && !is_guest {
        services()
            .admin
            .send_message(RoomMessageEventContent::notice_plain(format!(
                "New user {user_id} registered on this server."
            )));
    }

    // If this is the first real user, grant them admin privileges
    // Note: the server user, @conduit:servername, is generated first
    if !is_guest {
        if let Some(admin_room) = services().admin.get_admin_room()? {
            if services()
                .rooms
                .state_cache
                .room_joined_count(&admin_room)?
                == Some(1)
            {
                services()
                    .admin
                    .make_user_admin(&user_id, displayname)
                    .await?;

                warn!("Granting {} admin privileges as the first user", user_id);
            }
        }
    }

    Ok(register::v3::Response {
        access_token: Some(token),
        user_id,
        device_id: Some(device_id),
        refresh_token: None,
        expires_in: None,
    })
}

/// # `POST /_matrix/client/r0/account/password`
///
/// Changes the password of this account.
///
/// - Requires UIAA to verify user password
/// - Changes the password of the sender user
/// - The password hash is calculated using argon2 with 32 character salt, the plain password is
/// not saved
///
/// If logout_devices is true it does the following for each device except the sender device:
/// - Invalidates access token
/// - Deletes device metadata (device id, device display name, last seen ip, last seen ts)
/// - Forgets to-device events
/// - Triggers device list updates
pub async fn change_password_route(
    mut body: Ruma<change_password::v3::Request>,
) -> Result<change_password::v3::Response> {
    if services().globals.config.email_verification.is_some() {
        body.sender_user = Some(
            UserId::parse_with_server_name("", services().globals.server_name())
                .expect("we know this is valid"),
        );
        body.sender_device = Some("".into());
    }

    let sender_user = body
        .sender_user
        .as_ref()
        .ok_or_else(|| Error::BadRequest(ErrorKind::MissingToken, "Missing access token."))?;
    let sender_device = body.sender_device.as_ref().expect("user is authenticated");

    let mut flows = vec![AuthFlow::new(vec![AuthType::Password])];
    if services().globals.config.email_verification.is_some() {
        flows.push(AuthFlow::new(vec![AuthType::EmailIdentity]));
    }

    let mut uiaainfo = UiaaInfo {
        flows,
        completed: Vec::new(),
        params: Default::default(),
        session: None,
        auth_error: None,
    };

    if let Some(auth) = &body.auth {
        let (worked, uiaainfo) =
            services()
                .uiaa
                .try_auth(sender_user, sender_device, auth, &uiaainfo)?;
        if !worked {
            return Err(Error::Uiaa(uiaainfo));
        }
    // Success!
    } else if let Some(json) = body.json_body {
        uiaainfo.session = Some(utils::random_string(SESSION_ID_LENGTH));
        services()
            .uiaa
            .create(sender_user, sender_device, &uiaainfo, &json)?;
        return Err(Error::Uiaa(uiaainfo));
    } else {
        return Err(Error::BadRequest(ErrorKind::NotJson, "Not json."));
    }

    services()
        .users
        .set_password(sender_user, Some(&body.new_password))?;

    if body.logout_devices {
        // Logout all devices except the current one
        for id in services()
            .users
            .all_device_ids(sender_user)
            .filter_map(|id| id.ok())
            .filter(|id| id != sender_device)
        {
            services().users.remove_device(sender_user, &id)?;
        }
    }

    info!("User {} changed their password.", sender_user);
    services()
        .admin
        .send_message(RoomMessageEventContent::notice_plain(format!(
            "User {sender_user} changed their password."
        )));

    Ok(change_password::v3::Response {})
}

/// # `GET _matrix/client/r0/account/whoami`
///
/// Get user_id of the sender user.
///
/// Note: Also works for Application Services
pub async fn whoami_route(body: Ruma<whoami::v3::Request>) -> Result<whoami::v3::Response> {
    let sender_user = body.sender_user.as_ref().expect("user is authenticated");
    let device_id = body.sender_device.as_ref().cloned();

    Ok(whoami::v3::Response {
        user_id: sender_user.clone(),
        device_id,
        is_guest: services().users.is_deactivated(sender_user)? && body.appservice_info.is_none(),
    })
}

/// # `POST /_matrix/client/r0/account/deactivate`
///
/// Deactivate sender user account.
///
/// - Leaves all rooms and rejects all invitations
/// - Invalidates all access tokens
/// - Deletes all device metadata (device id, device display name, last seen ip, last seen ts)
/// - Forgets all to-device events
/// - Triggers device list updates
/// - Removes ability to log in again
pub async fn deactivate_route(
    body: Ruma<deactivate::v3::Request>,
) -> Result<deactivate::v3::Response> {
    let sender_user = body
        .sender_user
        .as_ref()
        // In the future password changes could be performed with UIA with SSO, but we don't support that currently
        .ok_or_else(|| Error::BadRequest(ErrorKind::MissingToken, "Missing access token."))?;
    let sender_device = body.sender_device.as_ref().expect("user is authenticated");

    let mut flows = vec![AuthFlow::new(vec![AuthType::Password])];
    if services().globals.config.email_verification.is_some() {
        flows.push(AuthFlow::new(vec![AuthType::EmailIdentity]));
    }

    let mut uiaainfo = UiaaInfo {
        flows,
        completed: Vec::new(),
        params: Default::default(),
        session: None,
        auth_error: None,
    };

    if let Some(auth) = &body.auth {
        let (worked, uiaainfo) =
            services()
                .uiaa
                .try_auth(sender_user, sender_device, auth, &uiaainfo)?;
        if !worked {
            return Err(Error::Uiaa(uiaainfo));
        }
    // Success!
    } else if let Some(json) = body.json_body {
        uiaainfo.session = Some(utils::random_string(SESSION_ID_LENGTH));
        services()
            .uiaa
            .create(sender_user, sender_device, &uiaainfo, &json)?;
        return Err(Error::Uiaa(uiaainfo));
    } else {
        return Err(Error::BadRequest(ErrorKind::NotJson, "Not json."));
    }

    // Make the user leave all rooms before deactivation
    client_server::leave_all_rooms(sender_user).await?;

    // Remove devices and mark account as deactivated
    services().users.deactivate_account(sender_user)?;

    info!("User {} deactivated their account.", sender_user);
    services()
        .admin
        .send_message(RoomMessageEventContent::notice_plain(format!(
            "User {sender_user} deactivated their account."
        )));

    Ok(deactivate::v3::Response {
        id_server_unbind_result: ThirdPartyIdRemovalStatus::NoSupport,
    })
}

/// # `GET _matrix/client/v3/account/3pid`
///
/// Get a list of third party identifiers associated with this account.
///
/// - Currently always returns empty list
pub async fn get_3pids_route(
    body: Ruma<get_3pids::v3::Request>,
) -> Result<get_3pids::v3::Response> {
    let sender_user = body.sender_user.as_ref().expect("user is authenticated");
    let threepids = services().threepid.get_threepids(sender_user)?;

    threepids
        .collect::<Result<_>>()
        .map(get_3pids::v3::Response::new)
}

pub async fn add_3pid_route(body: Ruma<add_3pid::v3::Request>) -> Result<add_3pid::v3::Response> {
    if services()
        .threepid
        .find_validated_token(&body.client_secret, &body.sid)?
        .and_then(|t| {
            services()
                .threepid
                .user_from_threepid(t.medium, &t.address)
                .transpose()
        })
        .transpose()?
        .is_some()
    {
        Err(Error::BadRequest(
            ErrorKind::ThreepidInUse,
            "Email is already in use.",
        ))
    } else {
        let sender_user = body.sender_user.as_ref().expect("user is authenticated");
        let sender_device = body.sender_device.as_ref().expect("user is authenticated");

        let mut uiaainfo = UiaaInfo {
            flows: vec![AuthFlow {
                stages: vec![AuthType::Password],
            }],
            completed: Vec::new(),
            params: Default::default(),
            session: None,
            auth_error: None,
        };

        if let Some(auth) = &body.auth {
            let (worked, uiaainfo) =
                services()
                    .uiaa
                    .try_auth(sender_user, sender_device, auth, &uiaainfo)?;
            if !worked {
                return Err(Error::Uiaa(uiaainfo));
            }
        // Success!
        } else if let Some(json) = body.json_body {
            uiaainfo.session = Some(utils::random_string(SESSION_ID_LENGTH));
            services()
                .uiaa
                .create(sender_user, sender_device, &uiaainfo, &json)?;
            return Err(Error::Uiaa(uiaainfo));
        } else {
            return Err(Error::BadRequest(ErrorKind::NotJson, "Not json."));
        }

        if let Some(threepid) = services()
            .threepid
            .find_validated_token(&body.client_secret, &body.sid)?
        {
            services()
                .threepid
                .add_threepid(sender_user, &threepid)
                .map(|_| add_3pid::v3::Response::new())
        } else {
            Err(Error::BadRequest(
                ErrorKind::ThreepidAuthFailed,
                "No valid token has been submitted yet.",
            ))
        }
    }
}

pub async fn delete_3pid_route(
    body: Ruma<delete_3pid::v3::Request>,
) -> Result<delete_3pid::v3::Response> {
    let sender_user = body.sender_user.as_ref().expect("user is authenticated");

    let Some(true) = services()
        .threepid
        .user_from_threepid(body.medium.clone(), &body.address)?
        .as_ref()
        .map(|other| other == sender_user)
    else {
        return Err(Error::BadRequest(
            ErrorKind::ThreepidNotFound,
            "Third-party identifier does not belong to this user.",
        ));
    };

    services()
        .threepid
        .remove_threepid(sender_user, body.medium.clone(), &body.address)
        .map(|_| delete_3pid::v3::Response {
            id_server_unbind_result: ThirdPartyIdRemovalStatus::NoSupport,
        })
}

async fn request_3pid_token_helper(
    TokenRequest {
        client_secret,
        medium,
        address,
        send_attempt,
    }: TokenRequest,
    path: &str,
) -> Result<(OwnedSessionId, Option<String>)> {
    let (session_id, token, send_verification) =
        services()
            .threepid
            .request_token(&client_secret, send_attempt, medium, address)?;
    let access_token = threepid::MAGIC_ACCESS_TOKEN.to_owned();

    let mut submit_url: Url = services()
        .globals
        .well_known_client()
        .parse()
        .map_err(|_| Error::bad_config("Invalid well_known_client in configuration."))?;
    submit_url.set_path(path);
    submit_url.set_query(Some(&format!(
        "sid={session_id}&token={token}&client_secret={client_secret}&access_token={access_token}"
    )));

    if send_verification {
        let smtp = services()
            .globals
            .config
            .email_verification
            .as_ref()
            .unwrap();

        // let config = ClientConfig::builder()
        //     .with_root_certificates(RootCertStore::empty())
        //     .with_no_client_auth();
        // let connector = TlsConnector::from(Arc::new(config));

        let stream = TcpStream::connect(SocketAddr::from_str(&smtp.address).unwrap())
            .await
            .unwrap();
        // let stream = connector
        //     .connect(smtp.address.ip().to_string(), stream)
        //     .await
        //     .unwrap();

        let client = SmtpClient::new().smtp_utf8(true);
        let mut transport = SmtpTransport::new(client, BufStream::new(stream))
            .await
            .unwrap();

        let email = SendableEmail::new(
            Envelope::new(
                Some("user@localhost".parse().unwrap()),
                vec!["root@localhost".parse().unwrap()],
            )
            .unwrap(),
            format!(
                "Subject: {}\r\nContent-Type: text/plain\r\n\r\n{}",
                "Matrix verification code",
                format!("Click here: {submit_url}",)
            ),
        );
        transport.send(email).await.unwrap();
    }

    Ok((session_id.parse().expect(""), None))
}

/// # `POST /_matrix/client/v3/account/3pid/email/requestToken`
///
/// "This API should be used to request validation tokens when adding an email address to an account"
///
/// - 403 signals that The homeserver does not allow the third party identifier as a contact option.
pub async fn request_registration_token_via_email_route(
    body: Ruma<request_registration_token_via_email::v3::Request>,
) -> Result<request_registration_token_via_email::v3::Response> {
    if services()
        .threepid
        .user_from_threepid(Medium::Email, &body.email)?
        .is_some()
    {
        Err(Error::BadRequest(
            ErrorKind::ThreepidInUse,
            "Email is already in use.",
        ))
    } else {
        let (sid, submit_url) = request_3pid_token_helper(
            body.body.into(),
            "_matrix/client/unstable/register/email/submitToken",
        )
        .await?;
        Ok(request_registration_token_via_email::v3::Response { sid, submit_url })
    }
}

pub async fn request_3pid_management_token_via_email_route(
    body: Ruma<request_3pid_management_token_via_email::v3::Request>,
) -> Result<request_3pid_management_token_via_email::v3::Response> {
    if services()
        .threepid
        .user_from_threepid(Medium::Email, &body.email)?
        .is_some()
    {
        Err(Error::BadRequest(
            ErrorKind::ThreepidInUse,
            "Email is already in use.",
        ))
    } else {
        let (sid, submit_url) = request_3pid_token_helper(
            body.body.into(),
            "_matrix/client/unstable/3pid/email/submitToken",
        )
        .await?;
        Ok(request_3pid_management_token_via_email::v3::Response { sid, submit_url })
    }
}

pub async fn request_password_change_token_via_email_route(
    body: Ruma<request_password_change_token_via_email::v3::Request>,
) -> Result<request_password_change_token_via_email::v3::Response> {
    let (sid, submit_url) = request_3pid_token_helper(
        body.body.into(),
        "_matrix/client/unstable/password/email/submitToken",
    )
    .await?;
    Ok(request_password_change_token_via_email::v3::Response { sid, submit_url })
}

pub async fn submit_registration_token_via_email_route(
    body: Ruma<validate_email_by_end_user::v2::Request>,
) -> Result<RumaResponse<validate_email_by_end_user::v2::Response>> {
    if services()
        .threepid
        .find_validated_token(&body.client_secret, &body.sid)?
        .and_then(|t| {
            services()
                .threepid
                .user_from_threepid(t.medium, &t.address)
                .transpose()
        })
        .transpose()?
        .is_some()
    {
        Err(Error::BadRequest(
            ErrorKind::ThreepidInUse,
            "Email is already in use.",
        ))
    } else if services()
        .threepid
        .validate_token(&body.client_secret, &body.sid, &body.token)?
        .is_some()
    {
        Ok(validate_email_by_end_user::v2::Response::new()).map(RumaResponse)
    } else {
        Err(Error::BadRequest(
            ErrorKind::ThreepidAuthFailed,
            "Invalid token.",
        ))
    }
}

pub async fn submit_3pid_management_token_via_email_route(
    body: Ruma<validate_email_by_end_user::v2::Request>,
) -> Result<RumaResponse<validate_email_by_end_user::v2::Response>> {
    if services()
        .threepid
        .find_validated_token(&body.client_secret, &body.sid)?
        .and_then(|t| {
            services()
                .threepid
                .user_from_threepid(t.medium, &t.address)
                .transpose()
        })
        .transpose()?
        .is_some()
    {
        Err(Error::BadRequest(
            ErrorKind::ThreepidInUse,
            "Email is already in use.",
        ))
    } else if services()
        .threepid
        .validate_token(&body.client_secret, &body.sid, &body.token)?
        .is_some()
    {
        Ok(validate_email_by_end_user::v2::Response::new()).map(RumaResponse)
    } else {
        Err(Error::BadRequest(
            ErrorKind::ThreepidAuthFailed,
            "Invalid token.",
        ))
    }
}

pub async fn submit_password_change_token_via_email_route(
    body: Ruma<validate_email_by_end_user::v2::Request>,
) -> Result<RumaResponse<validate_email_by_end_user::v2::Response>> {
    if services()
        .threepid
        .validate_token(&body.client_secret, &body.sid, &body.token)?
        .is_some()
    {
        Ok(validate_email_by_end_user::v2::Response::new()).map(RumaResponse)
    } else {
        Err(Error::BadRequest(
            ErrorKind::ThreepidAuthFailed,
            "Invalid token.",
        ))
    }
}

/// # `POST /_matrix/client/v3/account/3pid/msisdn/requestToken`
///
/// "This API should be used to request validation tokens when adding an phone number to an account"
///
/// - 403 signals that The homeserver does not allow the third party identifier as a contact option.
pub async fn request_registration_token_via_msisdn_route(
    _: Ruma<request_registration_token_via_msisdn::v3::Request>,
) -> Result<request_registration_token_via_msisdn::v3::Response> {
    Err(Error::BadRequest(
        ErrorKind::ThreepidDenied,
        "Third party MSISDNs are currently unsupported by this server implementation",
    ))
}

pub async fn request_3pid_management_token_via_msisdn_route(
    _: Ruma<request_3pid_management_token_via_msisdn::v3::Request>,
) -> Result<request_3pid_management_token_via_msisdn::v3::Response> {
    Err(Error::BadRequest(
        ErrorKind::ThreepidDenied,
        "Third party MSISDNs are currently unsupported by this server implementation",
    ))
}
pub async fn request_password_change_token_via_msisdn_route(
    _: Ruma<request_password_change_token_via_msisdn::v3::Request>,
) -> Result<request_password_change_token_via_msisdn::v3::Response> {
    Err(Error::BadRequest(
        ErrorKind::ThreepidDenied,
        "Third party MSISDNs are currently unsupported by this server implementation",
    ))
}

pub struct TokenRequest {
    client_secret: OwnedClientSecret,
    medium: Medium,
    address: String,
    send_attempt: UInt,
}

impl From<request_registration_token_via_email::v3::Request> for TokenRequest {
    fn from(
        request_registration_token_via_email::v3::Request {
            client_secret,
            email: address,
            send_attempt,
            ..
        }: request_registration_token_via_email::v3::Request,
    ) -> Self {
        Self {
            client_secret,
            medium: Medium::Email,
            address,
            send_attempt,
        }
    }
}

impl From<request_3pid_management_token_via_email::v3::Request> for TokenRequest {
    fn from(
        request_3pid_management_token_via_email::v3::Request {
            client_secret,
            email: address,
            send_attempt,
            ..
        }: request_3pid_management_token_via_email::v3::Request,
    ) -> Self {
        Self {
            client_secret,
            medium: Medium::Email,
            address,
            send_attempt,
        }
    }
}

impl From<request_password_change_token_via_email::v3::Request> for TokenRequest {
    fn from(
        request_password_change_token_via_email::v3::Request {
            client_secret,
            email: address,
            send_attempt,
            ..
        }: request_password_change_token_via_email::v3::Request,
    ) -> Self {
        Self {
            client_secret,
            medium: Medium::Email,
            address,
            send_attempt,
        }
    }
}

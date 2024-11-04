use std::str::FromStr;

use ruma::{
    thirdparty::{Medium, ThirdPartyIdentifier, ThirdPartyIdentifierInit},
    ClientSecret, MilliSecondsSinceUnixEpoch, OwnedUserId, SessionId, UInt, UserId,
};

use crate::{
    api::client_server::{SESSION_ID_LENGTH, TOKEN_LENGTH},
    service, services, utils, Error, KeyValueDatabase, Result,
};

impl service::threepid::Data for KeyValueDatabase {
    fn get_threepids<'a>(
        &'a self,
        user_id: &UserId,
    ) -> Result<Box<dyn Iterator<Item = Result<ThirdPartyIdentifier>> + 'a>> {
        let mut prefix = user_id.as_bytes().to_vec();
        prefix.push(0xff);

        Ok(Box::new(
            self.userthreepid_metadata
                .scan_prefix(prefix)
                .map(|(_, json)| {
                    serde_json::from_slice::<ThirdPartyIdentifier>(&json).map_err(|_| {
                        Error::bad_database(
                            "ThirdPartyIdentifier in userid_threepids is invalid JSON.",
                        )
                    })
                }),
        ))
    }

    fn user_from_threepid(&self, medium: Medium, address: &str) -> Result<Option<OwnedUserId>> {
        let mut key = medium.as_str().as_bytes().to_vec();
        key.push(0xff);
        key.extend_from_slice(address.as_bytes());

        let Some(v) = self.threepid_userid.get(&key)? else {
            return Ok(None);
        };

        Some(
            OwnedUserId::from_str(utils::string_from_bytes(&v).as_deref().map_err(|_| {
                Error::bad_database("provider in userid_providersubjectid is invalid unicode.")
            })?)
            .map_err(|_| Error::bad_database("provider in userid_providersubjectid is invalid.")),
        )
        .transpose()
    }

    fn add_threepid(&self, user_id: &UserId, threepid: &ThirdPartyIdentifier) -> Result<()> {
        tracing::warn!(
            "adding third-party identifier {} for {}",
            &threepid.address,
            user_id,
        );

        let mut key = user_id.as_bytes().to_vec();
        key.push(0xff);
        key.extend_from_slice(threepid.medium.as_str().as_bytes());
        key.push(0xff);
        key.extend_from_slice(threepid.address.as_bytes());

        let value = serde_json::to_vec(&threepid).expect("");

        self.userthreepid_metadata.insert(&key, &value)?;

        let mut key = threepid.medium.as_str().as_bytes().to_vec();
        key.push(0xff);
        key.extend_from_slice(threepid.address.as_bytes());

        let value = user_id.as_bytes();

        self.threepid_userid.insert(&key, value)
    }

    fn remove_threepid(&self, user_id: &UserId, medium: Medium, address: &str) -> Result<()> {
        let mut key = user_id.as_bytes().to_vec();
        key.push(0xff);
        key.extend_from_slice(medium.as_str().as_bytes());
        key.push(0xff);
        key.extend_from_slice(address.as_bytes());

        self.userthreepid_metadata.remove(&key)?;

        let mut key = medium.as_str().as_bytes().to_vec();
        key.push(0xff);
        key.extend_from_slice(address.as_bytes());

        self.threepid_userid.remove(&key)
    }

    fn request_token(
        &self,
        client_secret: &ClientSecret,
        send_attempt: UInt,
        medium: Medium,
        address: String,
    ) -> Result<(String, String, bool)> {
        let mut session_id = utils::random_string(SESSION_ID_LENGTH);

        let mut expires_at = utils::millis_since_unix_epoch()
            .checked_add(services().globals.config.threepid_token_ttl * 1000)
            .expect("time overflow");
        let mut last_attempt = u64::default();
        let mut token = utils::random_string(TOKEN_LENGTH);
        let mut threepid = ThirdPartyIdentifierInit {
            address,
            medium,
            validated_at: MilliSecondsSinceUnixEpoch(UInt::default()),
            added_at: MilliSecondsSinceUnixEpoch::now(),
        }
        .into();

        let prefix = client_secret.as_bytes().to_vec();
        if let Some((key, value)) = self
            .clientsecretsessionid_session
            .scan_prefix(prefix)
            .next()
        {
            session_id =
                utils::string_from_bytes(&key[client_secret.as_bytes().len()..]).expect("");

            let (v, rem) = value.split_at(std::mem::size_of::<u64>());
            expires_at = u64::from_be_bytes(v.try_into().expect(""));

            let (v, rem) = rem.split_at(std::mem::size_of::<u64>());
            last_attempt = u64::from_be_bytes(v.try_into().expect(""));

            let (v, rem) = rem.split_at(TOKEN_LENGTH);
            token = utils::string_from_bytes(v).map_err(|_| {
                Error::bad_database("token in clientsecretsessionid_session is invalid unicode.")
            })?;

            threepid = serde_json::from_slice::<ThirdPartyIdentifier>(rem).map_err(|_| {
                Error::bad_database(
                    "ThirdPartyIdentifier in clientsecretsessionid_session is invalid JSON.",
                )
            })?;

            tracing::warn!(
                "updated registration token for {}, (attempt {last_attempt}): {token}",
                threepid.address
            );
        };

        let mut key = client_secret.as_bytes().to_vec();
        key.extend_from_slice(session_id.as_bytes());

        let mut value = expires_at.to_be_bytes().to_vec();
        value.extend_from_slice(&last_attempt.max(send_attempt.into()).to_be_bytes());
        value.extend_from_slice(token.as_bytes());
        value.extend_from_slice(&serde_json::to_vec(&threepid).expect(""));

        self.clientsecretsessionid_session.insert(&key, &value)?;
        Ok((session_id, token, last_attempt < send_attempt.into()))
    }

    fn validate_token(
        &self,
        client_secret: &ClientSecret,
        session_id: &SessionId,
        token: &str,
    ) -> Result<Option<ThirdPartyIdentifier>> {
        let mut key = client_secret.as_bytes().to_vec();
        key.extend_from_slice(session_id.as_bytes());

        let Some(value) = self.clientsecretsessionid_session.get(&key)? else {
            tracing::warn!(
                "unrecognized third-party credentials for client secret {client_secret}"
            );

            return Ok(None);
        };

        let (v, rem) = value.split_at(std::mem::size_of::<u64>());
        let (_, rem) = rem.split_at(std::mem::size_of::<u64>());
        let expires_at = u64::from_be_bytes(v.try_into().expect(""));

        let (v, rem) = rem.split_at(TOKEN_LENGTH);
        let expected_token = utils::string_from_bytes(v).map_err(|_| {
            Error::bad_database("token in clientsecretsessionid_session is invalid unicode.")
        })?;

        let mut threepid = serde_json::from_slice::<ThirdPartyIdentifier>(rem).map_err(|_| {
            Error::bad_database(
                "ThirdPartyIdentifier in clientsecretsessionid_session is invalid JSON.",
            )
        })?;

        if token != expected_token || expires_at < utils::millis_since_unix_epoch() {
            tracing::warn!("invalid or expired token for client secret {client_secret}: {token} != {expected_token}");

            return Ok(None);
        } else if threepid.validated_at == MilliSecondsSinceUnixEpoch(UInt::default()) {
            tracing::warn!(
                "successfully validated third-party identifier for client secret {client_secret}"
            );

            threepid.validated_at = MilliSecondsSinceUnixEpoch::now();
        }

        let mut value = expires_at.to_be_bytes().to_vec();
        value.extend_from_slice(&u64::default().to_be_bytes());
        value.extend_from_slice(token.as_bytes());
        value.extend_from_slice(&serde_json::to_vec(&threepid).expect(""));

        self.clientsecretsessionid_session.insert(&key, &value)?;
        Ok(Some(threepid))
    }

    fn find_validated_token(
        &self,
        client_secret: &ClientSecret,
        session_id: &SessionId,
    ) -> Result<Option<ThirdPartyIdentifier>> {
        let mut key = client_secret.as_bytes().to_vec();
        key.extend_from_slice(session_id.as_bytes());

        let Some(value) = self.clientsecretsessionid_session.get(&key)? else {
            tracing::warn!(
                "unrecognized third-party credentials for client secret {client_secret}"
            );

            return Ok(None);
        };

        let (_, rem) = value.split_at(std::mem::size_of::<u64>() * 2 + TOKEN_LENGTH);

        let threepid = serde_json::from_slice::<ThirdPartyIdentifier>(rem).map_err(|_| {
            Error::bad_database(
                "ThirdPartyIdentifier in clientsecretsessionid_session is invalid JSON.",
            )
        })?;

        if threepid.validated_at == MilliSecondsSinceUnixEpoch(UInt::default()) {
            tracing::warn!(
                "third-party identifier for client secret {client_secret} has not been validated yet"
            );

            return Ok(None);
        }

        Ok(Some(threepid))
    }
}

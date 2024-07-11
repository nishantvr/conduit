use ruma::{
    thirdparty::{Medium, ThirdPartyIdentifier},
    ClientSecret, OwnedUserId, SessionId, UInt, UserId,
};

use crate::Result;

pub trait Data: Send + Sync {
    fn get_threepids<'a>(
        &'a self,
        user_id: &UserId,
    ) -> Result<Box<dyn Iterator<Item = Result<ThirdPartyIdentifier>> + 'a>>;

    fn user_from_threepid(&self, medium: Medium, address: &str) -> Result<Option<OwnedUserId>>;

    fn add_threepid(&self, user_id: &UserId, threepid: &ThirdPartyIdentifier) -> Result<()>;

    fn remove_threepid(&self, user_id: &UserId, medium: Medium, address: &str) -> Result<()>;

    fn request_token(
        &self,
        client_secret: &ClientSecret,
        send_attempt: UInt,
        medium: Medium,
        address: String,
    ) -> Result<(String, String, bool)>;

    fn validate_token(
        &self,
        client_secret: &ClientSecret,
        session_id: &SessionId,
        token: &str,
    ) -> Result<Option<ThirdPartyIdentifier>>;

    fn find_validated_token(
        &self,
        client_secret: &ClientSecret,
        session_id: &SessionId,
    ) -> Result<Option<ThirdPartyIdentifier>>;
}

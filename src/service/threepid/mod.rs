use ruma::{
    thirdparty::{Medium, ThirdPartyIdentifier},
    ClientSecret, OwnedUserId, SessionId, UInt, UserId,
};

use crate::Result;

mod data;
pub use data::Data;

pub struct Service {
    pub db: &'static dyn Data,
}

pub const MAGIC_ACCESS_TOKEN: &'static str = "THREEPID";

impl Service {
    pub fn get_threepids<'a>(
        &'a self,
        user_id: &UserId,
    ) -> Result<Box<dyn Iterator<Item = Result<ThirdPartyIdentifier>> + 'a>> {
        self.db.get_threepids(user_id)
    }

    pub fn user_from_threepid(&self, medium: Medium, address: &str) -> Result<Option<OwnedUserId>> {
        self.db.user_from_threepid(medium, address)
    }

    pub fn add_threepid(&self, user_id: &UserId, threepid: &ThirdPartyIdentifier) -> Result<()> {
        self.db.add_threepid(user_id, threepid)
    }

    pub fn remove_threepid(&self, user_id: &UserId, medium: Medium, address: &str) -> Result<()> {
        self.db.remove_threepid(user_id, medium, address)
    }

    pub fn request_token(
        &self,
        client_secret: &ClientSecret,
        send_attempt: UInt,
        medium: Medium,
        address: String,
    ) -> Result<(String, String, bool)> {
        self.db
            .request_token(client_secret, send_attempt, medium, address)
    }

    pub fn validate_token(
        &self,
        client_secret: &ClientSecret,
        session_id: &SessionId,
        token: &str,
    ) -> Result<Option<ThirdPartyIdentifier>> {
        self.db.validate_token(client_secret, session_id, token)
    }

    pub fn find_validated_token(
        &self,
        client_secret: &ClientSecret,
        session_id: &SessionId,
    ) -> Result<Option<ThirdPartyIdentifier>> {
        self.db.find_validated_token(client_secret, session_id)
    }
}

//! Decoding and running `rho/skills/*` calls for [`crate::Service`]. Kept
//! apart from [`crate::server_calls`] so the skills' methods sit behind one
//! [`crate::server_calls::ServiceCall`] variant.

use serde_json::Value;

use crate::methods::*;
use crate::{
    server::Service,
    server_calls::{answer, Answer},
    server_codec::decode_params,
    ErrorCode, RpcError,
};

/// A `rho/skills/*` request whose params decoded.
pub(crate) enum SkillsCall {
    List(SkillsListParams),
    Read(SkillsFileGetParams),
    Write(SkillsFileSetParams),
    Delete(SkillsDeleteParams),
}

impl SkillsCall {
    /// What the methods' names start with.
    pub(crate) const PREFIX: &str = "rho/skills/";

    /// Decodes a request for a method named under [`Self::PREFIX`], or
    /// refuses one the protocol does not define.
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        match method {
            SKILLS_LIST => decode_params::<SkillsList>(params).map(Self::List),
            SKILLS_FILE_GET => decode_params::<SkillsFileGet>(params).map(Self::Read),
            SKILLS_FILE_SET => decode_params::<SkillsFileSet>(params).map(Self::Write),
            SKILLS_DELETE => decode_params::<SkillsDelete>(params).map(Self::Delete),
            method => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("unknown method {method}"),
            )),
        }
    }

    /// The [`Answer`] to the call.
    pub(crate) fn run<Svc: Service>(self, service: &Svc) -> Answer<'_> {
        match self {
            Self::List(params) => answer::<SkillsList, _>(|| service.list_skills(params)),
            Self::Read(params) => answer::<SkillsFileGet, _>(|| service.read_skill_file(params)),
            Self::Write(params) => answer::<SkillsFileSet, _>(|| service.write_skill_file(params)),
            Self::Delete(params) => answer::<SkillsDelete, _>(|| service.delete_skill(params)),
        }
    }
}

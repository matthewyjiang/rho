use super::github::Api;
use crate::app::pull_requests::PrId;
use rho_protocol::{
    methods::{PullRequestArtifact, PullRequestId},
    ClientEnvironment, RpcError,
};
use serde::Deserialize;
use std::path::Path;

/// An artifact as GitHub's REST API gives it.
#[derive(Deserialize)]
struct Listed {
    number: u64,
    #[serde(rename = "type")]
    kind: String,
    name: String,
    body: Option<String>,
    commit_oid: Option<String>,
}

/// The first page of `pull_request`'s artifacts on GitHub, the most it gives
/// on one. Without `commit_oid=all` it leaves out those of earlier commits.
pub(super) async fn read(
    gh: &Path,
    environment: &ClientEnvironment,
    pull_request: &PullRequestId,
) -> Result<Vec<PullRequestArtifact>, RpcError> {
    let api = Api {
        gh,
        environment,
        pull_request,
    };
    let number = pull_request.number;
    let listed: Vec<Listed> = api
        .json(&format!(
            "pulls/{number}/artifacts?commit_oid=all&per_page=100"
        ))
        .await?;
    let page = PrId::from(pull_request).url();
    let artifacts = listed.into_iter().map(|artifact| {
        let url = format!("{page}/artifacts/{}", artifact.number);
        PullRequestArtifact::new(artifact.name, url)
            .with_commit_oid(artifact.commit_oid)
            .with_body(artifact.body.filter(|_| artifact.kind == "generic"))
    });
    Ok(artifacts.collect())
}

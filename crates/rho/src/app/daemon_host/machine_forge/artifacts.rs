//! `rho/forge/artifacts`: the reports attached to a pull request, read
//! through the forge that serves its host. Only GitHub has them, in public
//! preview, and only its REST API gives them. The call is its own, so that a
//! host without them, or a slow answer, holds up nothing else of a pull
//! request.

use std::path::Path;

use rho_protocol::{
    methods::{
        ForgeArtifactsParams, ForgeArtifactsResponse, PullRequestArtifact, PullRequestId,
        FORGE_ARTIFACTS,
    },
    Caller, ClientEnvironment, RpcError,
};
use serde::Deserialize;

use super::{diff::github::Api, log_call, serving::Login, within_deadline, Machine};
use crate::app::{daemon_host::text_file::fitting, pull_requests::PrId};

/// Answers `rho/forge/artifacts`.
pub(super) async fn artifacts(
    machine: &Machine,
    caller: Caller,
    params: ForgeArtifactsParams,
) -> Result<ForgeArtifactsResponse, RpcError> {
    let ForgeArtifactsParams {
        mut pull_request, ..
    } = params;
    pull_request.host.make_ascii_lowercase();
    let shown = format!("{}/{pull_request}", pull_request.host);
    tracing::info_span!("forge_artifacts", pull_request = %shown)
        .in_scope(|| log_call(&caller, FORGE_ARTIFACTS, []));
    let artifacts = within_deadline(async {
        let login = Login::of(machine).await;
        let forge = login.serving(machine, &pull_request.host).await?;
        forge.artifacts(&login, &pull_request).await
    })
    .await?;
    fitting(ForgeArtifactsResponse::new(artifacts), || {
        format!("The artifacts of {shown}")
    })
}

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

#[cfg(all(test, unix))]
#[path = "artifacts_tests.rs"]
mod tests;

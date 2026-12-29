use super::{
    Inventory, PlanConsent, PlanId, PlanInventory, PreparedPlan, RunId, RunInventory,
    RunStateRecord, StoredPlan, StoredRun, WorkflowResult, WorkflowState, WorkflowStore,
    RUN_STATE_VERSION,
};
use std::path::Path;

pub(crate) struct WorkflowService {
    store: WorkflowStore,
}

impl WorkflowService {
    pub(crate) fn new(store: WorkflowStore) -> Self {
        Self { store }
    }

    pub(crate) fn store_plan(
        &self,
        workspace: &Path,
        prepared: &PreparedPlan,
    ) -> anyhow::Result<StoredPlan> {
        Ok(self.store.create_plan(
            &prepared.workflow,
            workspace_identity(workspace)?,
            &prepared.sources.sources,
        )?)
    }

    pub(crate) fn load_plan_prefix(&self, prefix: &str) -> anyhow::Result<StoredPlan> {
        let plan_id = self.store.resolve_plan(prefix)?;
        Ok(self.store.load_plan(plan_id)?)
    }

    pub(crate) fn load_run_prefix(&self, prefix: &str) -> anyhow::Result<StoredRun> {
        let run_id = self.store.resolve_run(prefix)?;
        Ok(self.store.load_run(run_id)?)
    }

    pub(crate) fn list_workspace_plans(&self, workspace: &Path) -> anyhow::Result<PlanInventory> {
        let identity = workspace_identity(workspace)?;
        let mut inventory = self.store.list_plan_inventory()?;
        retain_workspace(&mut inventory, &identity, |plan| {
            plan.workspace_identity.as_str()
        });
        Ok(inventory)
    }

    pub(crate) fn list_workspace_runs(&self, workspace: &Path) -> anyhow::Result<RunInventory> {
        let identity = workspace_identity(workspace)?;
        let mut inventory = self.store.list_run_inventory()?;
        retain_workspace(&mut inventory, &identity, |run| {
            run.workspace_identity.as_str()
        });
        Ok(inventory)
    }

    /// Deletes a plan of either generation owned by this workspace.
    pub(crate) fn delete_workspace_plan(
        &self,
        workspace: &Path,
        plan_id: PlanId,
    ) -> anyhow::Result<()> {
        let owner = self.store.plan_workspace_identity(plan_id)?;
        if owner != workspace_identity(workspace)? {
            anyhow::bail!("plan belongs to another workspace");
        }
        Ok(self.store.delete_plan(plan_id)?)
    }

    /// Deletes a run of either generation owned by this workspace.
    pub(crate) fn delete_workspace_run(
        &self,
        workspace: &Path,
        run_id: RunId,
    ) -> anyhow::Result<()> {
        let owner = self.store.run_workspace_identity(run_id)?;
        if owner != workspace_identity(workspace)? {
            anyhow::bail!("run belongs to another workspace");
        }
        Ok(self.store.delete_run(run_id)?)
    }

    pub(crate) fn create_run(
        &self,
        plan: &StoredPlan,
        consent: PlanConsent,
    ) -> WorkflowResult<StoredRun> {
        let state = WorkflowState::new(&plan.graph);
        self.store.create_run(
            plan,
            consent,
            RunStateRecord {
                schema_version: RUN_STATE_VERSION,
                last_event_sequence: 0,
                state,
            },
        )
    }

    pub(crate) fn store(&self) -> &WorkflowStore {
        &self.store
    }
}

/// Keeps only inventory rows, current or unsupported, owned by `identity`.
fn retain_workspace<T, Id>(
    inventory: &mut Inventory<T, Id>,
    identity: &str,
    owner: impl Fn(&T) -> &str,
) {
    inventory.items.retain(|item| owner(item) == identity);
    inventory
        .unsupported
        .retain(|record| record.workspace_identity == identity);
}

pub(crate) fn workspace_identity(path: &Path) -> anyhow::Result<String> {
    Ok(super::frozen_path(&path.canonicalize()?))
}

impl StoredPlan {
    pub(crate) fn check_workspace(&self, workspace: &Path) -> anyhow::Result<()> {
        let current_workspace = workspace_identity(workspace)?;
        if current_workspace != self.manifest.workspace_identity {
            anyhow::bail!(
                "workflow plan workspace is '{}', but the current workspace is '{}'",
                self.manifest.workspace_identity,
                current_workspace
            );
        }
        Ok(())
    }
}

impl StoredRun {
    pub(crate) fn check_saved_inputs(&self, workspace: &Path) -> anyhow::Result<()> {
        let current_workspace = workspace_identity(workspace)?;
        if current_workspace != self.manifest.workspace_identity {
            anyhow::bail!(
                "workflow run workspace is '{}', but the current workspace is '{}'",
                self.manifest.workspace_identity,
                current_workspace
            );
        }
        if super::program_digest(&self.graph)? != self.manifest.program_digest {
            anyhow::bail!("workflow run digest does not match its copied frozen graph");
        }
        if !self.manifest.consent.confirmed
            || self.manifest.consent.program_digest != self.manifest.program_digest
        {
            anyhow::bail!("workflow run consent does not match its copied frozen graph");
        }
        Ok(())
    }
}

//! Prices and cached conversations for the tests of what follows a session's
//! cache.

use std::sync::Arc;

use rho_providers::model::{models_dev::ModelCost, ModelMetadata};

use super::{now, LoadedSession, PricedModel};

impl PricedModel {
    pub(super) fn at_opus_prices(provider: String, model: String) -> Self {
        let mut metadata = ModelMetadata::default();
        metadata.cost_default = Some(ModelCost {
            input_micros_per_m: Some(5_000_000),
            output_micros_per_m: Some(25_000_000),
            cache_read_micros_per_m: Some(500_000),
            cache_write_micros_per_m: Some(6_250_000),
        });
        Self {
            provider,
            model,
            metadata,
        }
    }
}

impl LoadedSession {
    /// Whether it is to be compacted, once `provider` has much of the
    /// conversation with its `model` cached.
    pub(in crate::app::daemon_host::sessions) async fn waits_for_compaction(
        self: &Arc<Self>,
        provider: &str,
        model: &str,
    ) -> bool {
        let priced = PricedModel::at_opus_prices(provider.into(), model.into());
        {
            let mut warming = self.cache_warm.as_ref().unwrap().warming();
            warming.priced = Some(priced);
            warming.last_prefix_read = Some(now());
            warming.cached_tokens = 100_000;
        }
        self.step_quiet_compaction().await.is_some()
    }
}

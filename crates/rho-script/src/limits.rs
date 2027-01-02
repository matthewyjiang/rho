/// What one evaluation may use. Each kind of call picks its own.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct EngineLimits {
    pub max_ticks: u64,
    pub max_heap_bytes: usize,
    pub max_callstack: usize,
}

impl Default for EngineLimits {
    fn default() -> Self {
        Self {
            max_ticks: 100_000,
            max_heap_bytes: 8 * 1024 * 1024,
            max_callstack: 64,
        }
    }
}

impl EngineLimits {
    pub fn apply(&self, eval: &mut starlark::eval::Evaluator<'_, '_, '_>) -> anyhow::Result<()> {
        eval.set_max_tick_count(self.max_ticks)?;
        eval.set_max_heap_size(self.max_heap_bytes)?;
        eval.set_max_callstack_size(self.max_callstack)?;
        Ok(())
    }
}

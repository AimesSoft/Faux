use faux::core::Artifact;
use faux_exec::abi::{Domain, Names};
use faux_pipeline::{ExecutionLimits, LoadOptions, Loaded, load_program};

pub const BUDGET: u64 = 500_000_000;
pub const FUEL: u64 = 100_000_000;

pub fn load(
    artifacts: Vec<Artifact>,
    hosts: usize,
    options: LoadOptions,
) -> Result<(Loaded, Names<Domain>), String> {
    let limits = ExecutionLimits {
        budget: BUDGET,
        fuel: FUEL,
    };
    let loaded = load_program(artifacts, hosts, limits, None, &options)?;
    loaded.program.check()?;
    let domains = loaded.execution_domains();
    Ok((loaded, domains))
}

use faux::core::{Artifact, Domain as SourceDomain};
use faux_exec::abi::{Domain, Names};
use faux_pipeline::{LoadOptions, Loaded, Script, load_modules_with_options};

pub const BUDGET: u64 = 500_000_000;
pub const FUEL: u64 = 100_000_000;

pub fn load(
    artifacts: Vec<Artifact>,
    hosts: usize,
    options: LoadOptions,
) -> Result<(Loaded, Names<Domain>), String> {
    let domains = artifacts
        .iter()
        .filter_map(|module| {
            let domain = match module.domain {
                SourceDomain::Sim => Domain::Sim,
                SourceDomain::View => Domain::View,
                SourceDomain::Gpu => Domain::Gpu,
                SourceDomain::Any => return None,
            };
            Some((module.pkg.clone(), domain))
        })
        .collect();
    let script = Script {
        frames: 0,
        inputs: vec![],
        call: None,
        depth: 1024,
        budget: BUDGET,
        fuel: FUEL,
    };
    let loaded = load_modules_with_options(artifacts, hosts, &script, None, &options)?;
    loaded.program.check()?;
    Ok((loaded, domains))
}

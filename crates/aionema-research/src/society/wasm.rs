//! Optional pure Wasm retrieval advisers. Only four public feature bits cross this boundary.
use super::LabResult;
use aionema_runtime::retrieval::Controller;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;
use wasmi::{Config, Engine, Linker, Module, Store, StoreLimitsBuilder};

/// Validate all metadata combinations and the independent synthetic relay.
/// This packaging check performs no training or policy comparisons.
pub fn check(path: &Path) -> LabResult<serde_json::Value> {
    let Controller::Table {
        decisions,
        module_sha256,
    } = load(path)?
    else {
        return Err("expected a compiled controller".into());
    };
    let dir = tempfile::tempdir()?;
    let relay = super::world::Arena::relay_test(&dir.path().join("relay"))?;
    Ok(serde_json::json!({"decisions":decisions,"module_sha256":module_sha256,"peer_relay":relay}))
}

pub fn load(path: &Path) -> LabResult<Controller> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(65_537)
        .read_to_end(&mut bytes)?;
    compile(&bytes)
}
pub(super) fn compile(bytes: &[u8]) -> LabResult<Controller> {
    if bytes.len() > 65_536 {
        return Err("retrieval module exceeds 64 KiB".into());
    }
    let mut config = Config::default();
    config.consume_fuel(true);
    let engine = Engine::new(&config);
    let module = Module::new(&engine, bytes)?;
    if module.imports().next().is_some() {
        return Err("retrieval modules receive no host imports".into());
    }
    let linker = Linker::new(&engine);
    let mut decisions = 0u16;
    for mask in 0..16 {
        let limits = StoreLimitsBuilder::new()
            .instances(1)
            .memories(1)
            .memory_size(65_536)
            .tables(1)
            .table_elements(16)
            .build();
        let mut store = Store::new(&engine, limits);
        store.limiter(|s| s);
        store.set_fuel(10_000)?;
        let instance = linker
            .instantiate(&mut store, &module)?
            .ensure_no_start(&mut store)?;
        let run = instance.get_typed_func::<i32, i32>(&store, "aionema_retrieve_v1")?;
        match run.call(&mut store, mask)? {
            0 => {}
            1 => decisions |= 1 << mask,
            _ => return Err("retrieval proposal must be zero or one".into()),
        }
    }
    Ok(Controller::Table {
        decisions,
        module_sha256: format!("{:x}", Sha256::digest(bytes)),
    })
}

//! Engine catalog — thin delegation to `pq_core::engines` (single source of truth,
//! 26 engines in `ENGINE_ORDER`, data 1:1 with `src/main/engines.ts`).

pub use pq_core::engines::{default_provider, EngineId, EngineSpec, ENGINE_SPECS};

/// Look up a static engine by id; unknown ids are a hard error (command payload).
pub fn spec_by_id(id: EngineId) -> &'static EngineSpec {
    pq_core::engines::spec_by_id(id.as_str()).expect("unknown engine")
}

/// Fuzzy engine matching used by parseEngine in the old main process.
pub fn parse_engine(raw: &str) -> Option<EngineId> {
    if let Some(id) = EngineId::parse(raw) {
        return Some(id);
    }
    let compact: String = raw
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
        .collect();
    ENGINE_SPECS.iter().find_map(|spec| {
        let name_compact: String = spec
            .name
            .to_lowercase()
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
            .collect();
        if spec.id == compact || name_compact == compact {
            EngineId::parse(spec.id)
        } else {
            None
        }
    })
}

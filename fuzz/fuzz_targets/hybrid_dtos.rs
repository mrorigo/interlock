#![no_main]

use interlock::ModelEntry;
use interlock::model::ModelIdentity;
use interlock::wire::{
    HybridDiagnosticDto, HybridModelEntryDto, HybridProposalDto, HybridStateDto,
    ModelIdentityDto,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(dto) = serde_json::from_slice::<ModelIdentityDto>(data) {
        let _ = ModelIdentity::try_from(dto);
    }
    if let Ok(dto) = serde_json::from_slice::<HybridModelEntryDto>(data) {
        let _ = ModelEntry::try_from(dto);
    }
    if let Ok(dto) = serde_json::from_slice::<HybridStateDto>(data) {
        let _ = dto.validate();
    }
    if let Ok(dto) = serde_json::from_slice::<HybridProposalDto>(data) {
        let _ = dto.validate();
    }
    if let Ok(dto) = serde_json::from_slice::<HybridDiagnosticDto>(data) {
        let _ = dto.validate();
    }
});

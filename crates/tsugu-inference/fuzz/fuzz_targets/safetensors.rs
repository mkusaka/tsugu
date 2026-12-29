#![no_main]
use libfuzzer_sys::fuzz_target;
use tsugu_inference::probes;

fuzz_target!(|data: &[u8]| {
    if data.len() > 65528 {
        return;
    }
    probes::safetensors(data);
    let mut framed = (data.len() as u64).to_le_bytes().to_vec();
    framed.extend_from_slice(data);
    probes::safetensors(&framed);
});

#![no_main]
use libfuzzer_sys::fuzz_target;
use tsugu_inference::probes;

fuzz_target!(|data: &[u8]| {
    if data.len() > 65528 {
        return;
    }
    probes::gguf(data);
    let mut framed = b"GGUF\x03\0\0\0".to_vec();
    framed.extend_from_slice(data);
    probes::gguf(&framed);
});

//! Reject drift even after the authentic generation has been cached.

use super::*;

#[test]
fn rejects_altered_model_and_parameters_on_reload() {
    let original = policy().unwrap();
    let changed = String::from_utf8(DATA.to_vec()).unwrap().replace("0.08", "0.09");
    assert!(compile(SOURCE, changed.as_bytes(), VERSION).is_err());
    assert!(compile(b"return {}", DATA, VERSION).is_err());
    assert!(compile(SOURCE, DATA, "planetary-v2").is_err());
    assert!(std::ptr::eq(original, policy().unwrap()));
}

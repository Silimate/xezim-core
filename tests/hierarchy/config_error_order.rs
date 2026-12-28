//! silimate: IEEE 1800-2023 §33.4: with several invalid configurations, every
//! run reports the same one first.

#[test]
fn the_first_invalid_configuration_by_name_is_reported() {
    let source = "module top; endmodule
config cfg; design top; endconfig
config c3; design l3.top; endconfig
config c1; design l1.top; endconfig
config c2; design l2.top; endconfig
config c4; design l4.top; endconfig";
    // each run hashes the names with new keys
    for _ in 0..16 {
        let error = xezim_core::parse_and_elaborate_multi(
            &[source.to_string()],
            Some("cfg"),
            &[],
            &["configs.sv".to_string()],
            &[],
        )
        .err()
        .expect("an unknown library is an error");
        assert!(error.contains("configuration 'c1'"), "{error}");
    }
}

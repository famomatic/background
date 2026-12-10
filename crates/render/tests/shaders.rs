//! Every shader must parse and validate; the message says where, which the GPU error does not.

fn check(name: &str, src: &str) {
    let module = naga::front::wgsl::parse_str(src).unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(src)));
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|e| panic!("{name}: {e:?}"));
}

#[test]
fn all_shaders_are_valid_wgsl() {
    check("sky.wgsl", include_str!("../../../shaders/sky.wgsl"));
    check("ground_bake.wgsl", include_str!("../../../shaders/ground_bake.wgsl"));
    check("ground_light.wgsl", include_str!("../../../shaders/ground_light.wgsl"));
    check("monitors.wgsl", include_str!("../../../shaders/monitors.wgsl"));
}

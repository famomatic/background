//! A lost GPU device must be noticed (resume from sleep, driver reset), so the app can rebuild.

use hillview_render::Gpu;

#[test]
fn a_destroyed_device_is_reported_lost() {
    let Ok(gpu) = Gpu::new(None) else { return }; // no GPU here: nothing to test
    assert!(!gpu.is_lost());
    gpu.device.destroy();
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    // The callback may run a little after destroy().
    for _ in 0..50 {
        if gpu.is_lost() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        let _ = gpu.device.poll(wgpu::PollType::Poll);
    }
    assert!(gpu.is_lost());
}

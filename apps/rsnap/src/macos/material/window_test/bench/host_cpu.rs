//! Measure machine-wide CPU contention over each pointer replay.
use std::sync::OnceLock;

unsafe extern "C" {
	fn mach_host_self() -> libc::mach_port_t;
}

pub(super) fn ticks() -> Option<[u32; 4]> {
	// Keep one send right for the lifetime of the benchmark process.
	static HOST: OnceLock<libc::mach_port_t> = OnceLock::new();
	let port = *HOST.get_or_init(|| unsafe { mach_host_self() });
	let mut ticks = [0u32; 4];
	let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
	let result = unsafe {
		libc::host_statistics(port, libc::HOST_CPU_LOAD_INFO, ticks.as_mut_ptr().cast(), &mut count)
	};
	(result == libc::KERN_SUCCESS && count == libc::HOST_CPU_LOAD_INFO_COUNT).then_some(ticks)
}

pub(super) fn idle_percent_since(start: Option<[u32; 4]>) -> String {
	let Some((a, b)) = start.zip(ticks()) else { return String::new() };
	let delta: [u64; 4] = std::array::from_fn(|i| u64::from(b[i].wrapping_sub(a[i])));
	let total: u64 = delta.iter().sum();
	if total == 0 {
		return String::new();
	}
	let idle = delta[libc::CPU_STATE_IDLE as usize] as f64 * 100. / total as f64;
	format!("{idle:.2}")
}

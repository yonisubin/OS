//! In-kernel test runner (feature `ktest`).

pub struct Test {
    pub name: &'static str,
    pub f: fn(),
}

macro_rules! t {
    ($path:path) => {
        Test {
            name: stringify!($path),
            f: $path,
        }
    };
}

const TESTS: &[Test] = &[
    t!(crate::mm::tests::frames_alloc_free),
    t!(crate::mm::tests::frame_refcounts),
    t!(crate::mm::tests::heap_collections),
    t!(crate::mm::tests::heap_no_leak),
    t!(crate::mm::tests::paging_map_translate_unmap),
    t!(crate::mm::tests::paging_switch_address_space),
    t!(crate::mm::tests::kernel_text_is_read_only),
    t!(crate::proc::tests::threads_interleave_under_preemption),
    t!(crate::proc::tests::mutex_contention),
    t!(crate::proc::tests::exit_codes_and_reaping),
    t!(crate::proc::futex::tests::keys_are_per_address_space),
    t!(crate::fs::pagecache::tests::cache_fill_update_truncate_shrink),
];

pub const PASS_MARKER: &str = "[ktest] all passed";

pub fn run_all() {
    println!("[ktest] running {} tests", TESTS.len());
    for t in TESTS {
        print!("[ktest] {} ... ", t.name);
        (t.f)();
        println!("ok");
    }
    println!("{PASS_MARKER}");
}

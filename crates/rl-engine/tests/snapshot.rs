//! Building a snapshot needs a process of its own: V8 ends a process in which other engines run from a finished one.
//! So this file has one test only.
#[test]
fn v8_takes_the_list_of_common_functions() {
    assert!(rl_engine::runtime::snapshot_file().len() > 1_000_000);
    let (found, all) = rl_engine::runtime::common_functions();
    assert!(all > 100 && found * 10 >= all * 8, "V8 found {found} of {all}: run tools/common-functions.mjs");
}

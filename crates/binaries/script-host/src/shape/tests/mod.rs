#![allow(clippy::unwrap_used, reason = "test assertions and fixtures")]
use crate::prelude::*;

use data_shape::CHECK_INTERVAL;
use monty_types::MontyObject;

use super::describe;

fn text(value: &MontyObject) -> String {
    let shape = describe(value.as_ref(), &mut || false).unwrap().unwrap();
    shape.as_ref().as_str().unwrap().to_owned()
}

#[test]
fn work_on_huge_values_is_bounded_and_can_stop_anywhere() {
    let line = "10:00 request=1 took 5ms\n";
    let text_value = MontyObject::string(line.repeat(2_000_000));
    let list = MontyObject::list((0..1_500_000).map(MontyObject::int));
    for (value, most) in [(text_value, 128 << 20), (list, 64 << 20)] {
        let mut checks = 0;
        let shape = describe(value.as_ref(), &mut || {
            checks += 1;
            false
        });
        shape.unwrap().unwrap();
        assert!(checks > 4 && checks < most / CHECK_INTERVAL, "{checks}");
        for stop in [1, 2, checks / 2, checks] {
            let mut asked = 0;
            let stopped = describe(value.as_ref(), &mut || {
                asked += 1;
                asked == stop
            });
            assert!(stopped.is_none(), "went on after check {stop}");
            assert_eq!(asked, stop);
        }
    }
}

#[test]
fn values_without_a_json_kind_are_named_by_type() {
    let value = MontyObject::list([
        MontyObject::bytes(b"x".to_vec()),
        MontyObject::dict([(MontyObject::int(1), MontyObject::none())]),
        MontyObject::tuple([MontyObject::bool(true)]),
    ]);
    let shape = text(&value);
    assert!(shape.contains("1x bytes"), "{shape}");
    assert!(shape.contains("1x dict"), "{shape}");
    assert!(!shape.ends_with('\n'));
}

//! Store, output paging, values and printed results.
use agent::{CaptureState, OutputCapture, ToolStatus};

use crate::support::{Engine, child, ok, run};

#[tokio::test]
async fn stored_values_keep_their_shape_and_order() {
    let engine = Engine::new(|_, _| ok(""));
    let first =
        "store('k', {'z': [1, 2.5, None, True], 'a': 'é'})\nstore('gone', 1)\ndelete('gone')";
    let outcome = run(&engine, first).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(
        engine.store.lock().unwrap()["k"],
        r#"{"dict":[["z",{"list":[1,2.5,null,true]}],["a","é"]]}"#.as_bytes()
    );
    let outcome = run(&engine, "print(load('k'), load('gone'))").await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(
        engine.printed(),
        "{'z': [1, 2.5, None, True], 'a': 'é'} None\n"
    );
}

#[tokio::test]
async fn unusable_store_values_are_catchable_and_say_why() {
    let engine = Engine::new(|_, _| ok(""));
    let code = "for value in [{1: 2}, float('nan'), 2**60, 'x' * 300000]:\n    try:\n        store('k', value)\n        print('stored')\n    except (TypeError, ValueError) as e:\n        print('refused', e)\ntry:\n    store('', 1)\nexcept ValueError as e:\n    print('refused', e)";
    let outcome = run(&engine, code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(
        engine.printed().matches("refused").count(),
        5,
        "{}",
        engine.printed()
    );
    assert!(engine.store.lock().unwrap().is_empty());
}

#[tokio::test]
async fn output_pages_cover_every_byte_once() {
    let engine = Engine::new(|_, _| ok(""));
    let text = "aé€😀".repeat(20_000);
    engine
        .outputs
        .lock()
        .unwrap()
        .insert(*child(0).as_bytes(), text.clone().into_bytes());
    let id = child(0);
    let code = format!(
        "parts = []\noffset = 0\nwhile offset is not None:\n    page = read_output('{id}', offset=offset, limit=50001)\n    parts.append(page['text'])\n    offset = page['next_offset']\ntext = ''.join(parts)\nprint(len(text), text == 'aé€😀' * 20000, page['captured_bytes'], page['lossy_utf8'])\ntry:\n    read_output('{id}', offset=1, limit=1)\nexcept ValueError as e:\n    print(e)\ntry:\n    read_output('00000000-0000-4000-8000-000000000000')\nexcept ValueError as e:\n    print(e)"
    );
    let outcome = run(&engine, &code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(
        engine.printed(),
        format!(
            "80000 True {} False\nlimit is smaller than the next character; use at least 4\nthe call has no output\n",
            text.len()
        )
    );
}

#[tokio::test]
async fn results_have_every_declared_key() {
    let engine = Engine::new(|_, _| ok("out"));
    let code = "r = await tools.run_command(command='make')\nprint(r['output'], r['exitCode'], r['truncated'], r['output_ref'], len(r['call_id']))\nf = await tools.read_file(path='a')\nprint(f['text'])\ndescribe_tool('read_file') != ''";
    let outcome = run(&engine, code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(engine.printed(), "out 0 False None 36\nout\nResult:\ntrue");
}

#[tokio::test]
async fn large_bodies_cross_in_chunks() {
    let engine = Engine::new(|_, _| ok(&"x".repeat(200_000)));
    let code = "import asyncio\nrs = await asyncio.gather(*[tools.read_file(path=str(n)) for n in range(20)])\nprint(sum(len(r['text']) for r in rs))\nawait tools.write(path='big', content='y' * 300000)\nNone";
    let outcome = run(&engine, code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(engine.printed(), "4000000\n");
    assert!(engine.started()[20].len() > 300_000);
}

#[tokio::test]
async fn calls_and_scripts_are_listed_page_by_page() {
    let engine = Engine::new(|_, _| ok(""));
    let id = child(0);
    let code = format!(
        r#"
cursor = None
for _ in range(2):
    page = read_output('{id}', kind='calls', limit=900, cursor=cursor)
    row = page['rows'][0]
    print(page['total'], row['ordinal'], row['status'], row['exitCode'], row['captured_bytes'], row['summary'])
    cursor = page['next_cursor']
print(cursor)
first = read_output('{id}', kind='scripts')
print(first['rows'][0]['summary'], first['next_cursor'])
def refused(call, *args, **options):
    try:
        call(*args, **options)
    except ValueError as e:
        print(e)
refused(read_output, '{id}', kind='calls', cursor=first['next_cursor'])
refused(read_output, '{id}', kind='calls', offset=1)
refused(read_output, '{id}', cursor='x')
refused(read_output, 'nothing', kind='scripts')
"#
    );
    let outcome = run(&engine, &code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(
        engine.printed(),
        format!(
            "2 0 ok 3 5 900\n2 1 running None None 900\nNone\n32768 scripts:{id}\n\
             the cursor does not belong to this listing\n\
             offset is for outputs; pass the last page's next_cursor as cursor\n\
             cursor is for kind=\"calls\" and kind=\"scripts\"; page an output with offset\n\
             kind=\"scripts\" takes a turn id\n"
        )
    );
}

#[tokio::test]
async fn an_output_page_says_what_was_never_kept() {
    let engine = Engine::new(|_, _| ok(""));
    let id = child(0);
    let kept = b"tail".to_vec();
    engine.outputs.lock().unwrap().insert(*id.as_bytes(), kept);
    *engine.capture.lock().unwrap() = Some(OutputCapture {
        state: CaptureState::Capped,
        retained_start: 96,
        captured_bytes: 4,
        original_bytes: Some(100),
    });
    let code = format!(
        "p = read_output('{id}')\nprint(p['text'], p['capture'], p['retained_start'], p['captured_bytes'], p['original_bytes'], p['truncated'], p['next_offset'])"
    );
    let outcome = run(&engine, &code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(engine.printed(), "tail capped 96 4 100 True None\n");
}

#[tokio::test]
async fn a_stored_value_may_nest_up_to_the_limit_and_no_further() {
    let engine = Engine::new(|_, _| ok(""));
    let code = "import json\ndef nest(levels):\n    value = 1\n    for _ in range(levels - 1):\n        value = [value]\n    return value\nstore('fits', nest(40))\ntry:\n    store('deep', nest(41))\nexcept ValueError as e:\n    print(e)\nstore('deep', json.dumps(nest(41)))\nprint(json.loads(load('deep')) == nest(41))";
    let outcome = run(&engine, code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(
        engine.printed(),
        "the value nests deeper than 40 levels; flatten it or pass json.dumps(value)\nTrue\n"
    );
    let outcome = run(
        &engine,
        "v = load('fits')\nn = 1\nwhile v != 1:\n    v = v[0]\n    n += 1\nprint(n)",
    )
    .await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(engine.printed().lines().last(), Some("40"));
}

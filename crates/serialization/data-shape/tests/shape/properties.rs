//! Properties that hold for any input.

use crate::json_value;
use hn_code_data_shape::{Mode, describe_text};
use proptest::prelude::*;
use serde_json::{Value, json};

const MODES: [Mode; 2] = [Mode::Full, Mode::Structure];

/// Text made of pieces that steer parsers, terminals and line patterns.
fn hostile() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        prop::sample::select(vec![
            "\n",
            "\r\n",
            "\t",
            " ",
            "  ",
            "\u{1b}[31m",
            "\u{0}",
            "\u{1}",
            "\u{2}",
            "\u{202e}",
            "\u{2028}",
            "{",
            "}",
            "[",
            "]",
            "\"",
            "\\",
            ":",
            ",",
            "{\"a\": ",
            "null",
            "-1.5e3",
            "1e999",
            "99999999999999999999",
            "[kept: x]",
            "\n[kept: run_command]",
            "ERROR",
            "a=",
            "\u{e9}\u{4e2d}",
            "a,b,c\n1,2,3\n",
        ])
        .prop_map(str::to_owned),
        "[a-z0-9 ]{0,12}",
        any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..60).prop_map(|pieces| pieces.concat())
}

fn json_values() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        any::<u64>().prop_map(Value::from),
        any::<f64>().prop_map(Value::from),
        hostile().prop_map(Value::from),
    ];
    leaf.prop_recursive(6, 80, 8, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..8).prop_map(Value::from),
            prop::collection::vec((hostile(), inner), 0..8)
                .prop_map(|fields| Value::Object(fields.into_iter().collect())),
        ]
    })
}

fn check_output(text: &str, mode: Mode) -> Result<(), TestCaseError> {
    prop_assert!(text.len() <= mode.max_bytes(), "{} bytes", text.len());
    prop_assert!(text.ends_with('\n'));
    prop_assert!(!text.starts_with('['), "{text}");
    for line in text.lines() {
        prop_assert!(!line.starts_with("[kept"), "{text}");
        prop_assert!(
            !line
                .chars()
                .any(|c| c.is_control() || ('\u{2028}'..='\u{202e}').contains(&c)),
            "{line:?}"
        );
    }
    Ok(())
}

/// No piece of a secret that is long enough to be told apart from other words.
fn check_hidden(text: &str, secret: &str) -> Result<(), TestCaseError> {
    let letters = secret.split(|c: char| c.is_ascii_digit());
    for part in letters.filter(|part| part.len() >= 4) {
        prop_assert!(!text.contains(part), "{part} of {secret} in {text}");
    }
    prop_assert!(!text.contains(secret), "{secret} in {text}");
    Ok(())
}

/// A secret that no legend or word list contains by chance.
fn secret() -> impl Strategy<Value = String> {
    prop_oneof![
        "Zq[a-z]{5,12}",
        "zq[a-zA-Z0-9]{6,20}Q",
        "Zq[a-z]{4,8}[0-9]{1,3}",
        "sk-zq[a-f0-9]{20}"
    ]
}

proptest! {
    #[test]
    fn any_text_gives_a_short_safe_repeatable_description(text in hostile()) {
        for mode in MODES {
            let shape = describe_text(&text, mode, &mut || false).unwrap();
            check_output(shape.as_str(), mode)?;
            prop_assert_eq!(&shape, &describe_text(&text, mode, &mut || false).unwrap());
        }
    }

    #[test]
    fn any_value_gives_a_short_safe_repeatable_description(value in json_values()) {
        for mode in MODES {
            let shape = json_value::describe(&value, mode);
            check_output(&shape, mode)?;
            prop_assert_eq!(&shape, &json_value::describe(&value, mode));
            let text = describe_text(&value.to_string(), mode, &mut || false).unwrap();
            check_output(text.as_str(), mode)?;
        }
    }

    #[test]
    fn structure_mode_hides_secrets_in_text(secret in secret(), repeat in 1usize..60, at in 0usize..20) {
        let noise = |at: usize| format!("10:{:02} request={at} in {at}ms", at % 60);
        for line in [
            format!("PASSWORD={secret}"),
            format!("password {secret}"),
            secret.clone(),
            format!("user {secret} logged in"),
            format!("{secret}: hello"),
            format!("Bearer {secret}, ok"),
            format!("/home/{secret}/file:12:3"),
            format!("error {secret} failed (token=\"{secret}\")"),
        ] {
            let mut lines: Vec<String> = (0..at).map(noise).collect();
            lines.extend(std::iter::repeat_n(line, repeat));
            lines.extend((0..at).map(noise));
            let shape = describe_text(&lines.join("\n"), Mode::Structure, &mut || false).unwrap();
            check_hidden(shape.as_str(), &secret)?;
        }
    }

    #[test]
    fn structure_mode_hides_secrets_in_data(secret in secret(), other in secret(), rows in 1usize..40) {
        let mut users = serde_json::Map::new();
        users.insert(secret.clone(), json!({"age": 1, "mail": &other}));
        users.insert(other.clone(), json!({"age": 2, "mail": &secret}));
        let mut tokens = serde_json::Map::new();
        tokens.insert(secret.clone(), json!(1));
        let record = json!({
            "id": 1, "note": &secret, "list": [&secret, 1], "users": &users, "tokens": &tokens,
            "deep": {"by_name": &users}, "output": format!("ok\n{secret}\n").repeat(60),
        });
        let shape = json_value::describe(&record, Mode::Structure);
        check_hidden(&shape, &secret)?;
        let records = Value::from(vec![record.clone(); rows]);
        check_hidden(&json_value::describe(&records, Mode::Structure), &secret)?;
        let lines = format!("{record}\n").repeat(rows);
        for text in [records.to_string(), lines] {
            let shape = describe_text(&text, Mode::Structure, &mut || false).unwrap();
            check_hidden(shape.as_str(), &secret)?;
        }
        let table = format!("{secret},{other},3\n").repeat(rows);
        for table in [format!("id,name,count\n{table}"), table] {
            let shape = describe_text(&table, Mode::Structure, &mut || false).unwrap();
            check_hidden(shape.as_str(), &secret)?;
        }
    }

    /// A PIN is as secret as a password, however often it occurs and whatever holds it.
    #[test]
    fn structure_mode_shows_no_number_from_the_data(pin in 100_000u32..999_999, rows in 1usize..40) {
        let shown = pin.to_string();
        let records: Vec<Value> = (0..rows)
            .map(|_| json!({"pin": pin, "rate": f64::from(pin) + 0.5, "all": [pin], "text": &shown}))
            .collect();
        let lines: String = records.iter().map(|record| format!("{record}\n")).collect();
        let table = format!("name,pin\n{}", format!("ann,{pin}\n").repeat(rows));
        let log = format!("login pin={pin} code {pin}\nPIN: {pin}\n").repeat(rows);
        let records = Value::from(records);
        prop_assert!(!json_value::describe(&records, Mode::Structure).contains(&shown));
        for text in [records.to_string(), lines, table, log] {
            let shape = describe_text(&text, Mode::Structure, &mut || false).unwrap();
            prop_assert!(!shape.as_str().contains(&shown), "{}", shape);
        }
    }

    #[test]
    fn counts_of_whole_texts_add_up(lines in prop::collection::vec("[a-c]{0,2}[ ,=][0-9]{0,2}", 1..30)) {
        let text = lines.join("\n");
        prop_assume!(!text.trim().is_empty() && !text.starts_with(['{', '[']));
        let shape = describe_text(&text, Mode::Full, &mut || false).unwrap();
        prop_assume!(shape.as_str().starts_with("text,"));
        let counted = shape.as_str().lines().skip(1).filter_map(|line| {
            let line = line.strip_prefix("  ").filter(|line| !line.starts_with("   "));
            let line = line?;
            if let Some(rest) = line.strip_prefix("NOT SHOWN: ") {
                return rest.split(", ").nth(1)?.split(' ').next()?.parse::<usize>().ok();
            }
            line.split_once("x ")?.0.trim().parse::<usize>().ok()
        });
        prop_assert_eq!(counted.sum::<usize>(), text.lines().count(), "{}", shape);
    }
}

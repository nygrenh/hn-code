use crate::prelude::*;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

const MAX_DEPTH: usize = 64;
/// Most tokens one value has; see [`Value::tokens`].
pub const MAX_VALUE_TOKENS: usize = MAX_FRAME_BYTES;
const MAX_INTEGER: i64 = 9_007_199_254_740_991;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Value {
    None,
    Bool(bool),
    Integer(i64),
    FloatBits(u64),
    String(String),
    List(Vec<Value>),
    Map(Vec<(String, Value)>),
}

impl Value {
    /// Returns how many tokens carry the value: one per value and one per map key.
    pub fn tokens(&self) -> usize {
        match self {
            Self::List(items) => 1 + items.iter().map(Self::tokens).sum::<usize>(),
            Self::Map(items) => {
                1 + items
                    .iter()
                    .map(|(_, item)| 1 + item.tokens())
                    .sum::<usize>()
            }
            _ => 1,
        }
    }
}

#[derive(Serialize, Deserialize)]
enum Token {
    None,
    Bool(bool),
    Integer(i64),
    FloatBits(u64),
    String(String),
    List(u32),
    Map(u32),
    Key(String),
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tokens = Vec::new();
        let mut budget = MAX_TEXT_BYTES;
        flatten(self, 0, &mut tokens, &mut budget).map_err(serde::ser::Error::custom)?;
        tokens.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let tokens = crate::codec::bounded_vec::<D, Token>(deserializer)?;
        if tokens.len() > MAX_VALUE_TOKENS {
            return Err(serde::de::Error::custom("too many value tokens"));
        }
        let mut iter = tokens.into_iter();
        let value = build(&mut iter, 0).map_err(serde::de::Error::custom)?;
        if iter.next().is_some() {
            return Err(serde::de::Error::custom("trailing value tokens"));
        }
        Ok(value)
    }
}

fn charge(budget: &mut usize, bytes: usize) -> Result<(), &'static str> {
    *budget = budget
        .checked_sub(bytes)
        .ok_or("value exceeds byte budget")?;
    Ok(())
}

fn flatten(
    value: &Value,
    depth: usize,
    tokens: &mut Vec<Token>,
    budget: &mut usize,
) -> Result<(), &'static str> {
    if depth >= MAX_DEPTH || tokens.len() >= MAX_VALUE_TOKENS {
        return Err("value exceeds depth limit");
    }
    charge(budget, 1)?;
    let token = match value {
        Value::None => Token::None,
        Value::Bool(v) => Token::Bool(*v),
        Value::Integer(v) if (-MAX_INTEGER..=MAX_INTEGER).contains(v) => Token::Integer(*v),
        Value::FloatBits(v) if f64::from_bits(*v).is_finite() => Token::FloatBits(*v),
        Value::Integer(_) | Value::FloatBits(_) => return Err("invalid number"),
        Value::String(v) => {
            charge(budget, v.len())?;
            Token::String(v.clone())
        }
        Value::List(items) => {
            charge(budget, items.len())?;
            tokens.push(Token::List(
                u32::try_from(items.len()).map_err(|_source| "list too long")?,
            ));
            for item in items {
                flatten(item, depth + 1, tokens, budget)?;
            }
            return Ok(());
        }
        Value::Map(items) => {
            charge(budget, items.len())?;
            tokens.push(Token::Map(
                u32::try_from(items.len()).map_err(|_source| "map too long")?,
            ));
            let mut keys = std::collections::BTreeSet::new();
            for (key, item) in items {
                if !keys.insert(key) {
                    return Err("duplicate key");
                }
                charge(budget, key.len())?;
                tokens.push(Token::Key(key.clone()));
                flatten(item, depth + 1, tokens, budget)?;
            }
            return Ok(());
        }
    };
    tokens.push(token);
    Ok(())
}

fn build(iter: &mut std::vec::IntoIter<Token>, depth: usize) -> Result<Value, &'static str> {
    if depth >= MAX_DEPTH {
        return Err("value exceeds depth limit");
    }
    match iter.next().ok_or("missing value token")? {
        Token::None => Ok(Value::None),
        Token::Bool(v) => Ok(Value::Bool(v)),
        Token::Integer(v) if (-MAX_INTEGER..=MAX_INTEGER).contains(&v) => Ok(Value::Integer(v)),
        Token::FloatBits(v) if f64::from_bits(v).is_finite() => Ok(Value::FloatBits(v)),
        Token::String(v) => Ok(Value::String(v)),
        Token::List(n) if n as usize <= iter.len() => {
            let mut items = Vec::new();
            for _ in 0..n {
                items.push(build(iter, depth + 1)?);
            }
            Ok(Value::List(items))
        }
        Token::Map(n) if n as usize <= iter.len() / 2 => {
            let mut items = Vec::new();
            let mut keys = std::collections::BTreeSet::new();
            for _ in 0..n {
                let Some(Token::Key(key)) = iter.next() else {
                    return Err("missing map key");
                };
                if !keys.insert(key.clone()) {
                    return Err("duplicate key");
                }
                items.push((key, build(iter, depth + 1)?));
            }
            Ok(Value::Map(items))
        }
        _ => Err("invalid value token"),
    }
}

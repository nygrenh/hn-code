use crate::prelude::*;

/// Parses the 64-character lowercase hex form that [`BlobDigest`] displays.
///
/// # Errors
/// Returns [`ErrorKind::InvalidDigest`] unless `text` is exactly 64 lowercase
/// hex digits, so each digest has one spelling.
pub fn parse_blob_digest(text: &str) -> Result<BlobDigest, Error> {
    let bytes = text.as_bytes();
    if bytes.len() != 64 {
        return Err(blobs_err!(InvalidDigest, "blob digest is invalid"));
    }
    let mut out = [0_u8; 32];
    for (slot, pair) in out.iter_mut().zip(bytes.chunks_exact(2)) {
        let high = pair.first().copied().and_then(nibble);
        let low = pair.get(1).copied().and_then(nibble);
        let (Some(high), Some(low)) = (high, low) else {
            return Err(blobs_err!(InvalidDigest, "blob digest is invalid"));
        };
        *slot = (high << 4) | low;
    }
    Ok(BlobDigest::from_bytes(out))
}

fn nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

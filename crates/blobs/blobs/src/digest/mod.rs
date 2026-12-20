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
    for (slot, [high, low]) in out.iter_mut().zip(bytes.as_chunks::<2>().0) {
        let (Some(high), Some(low)) = (nibble(*high), nibble(*low)) else {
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

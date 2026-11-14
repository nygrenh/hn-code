//! Properties of the private delta chunkers.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use proptest::prelude::*;

use crate::chunk::{byte_pieces, incomplete_tail, text_pieces};

proptest! {
    #[test]
    fn text_pieces_rejoin_within_the_bound(text in "\\PC{0,300}", max in 4_usize..40) {
        let pieces: Vec<&str> = text_pieces(&text, max).collect();
        prop_assert!(pieces.iter().all(|piece| !piece.is_empty() && piece.len() <= max));
        prop_assert_eq!(pieces.concat(), text);
    }

    #[test]
    fn byte_pieces_of_valid_utf8_are_whole_characters(text in "\\PC{0,300}", max in 4_usize..40) {
        let pieces: Vec<&[u8]> = byte_pieces(text.as_bytes(), max).collect();
        for piece in &pieces {
            prop_assert!(!piece.is_empty() && piece.len() <= max);
            prop_assert!(std::str::from_utf8(piece).is_ok());
        }
        prop_assert_eq!(pieces.concat(), text.as_bytes());
    }

    #[test]
    fn byte_pieces_of_any_bytes_rejoin_within_the_bound(
        bytes in proptest::collection::vec(any::<u8>(), 0..300),
        max in 4_usize..40,
    ) {
        let pieces: Vec<&[u8]> = byte_pieces(&bytes, max).collect();
        prop_assert!(pieces.iter().all(|piece| !piece.is_empty() && piece.len() <= max));
        prop_assert_eq!(pieces.concat(), bytes);
    }

    #[test]
    fn a_cut_inside_a_character_is_found_as_an_incomplete_tail(
        text in "\\PC{1,50}",
        cut in 0_usize..400,
    ) {
        let bytes = text.as_bytes();
        let end = cut % (bytes.len() + 1);
        let head = bytes.get(..end).unwrap_or_default();
        match incomplete_tail(head) {
            None => prop_assert!(text.is_char_boundary(end)),
            Some(start) => {
                prop_assert!(!text.is_char_boundary(end));
                prop_assert!(text.is_char_boundary(start));
                prop_assert!(end - start < 4);
            }
        }
    }
}

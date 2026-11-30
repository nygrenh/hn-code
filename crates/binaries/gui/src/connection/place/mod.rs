//! How a master's label reads in a sentence.
use crate::prelude::*;

/// The label given to a master started on this computer.
pub(crate) const LOCAL_LABEL: &str = "This computer";

fn is_local(label: &str) -> bool {
    label.trim().eq_ignore_ascii_case(LOCAL_LABEL)
}

/// Where a master is, for "on {place}", "stored on {place}", "connected to {place}":
/// "this computer" for the local master, else its name.
pub(crate) fn master_place(label: &str) -> String {
    if is_local(label) {
        String::from("this computer")
    } else {
        label.trim().to_owned()
    }
}

/// The master as the subject of a sentence: "The master on this computer", else its name.
pub(crate) fn master_subject(label: &str) -> String {
    if is_local(label) {
        String::from("The master on this computer")
    } else {
        label.trim().to_owned()
    }
}

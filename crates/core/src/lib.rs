/// Returns a greeting that includes the base crate message.
pub fn greet() -> String {
    format!("{} (via core)", base::greet())
}

pub fn greet() -> String {
    format!("{} (via core)", base::greet())
}
